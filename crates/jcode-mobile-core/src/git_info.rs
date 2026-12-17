//! Bounded, read-only Git metadata over the account's pinned inspection SSH.
use crate::cloud;
use serde::Deserialize;

const INVALID: &str = "Git inspection failed or returned an invalid response";
/// Returned when the directory exists but is not inside a Git work tree.
pub const NOT_A_REPOSITORY: &str = "This directory is not inside a Git repository";
const MAX_OUTPUT: usize = 64 * 1024;
const MAX_COMMITS: usize = 10;

/// Display-only Git history. Empty subjects are intentionally withheld, and a
/// missing pair of line counts is distinct from a known empty commit.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RecentCommit {
    pub hash: String,
    pub subject: String,
    /// Commit time in Unix seconds, not session time.
    pub timestamp: u64,
    pub added: Option<u32>,
    pub removed: Option<u32>,
    /// Only a matching live computer can explicitly attribute a commit.
    #[serde(default)]
    pub session: bool,
}

fn hidden_char(c: char) -> bool {
    // Include Unicode format controls (not covered by char::is_control),
    // directional overrides, and the Unicode line and paragraph separators.
    c.is_control()
        || (c != ' ' && c.is_whitespace())
        || matches!(c,
            '\u{ad}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}'
            | '\u{890}'..='\u{891}' | '\u{8e2}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}' | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0001}'
            | '\u{e0020}'..='\u{e007f}')
}

// Keep these constraints in sync with desktop presence and the relay.
fn safe_subject(subject: &str) -> bool {
    if subject.len() > 120 || subject.contains(['/', '\\', '@']) || subject.chars().any(hidden_char)
    {
        return false;
    }
    let lower = subject.to_ascii_lowercase();
    #[rustfmt::skip]
    const MARKERS: &[&str] = &[
        "www.", "localhost", "sk-", "jck_", "ghp_", "gho_", "ghu_", "ghs_", "ghr_",
        "github_pat_", "glpat-", "xoxb-", "xoxa-", "xoxp-", "xoxr-", "xoxs-",
        "akia", "aiza", "eyj", "ya29.", "bearer ", "private key",
    ];
    if MARKERS.iter().any(|needle| lower.contains(needle)) {
        return false;
    }
    let compact = lower.replace([' ', '-', '_', '"', '\''], "");
    if compact.match_indices([':', '=']).any(|(i, _)| {
        [
            "apikey",
            "password",
            "passwd",
            "token",
            "secret",
            "authorization",
        ]
        .iter()
        .any(|label| compact[..i].ends_with(label))
    }) {
        return false;
    }
    !lower
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .any(|s| s.trim_matches('.').parse::<std::net::Ipv4Addr>().is_ok())
        && !lower
            .split(|c: char| !c.is_ascii_hexdigit() && c != ':')
            .any(|s| s.len() > 2 && s.parse::<std::net::Ipv6Addr>().is_ok())
}

// Optional history is all-or-nothing. Never let malformed metadata erase an
// otherwise usable Git summary, presence record, or SSH inspection result.
pub(crate) fn commit_rows(value: serde_json::Value, live: bool) -> Option<Vec<RecentCommit>> {
    let serde_json::Value::Array(values) = value else {
        return None;
    };
    if values.len() > MAX_COMMITS {
        return None;
    }
    let mut rows: Vec<RecentCommit> = Vec::with_capacity(values.len());
    for value in values {
        value.as_object()?;
        let mut row: RecentCommit = serde_json::from_value(value).ok()?;
        if row.hash.len() != 10
            || !row
                .hash
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            || row.timestamp > 4_102_444_800
            || row.added.is_some() != row.removed.is_some()
            || rows
                .last()
                .is_some_and(|last| row.timestamp > last.timestamp)
            || rows.iter().any(|other| other.hash == row.hash)
            || !safe_subject(&row.subject)
        {
            return None;
        }
        row.session &= live;
        rows.push(row);
    }
    Some(rows)
}

