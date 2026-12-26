"""Bind an iOS release to its actual inputs, not just its next Apple ordinal."""
from datetime import datetime, timezone
import hashlib
from pathlib import Path
import re
import subprocess
import sys
import tomllib


ROOT = Path(__file__).resolve().parents[1]
STAMP = 'crates/jcode-mobile-core/build.rs'
# Release notes and comparison recipes are committed *after* signing. They do
# not change the app. Include Swift and packaging, not just the Rust binary.
MOBILE = ('Cargo.lock', 'Cargo.toml', 'build.rs', 'src', 'crates', 'assets',
          'ios-res', 'ios-ext/Package.swift', 'ios-ext/Sources',
          'scripts/ios-bundle.sh', 'scripts/ios-ext.sh', 'scripts/testflight_source.py')


def git(root, *args):
    return subprocess.check_output(['git', '--no-optional-locks', '-C', root, *args], text=True).strip()


def clean(root, paths):
    if (root / '.git').exists() and git(root, 'status', '--porcelain', '-uall', '--', *paths):
        raise ValueError(f'Uncommitted TestFlight inputs in {root.name}. Commit them before signing or uploading.')


def check_ref(root, ref, paths):
    if git(root, 'rev-list', '-1', f'HEAD..{ref}') and git(root, 'diff', '--name-only', ref, 'HEAD', '--', *paths):
        raise ValueError(f'Stale TestFlight checkout in {root.name}. Integrate {ref} first.')


def sibling_paths(lock, crates):
    # Path dependencies have no checksum in Cargo.lock. Include exactly those
    # sibling crates, not the user's entire Jcode checkout or its build cache.
    return sorted(['Cargo.toml', *(
        f'crates/{package["name"]}' for package in tomllib.loads(lock)['package']
        if 'source' not in package and package['name'] not in {'jcode-mobile', *crates})])


def source(root):
    # git archive substitutes the same epoch and hash read by the Rust stamp.
    if (root / '.git').exists():
        revision = git(root, 'log', '-1', '--format=%ct+%H')
        refs = git(root, 'for-each-ref', '--format=%(refname)', 'refs/heads/main', 'refs/remotes/origin/main').splitlines()
        if not refs:
            raise ValueError('Fetch main before checking TestFlight sources.')
        for ref in refs:
            check_ref(root, ref, MOBILE)
    else:
        match = re.search(r'let archive = "(\d+\+[0-9a-f]{40})";', (root / STAMP).read_text())
        if not match:
            raise ValueError('Build from a Git checkout or a git archive of the release commit.')
        revision = match[1]

    sibling = root.parent / 'jcode'
    crates = {path.name for path in (root / 'crates').iterdir()}
    paths = sibling_paths((root / 'Cargo.lock').read_text(), crates)

    digest = hashlib.sha256()
    for base, inputs in ((root, MOBILE), (sibling, paths)):
        clean(base, inputs)
        for item in inputs:
            path = base / item
            for file in sorted(path.rglob('*')) if path.is_dir() else [path]:
                if file.is_symlink():
                    raise ValueError(f'Unexpected symlink in TestFlight inputs: {file.name}')
                if file.is_dir():
                    continue
                data = file.read_bytes()
                if file == root / STAMP:
                    data = data.replace(f'let archive = "{revision}";'.encode(), b'let archive = "$Format:%ct+%H$";')
                key = ('mobile/' if base == root else 'jcode/') + file.relative_to(base).as_posix()
                digest.update(key.encode() + b'\0' + hashlib.sha256(data).digest())
    epoch, commit = revision.split('+')
    stamp = datetime.fromtimestamp(int(epoch), timezone.utc).strftime('%Y%m%d-%H%M') + '+' + commit[:8]
    return commit, digest.hexdigest(), stamp


