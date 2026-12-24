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


def source(root, *, upload=False):
    # git archive substitutes the same epoch and hash read by the Rust stamp.
    if (root / '.git').exists():
        revision = git(root, 'log', '-1', '--format=%ct+%H')
        refs = git(root, 'for-each-ref', '--format=%(refname)', 'refs/heads/main', 'refs/remotes/origin/main').splitlines()
        if not refs:
            raise ValueError('Fetch main before checking TestFlight sources.')
        for ref in refs:
            if git(root, 'rev-list', '-1', f'HEAD..{ref}') and git(root, 'diff', '--name-only', ref, 'HEAD', '--', *MOBILE):
                raise ValueError(f'Stale TestFlight checkout. Integrate {ref} first.')
    elif not upload:
        match = re.search(r'let archive = "(\d+\+[0-9a-f]{40})";', (root / STAMP).read_text())
        if not match:
            raise ValueError('Build from a Git checkout or a git archive of the release commit.')
        revision = match[1]
    else:
        raise ValueError('Upload from the current Git checkout, not a frozen source archive.')

    # Path dependencies have no checksum in Cargo.lock. Include exactly those
    # sibling crates, not the user's entire Jcode checkout or its build cache.
    sibling = root.parent / 'jcode'
    paths = ['Cargo.toml']
    for package in tomllib.loads((root / 'Cargo.lock').read_text())['package']:
        name = package['name']
        if 'source' not in package and name != 'jcode-mobile' and not (root / 'crates' / name).is_dir():
            paths.append(f'crates/{name}')

    digest = hashlib.sha256()
    for base, inputs in ((root, MOBILE), (sibling, sorted(paths))):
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


def verify_upload(info):
    revision = info.get('JcodeSourceRevision')
    if not isinstance(revision, str) or not re.fullmatch('[0-9a-f]{40}', revision):
        raise ValueError('Missing TestFlight source revision. Rebuild from current main.')
    current, digest, _ = source(ROOT, upload=True)
    if info.get('JcodeSourceSHA256') != digest:
        raise ValueError(f'Stale TestFlight inputs ({revision[:8]} vs {current[:8]}). Rebuild from current main.')
    if git(ROOT, 'merge-base', revision, current) != revision:
        raise ValueError('TestFlight revision is not in this checkout. Integrate it into main first.')
    print(f'Verified TestFlight inputs: signed {revision[:8]}, checkout {current[:8]}')


if __name__ == '__main__':
    try:
        commit, digest, stamp = source(ROOT)
        if len(sys.argv) > 1 and stamp.encode() not in Path(sys.argv[1]).read_bytes():
            raise ValueError(f'Stale iOS executable. Expected {stamp}. Use a fresh target directory.')
        print(commit, digest)
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        sys.exit(f'Cannot verify TestFlight source: {exc}')