fn cloud_commits<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<RecentCommit>>, D::Error> {
    Ok(commit_rows(serde_json::Value::deserialize(d)?, false))
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitSnapshot {
    pub root: String,
    pub branch: String,
    pub status: String,
    /// Up to ten newline-separated `short hash\tsubject\trelative age` records.
    pub recent_commits: String,
    /// Bounded history from a recent inspector. Older ones only send text.
    #[serde(default, deserialize_with = "cloud_commits")]
    pub commits: Option<Vec<RecentCommit>>,
    /// Per-file additions/deletions relative to HEAD, including staged changes.
    #[serde(default)]
    pub diff_stat: String,
    /// Local commits not in the configured upstream, or zero without an upstream.
    #[serde(default)]
    pub ahead: u32,
    /// Upstream commits not in HEAD, or zero without an upstream.
    #[serde(default)]
    pub behind: u32,
}

/// Inspect an existing repository, without fetching, writing the index, running
/// hooks or starting the API server. Detached and unborn HEADs are supported.
/// SSH execution is bounded to eight seconds and 64 KiB, including stderr.
/// Provisioning and pinned SSH authentication retain their separate deadlines.
pub fn inspect(account: &cloud::Account, working_dir: &str) -> Result<GitSnapshot, String> {
    inspection_command(working_dir)?;
    let ssh = cloud::inspection_ssh(account)?;
    let output = match ssh.inspect_git(working_dir) {
        Ok(output) => output,
        // A reused master may have died while the app was suspended.
        // Reconnect once instead of reporting a stale socket as a Git failure.
        Err(_) if ssh.is_closed() => {
            cloud::forget_inspection_ssh(&ssh);
            cloud::inspection_ssh(account)?
                .inspect_git(working_dir)
                .map_err(|_| INVALID.to_string())?
        }
        Err(_) => return Err(INVALID.to_string()),
    };
    parse(&output)
}

pub(crate) fn inspection_command(working_dir: &str) -> Result<String, String> {
    if working_dir.is_empty()
        || working_dir.len() > 4096
        || working_dir.chars().any(char::is_control)
    {
        return Err("Invalid Git working directory".into());
    }
    let quoted = format!("'{}'", working_dir.replace('\'', "'\"'\"'"));
    Ok(format!(
        "python3 -I -B - {quoted} <<'JCODE_GIT_INSPECT'\n{SCRIPT}\nJCODE_GIT_INSPECT"
    ))
}

// No remote/config listing, patch contents, credential helpers, network commands,
// external diff, hooks or pager. Pipe reads and process lifetime are both bounded.
const SCRIPT: &str = r#"import os, sys, json, subprocess, selectors, time, re, ipaddress
end = time.monotonic() + 6
sys.argv[1] = os.path.expanduser(sys.argv[1])
budget = 48000
env = {k:v for k,v in os.environ.items() if not k.startswith('GIT_')}
env.update(GIT_OPTIONAL_LOCKS='0', GIT_TERMINAL_PROMPT='0', GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL='/dev/null', GIT_NO_LAZY_FETCH='1', GIT_ALLOW_PROTOCOL='', LC_ALL='C')
def git(args, optional=False):
    global budget
    p = subprocess.Popen(['git', '--no-pager', '--no-optional-locks', '-c', 'core.fsmonitor=false', '-c', 'core.hooksPath=/dev/null', '-C', sys.argv[1]] + args, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    try:
        out = bytearray()
        with selectors.DefaultSelector() as sel:
            sel.register(p.stdout, selectors.EVENT_READ)
            while sel.get_map():
                remaining = end - time.monotonic()
                if remaining <= 0: raise RuntimeError()
                for key, event in sel.select(remaining):
                    data = os.read(key.fileobj.fileno(), 4096)
                    budget -= len(data)
                    if budget < 0: raise RuntimeError()
                    if data: out.extend(data)
                    else: sel.unregister(key.fileobj)
        rc = p.wait(timeout=max(0.001, end-time.monotonic()))
        if rc and not optional: raise RuntimeError()
        return None if rc else out.decode('utf-8', 'replace').rstrip('\n')
    finally:
        if p.poll() is None: p.kill()
        p.wait()
        p.stdout.close()
def clean(s):
    # Defense in depth for credentials embedded in a filename.
    s = re.sub(r'([a-zA-Z][a-zA-Z0-9+.-]*://)[^/\s]*@', r'\1[redacted]@', s)
    return ''.join(c if c in '\n\t' or ord(c) >= 32 and ord(c) != 127 else '?' for c in s)
def subject(s):
    # Withhold suspicious subjects in BOTH representations before crossing SSH.
    if not s.isprintable() or '\ufffd' in s: return ''
    if re.search(r'[/\\@]|www\.|localhost|(?:[0-9]{1,3}\.){3}[0-9]{1,3}|sk-|jck_|gh[pousr]_|github_pat_|glpat-|xox[baprs]-|akia|aiza|eyj|ya29\.|bearer\s|private key', s, re.I): return ''
    if re.search(r'(?:apikey|password|passwd|token|secret|authorization)[:=]', re.sub(r'''[\s_"'-]''', '', s), re.I): return ''
    if ':' in s:
        for addr in re.findall(r'[a-fA-F0-9:]{3,}', s):
            try: ipaddress.IPv6Address(addr)
            except ValueError: continue
            return ''
    return s.encode('utf-8')[:120].decode('utf-8', 'ignore').rstrip()
def history(head):
    # One walk, no filenames, patches, notes, author identity or message bodies.
    # NUL framing prevents tabs and stat-like subjects from forging rows.
    log = git(['log', '-10', '--root', '--diff-merges=first-parent', '--shortstat',
               '--no-show-signature', '--no-decorate', '--no-notes', '--no-color',
               '--no-ext-diff', '--no-textconv', '--ignore-submodules=all', '--encoding=UTF-8',
               '--format=%x00%H%x00%ct%x00%ar%x00%s%x00', 'HEAD', '--'], True)
    if not log: return None, ''
    fields = log.split('\0')
    if fields[0] or (len(fields)-1) % 5 or len(fields) > 51: return None, ''
    rows, text, seen = [], [], set()
    for i in range(1, len(fields), 5):
        oid, timestamp, age, title, stat = fields[i:i+5]
        if not re.fullmatch(r'[0-9a-f]{40}(?:[0-9a-f]{24})?', oid) or not timestamp.isdigit(): break
        stamp = int(timestamp)
        if i == 1 and (oid != head or stamp > 4102444800): break
        if oid[:10] in seen or (rows and stamp > rows[-1]['timestamp']): continue
        seen.add(oid[:10])
        row = dict(hash=oid[:10], timestamp=stamp, subject=subject(title))
        # C locale. Absent insertion/deletion clauses mean zero. Unexpected
        # output is unknown, never a zero count inferred from a parse failure.
        stat = stat.strip()
        m = re.fullmatch(r'[0-9]+ files? changed(?:, ([0-9]+) insertions?\(\+\))?(?:, ([0-9]+) deletions?\(-\))?', stat)
        if not stat:
            row.update(added=0, removed=0)
        elif m:
            added, removed = (int(n or '0') for n in m.groups())
            if max(added, removed) < 2**32: row.update(added=added, removed=removed)
        rows.append(row)
        text.append('\t'.join([row['hash'], row['subject'], age]))
    return rows or None, '\n'.join(text)
try:
    root = git(['rev-parse', '--show-toplevel'], True)
    if root is None:
        if not os.path.isdir(sys.argv[1]): raise RuntimeError()
        print('JCODE_GIT_NOT_REPO')
        raise SystemExit(0)
    branch = git(['symbolic-ref', '--quiet', '--short', 'HEAD'], True) or '(detached HEAD)'
    status = git(['status', '--porcelain=v1', '--untracked-files=normal', '--ignore-submodules=all'])
    head = git(['rev-parse', '--verify', 'HEAD'], True)
    commits, recent = history(head) if head else ([], '')
    diff_args = ['diff', '--no-ext-diff', '--no-textconv', '--ignore-submodules=all', '--numstat']
    diff_stat = git(diff_args + (['HEAD'] if head else ['--cached']) + ['--'])
    counts = git(['rev-list', '--left-right', '--count', 'HEAD...@{upstream}', '--'], True) if head else None
    ahead, behind = map(int, counts.split()) if counts else (0, 0)
    data = dict(root=clean(root), branch=clean(branch), status=clean(status), recent_commits=recent,
                commits=commits, diff_stat=clean(diff_stat), ahead=ahead, behind=behind)
    response = 'JCODE_GIT_V1\n' + json.dumps(data)
    if len(response) >= 65536: raise RuntimeError()
    print(response)
except Exception:
    raise SystemExit(1)
"#;

fn parse(bytes: &[u8]) -> Result<GitSnapshot, String> {
    let invalid = || INVALID.to_string();
    if bytes.len() > MAX_OUTPUT {
        return Err(invalid());
    }
    if bytes.trim_ascii() == b"JCODE_GIT_NOT_REPO" {
        return Err(NOT_A_REPOSITORY.to_string());
    }
    let json = bytes.strip_prefix(b"JCODE_GIT_V1\n").ok_or_else(invalid)?;
    let mut snapshot: GitSnapshot = serde_json::from_slice(json).map_err(|_| invalid())?;
    if !snapshot.root.starts_with('/')
        || snapshot.root.len() > 4096
        || snapshot.branch.is_empty()
        || snapshot.branch.len() > 4096
        || [
            &snapshot.root,
            &snapshot.branch,
            &snapshot.status,
            &snapshot.recent_commits,
            &snapshot.diff_stat,
        ]
        .iter()
        .any(|s| s.chars().any(|c| c.is_control() && c != '\n' && c != '\t'))
    {
        return Err(invalid());
    }
    // An older or malformed inspector must not bypass subject checks via the
    // text fallback. Both old `hash subject` and tab-delimited lines are safe.
    if snapshot.recent_commits.lines().count() > MAX_COMMITS
        || snapshot
            .recent_commits
            .lines()
            .any(|line| line.split('\t').count() > 3 || !line.split('\t').all(safe_subject))
    {
        snapshot.recent_commits.clear();
    }
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn legacy_snapshot_defaults_new_metadata() {
        let snapshot = parse(b"JCODE_GIT_V1\n{\"root\":\"/x\",\"branch\":\"main\",\"status\":\"\",\"recent_commits\":\"abc subject\"}").unwrap();
        assert_eq!(snapshot.recent_commits, "abc subject");
        assert!(snapshot.commits.is_none());
        assert!(snapshot.diff_stat.is_empty());
        assert_eq!((snapshot.ahead, snapshot.behind), (0, 0));
    }

    #[test]
    fn cloud_never_trusts_session_attribution_or_unsafe_fallback_text() {
        use serde_json::json;
        let mut data = json!({
            "root":"/repo", "branch":"main", "status":"", "ahead":1,
            "recent_commits":"0123456789\tSafe title\t2 days ago",
            "commits":[{"hash":"0123456789", "subject":"Safe title", "timestamp":1, "session":true}]
        });
        let read =
            |data: &serde_json::Value| parse(format!("JCODE_GIT_V1\n{data}").as_bytes()).unwrap();
        let snapshot = read(&data);
        let row = &snapshot.commits.as_ref().unwrap()[0];
        assert!(!row.session);
        assert_eq!((row.added, row.removed), (None, None));
        data["commits"][0]["added"] = json!(1);
        let snapshot = read(&data);
        assert!(snapshot.commits.is_none());
        assert_eq!(
            snapshot.recent_commits,
            "0123456789\tSafe title\t2 days ago"
        );
        data["commits"][0]["removed"] = json!(0);
        data["commits"][0]["subject"] = json!("ghp_private");
        data["recent_commits"] = json!("0123456789\tghp_private\t2 days ago");
        let snapshot = read(&data);
        assert!(snapshot.commits.is_none() && snapshot.recent_commits.is_empty());
        assert_eq!(snapshot.ahead, 1);
    }

    #[test]
    fn subjects_are_single_line_bounded_display_text_not_credentials_or_addresses() {
        for good in [
            "",
            "feat(git): Add line counts",
            "Fix issue #48",
            "修正",
            &"界".repeat(40),
        ] {
            assert!(safe_subject(good));
        }
        for bad in [
            &"界".repeat(41),
            "a\nsecond",
            "a\tfake",
            "\u{7f}",
            "\u{85}",
            "\u{ad}",
            "a\u{202e}txt",
            "\u{2066}",
            "\u{feff}",
            "\u{200b}",
            "line\u{2028}break",
            "https://example.org",
            "www.example.org",
            "user@example.org",
            "a/b",
            "C:\\Users",
            "local 10.2.3.4:4000",
            "host [fd00::1]",
            "::1",
            "localhost:8080",
            "new sk-test",
            "jck_example",
            "GHP_example",
            "github_pat_x",
            "glpat-x",
            "xoxb-x",
            "AKIAexample",
            "AIzaExample",
            "eyJexample",
            "ya29.fake",
            "Bearer demo",
            "API_KEY = test",
            "Password:test",
            "token=foo",
            "client_secret = foo",
            "-----BEGIN PRIVATE KEY-----",
        ] {
            assert!(!safe_subject(bad), "{bad:?}");
        }
    }

    #[test]
    fn non_repository_is_reported_distinctly() {
        assert_eq!(
            parse(b"JCODE_GIT_NOT_REPO\n").unwrap_err(),
            NOT_A_REPOSITORY
        );
    }

    #[test]
    fn rejects_invalid_input_and_untrusted_responses() {
        for path in ["", "x\nwhoami", "x\0", &"x".repeat(4097)] {
            assert!(inspection_command(path).is_err());
        }
        for bytes in [b"secret-token".to_vec(), vec![b'x'; MAX_OUTPUT + 1],
            b"JCODE_GIT_V1\n{\"root\":\"/x\",\"branch\":\"main\",\"status\":\"\",\"recent_commits\":\"\",\"secret\":true}".to_vec()] {
            assert_eq!(parse(&bytes).unwrap_err(), INVALID);
        }
    }

    #[cfg(unix)]
    #[test]
    fn real_repository_is_read_only_and_shell_quoted() {
        let root = std::env::temp_dir().join(format!(
            "jcode-git-' ; $(touch INJECTED)-{}",
            uuid::Uuid::new_v4()
        ));
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "git fixture failed");
        };
        git(&["init", "-b", "main"]);
        let commit = |subject: &str| {
            git(&[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "--allow-empty",
                "-m",
                subject,
            ]);
        };
        let inspect_local = || {
            let output = Command::new("sh")
                .args(["-c", &inspection_command(root.to_str().unwrap()).unwrap()])
                .output()
                .unwrap();
            assert!(output.status.success(), "inspection failed");
            assert!(output.stderr.is_empty());
            parse(&output.stdout).unwrap()
        };
        let unborn = inspect_local();
        assert_eq!(unborn.branch, "main");
        assert!(unborn.recent_commits.is_empty());
        assert_eq!(unborn.commits, Some(vec![]));
        assert!(unborn.diff_stat.is_empty());
        assert_eq!((unborn.ahead, unborn.behind), (0, 0));
        std::fs::write(root.join("tracked"), "original").unwrap();
        git(&["add", "tracked"]);
        assert_eq!(inspect_local().diff_stat, "1\t0\ttracked");
        commit("first https://user:secret@example.com/repo");
        git(&[
            "remote",
            "add",
            "origin",
            "https://user:REMOTE_SECRET@example.com/repo",
        ]);
        git(&["branch", "upstream"]);
        git(&["branch", "--set-upstream-to=upstream"]);
        commit("local");
        assert_eq!((inspect_local().ahead, inspect_local().behind), (1, 0));
        git(&["checkout", "upstream"]);
        commit("upstream");
        git(&["checkout", "main"]);
        assert_eq!((inspect_local().ahead, inspect_local().behind), (1, 1));
        std::fs::write(root.join("staged"), "staged\n").unwrap();
        git(&["add", "staged"]);
        let index = std::fs::read(root.join(".git/index")).unwrap();
        std::fs::write(root.join("tracked"), "modified").unwrap();
        std::fs::write(root.join("untracked"), "private content").unwrap();
        let snapshot = inspect_local();
        assert_eq!(snapshot.root, root.to_str().unwrap());
        assert!(snapshot.status.contains(" M tracked"));
        assert!(snapshot.status.contains("?? untracked"));
        assert!(snapshot.diff_stat.contains("1\t0\tstaged"));
        assert!(snapshot.diff_stat.contains("1\t1\ttracked"));
        assert!(!snapshot.diff_stat.contains("untracked"));
        let rows = snapshot.commits.as_ref().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].subject, "local");
        assert_eq!((rows[0].added, rows[0].removed), (Some(0), Some(0)));
        assert!(rows[1].subject.is_empty());
        assert_eq!((rows[1].added, rows[1].removed), (Some(1), Some(0)));
        assert_eq!(snapshot.recent_commits.lines().count(), rows.len());
        for (row, line) in rows.iter().zip(snapshot.recent_commits.lines()) {
            let columns: Vec<_> = line.split('\t').collect();
            assert_eq!(columns.len(), 3);
            assert_eq!(columns[0], row.hash);
            assert_eq!(columns[1], row.subject);
            assert!(!columns[2].is_empty());
            assert!(row.timestamp > 0 && !row.session);
        }
        assert!(!snapshot.recent_commits.contains("https://"));
        assert!(!format!("{snapshot:?}").contains("secret"));
        assert!(!format!("{snapshot:?}").contains("REMOTE_SECRET"));
        assert_eq!(std::fs::read(root.join(".git/index")).unwrap(), index);
        assert!(!root.join(".git/index.lock").exists());
        git(&["checkout", "--detach"]);
        assert_eq!(inspect_local().branch, "(detached HEAD)");
        std::fs::write(root.join("tracked"), "new\nlines\n").unwrap();
        git(&["add", "tracked"]);
        commit("Replace one line with two and add staged");
        std::fs::write(root.join("tracked"), "").unwrap();
        git(&["add", "tracked"]);
        commit("Delete both lines");
        for title in [
            "fake\t3 files changed, 99 insertions(+)",
            "ghp_private",
            "192.168.0.1",
            "direction\u{202e}override",
            "[fd00::1]",
            "API_KEY=private",
            &format!("{} ghp_hidden", "x".repeat(120)),
            &format!("{}界", "x".repeat(119)),
        ] {
            commit(title);
        }
        // The log must not execute configured external diff or textconv drivers.
        git(&["config", "diff.external", "false"]);
        git(&["config", "diff.fixture.textconv", "false"]);
        std::fs::write(root.join(".git/info/attributes"), "tracked diff=fixture\n").unwrap();
        let bounded = inspect_local();
        let rows = bounded.commits.unwrap();
        assert_eq!(rows.len(), 10);
        assert_eq!(bounded.recent_commits.lines().count(), 10);
        let head = std::fs::read_to_string(root.join(".git/HEAD")).unwrap();
        assert_eq!(rows[0].hash, &head[..10]);
        assert_eq!(rows[0].subject, "x".repeat(119));
        assert!(rows[1..8].iter().all(|row| row.subject.is_empty()));
        assert_eq!((rows[8].added, rows[8].removed), (Some(0), Some(2)));
        assert_eq!((rows[9].added, rows[9].removed), (Some(3), Some(1)));
        let output = Command::new("sh")
            .args([
                "-c",
                &inspection_command(root.join("missing").to_str().unwrap()).unwrap(),
            ])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty() && output.stderr.is_empty());
        let plain = std::env::temp_dir().join(format!("jcode-git-plain-{}", uuid::Uuid::new_v4()));
        let _plain_cleanup = Cleanup(plain.clone());
        std::fs::create_dir_all(&plain).unwrap();
        let output = Command::new("sh")
            .args(["-c", &inspection_command(plain.to_str().unwrap()).unwrap()])
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(parse(&output.stdout).unwrap_err(), NOT_A_REPOSITORY);
        commit(&"x".repeat(50000));
        let output = Command::new("sh")
            .args(["-c", &inspection_command(root.to_str().unwrap()).unwrap()])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty() && output.stderr.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn remote_script_kills_a_stalled_git_process() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("jcode-git-timeout-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let fake = root.join("git");
        std::fs::write(&fake, "#!/usr/bin/python3\nimport time\ntime.sleep(60)\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
        let start = std::time::Instant::now();
        let output = Command::new("/bin/sh")
            .args(["-c", &inspection_command("/unused").unwrap()])
            .env("PATH", format!("{}:/usr/bin:/bin", root.display()))
            .output()
            .unwrap();
        let elapsed = start.elapsed();
        std::fs::remove_dir_all(root).unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty() && output.stderr.is_empty());
        assert!(elapsed < std::time::Duration::from_secs(9));
    }
}