def committed(repo, revision, inputs, prefix, blobs):
    """The digest records of committed inputs, in the same order as source()."""
    files = []
    for line in filter(None, git(repo, 'ls-tree', '-rz', '--full-tree', revision, '--', *inputs).split('\0')):
        meta, name = line.split('\t', 1)
        mode, _, oid = meta.split()
        if mode == '120000':
            raise ValueError(f'Unexpected symlink in TestFlight inputs: {Path(name).name}')
        if oid not in blobs:
            data = subprocess.check_output(['git', '-C', repo, 'cat-file', 'blob', oid])
            blobs[oid] = hashlib.sha256(data).digest()
        files.append((name, blobs[oid]))
    records = b''
    for item in inputs:
        inside = [file for file in files if file[0] == item or file[0].startswith(item + '/')]
        for name, digest in sorted(inside, key=lambda file: Path(file[0])):
            records += (prefix + name).encode() + b'\0' + digest
    return records


def contains(repo, ancestor, revision):
    return subprocess.run(['git', '-C', repo, 'merge-base', '--is-ancestor', ancestor, revision],
                          stderr=subprocess.DEVNULL).returncode == 0


def previous_release(root, ordinal):
    # Newest first. A superseded candidate can share the uploaded build's number.
    entries = re.split(r'^## Build ', (root / 'docs/TESTFLIGHT.md').read_text(), flags=re.MULTILINE)[1:]
    for entry in entries:
        if re.search(rf'JcodeTestFlightOrdinal\W+{ordinal}\b', entry):
            if match := re.search(r'Signed Mobile\W+([0-9a-f]{40})\b', entry):
                return match[1]
    raise ValueError(f'Record the signed Mobile commit of #{ordinal} in docs/TESTFLIGHT.md first.')


def verify_upload(info):
    """Check the commit that was signed, not whatever main has become since.

    Later work belongs in the next build. It never revokes this one.
    """
    revision = info.get('JcodeSourceRevision')
    if not isinstance(revision, str) or not re.fullmatch('[0-9a-f]{40}', revision):
        raise ValueError('Missing TestFlight source revision. Rebuild from a commit on main.')
    refs = git(ROOT, 'for-each-ref', '--format=%(refname)', 'refs/heads/main', 'refs/remotes/origin/main').splitlines()
    on = [ref for ref in refs if contains(ROOT, revision, ref)]
    if not on:
        raise ValueError(f'TestFlight revision {revision[:8]} is not on main. Integrate it first.')
    # Never take away something testers already have.
    previous = previous_release(ROOT, int(info['JcodeTestFlightOrdinal']) - 1)
    if not contains(ROOT, previous, revision):
        raise ValueError(f'TestFlight revision {revision[:8]} is missing the previous release {previous[:8]}.')

    crates = {Path(name).name for name in git(ROOT, 'ls-tree', '--name-only', revision, 'crates/').splitlines()}
    paths = sibling_paths(git(ROOT, 'show', f'{revision}:Cargo.lock'), crates)
    sibling = ROOT.parent / 'jcode'
    blobs = {}
    mobile = committed(ROOT, revision, MOBILE, 'mobile/', blobs)
    # The app records one digest for both repositories. Find the Jcode commit
    # that reproduces it, so uncommitted dependencies never match.
    for commit in git(sibling, 'rev-list', '--full-history', '--max-count=200', 'HEAD', '--', *paths).splitlines():
        records = mobile + committed(sibling, commit, paths, 'jcode/', blobs)
        if hashlib.sha256(records).hexdigest() == info.get('JcodeSourceSHA256'):
            break
    else:
        raise ValueError(f'The IPA does not match committed inputs at {revision[:8]}. Rebuild from that commit.')
    later = git(ROOT, 'rev-list', '--count', f'{revision}..{on[0]}', '--', *MOBILE)
    print(f'Verified TestFlight inputs: signed {revision[:8]}, Jcode inputs {commit[:8]}. '
          f'Later app commits left for the next build: {later}')


if __name__ == '__main__':
    try:
        commit, digest, stamp = source(ROOT)
        if len(sys.argv) > 1 and stamp.encode() not in Path(sys.argv[1]).read_bytes():
            raise ValueError(f'Stale iOS executable. Expected {stamp}. Use a fresh target directory.')
        print(commit, digest)
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        sys.exit(f'Cannot verify TestFlight source: {exc}')
