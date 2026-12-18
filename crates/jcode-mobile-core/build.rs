//! Stamp the mobile source, independently of Apple's version and build number.
use chrono::DateTime;
use std::path::Path;
use std::process::Command;
use std::time::SystemTime;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !text.is_empty()).then_some(text)
}

fn checkout() -> Option<String> {
    // Don't accidentally identify an enclosing repository in a source export.
    if !Path::new("../../.git").exists() {
        return None;
    }
    // A checkout changes HEAD, but a commit normally changes only its branch.
    // Resolve paths through Git to support both linked and detached worktrees.
    for name in [Some("HEAD".into()), git(&["symbolic-ref", "-q", "HEAD"])]
        .into_iter()
        .flatten()
    {
        if let Some(path) = git(&["rev-parse", "--git-path", &name]) {
            // A packed ref has no loose file until the branch moves again.
            if let Some(input) = Path::new(&path).ancestors().find(|p| p.exists()) {
                println!("cargo:rerun-if-changed={}", input.display());
            }
        }
    }
    git(&["log", "-1", "--format=%ct+%H"])
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    println!("cargo:rerun-if-env-changed=JCODE_BUILD_GIT_HASH");
    // A commit timestamp, unlike a commit count, agrees across full and
    // shallow checkouts and `git archive` (expanded via .gitattributes).
    let archive = "$Format:%ct+%H$";
    let source = if archive.starts_with('$') {
        checkout()
    } else {
        Some(archive.to_owned())
    };
    let (epoch, hash) = match source.as_deref().and_then(|s| s.split_once('+')) {
        Some((time, hash)) => (time.parse().ok(), hash.to_owned()),
        None => {
            // Source-only builders may omit .git. Restamp when code changes.
            for path in [
                "src",
                "../../src",
                "../../Cargo.lock",
                "../../ios-ext/Sources",
            ] {
                println!("cargo:rerun-if-changed={path}");
            }
            let epoch = std::env::var("SOURCE_DATE_EPOCH")
                .ok()
                .and_then(|s| s.parse().ok());
            (
                epoch,
                std::env::var("JCODE_BUILD_GIT_HASH").unwrap_or_default(),
            )
        }
    };
    let time = epoch
        .and_then(|s| DateTime::from_timestamp(s, 0))
        .unwrap_or_else(|| SystemTime::now().into());
    let mut id = time.format("%Y%m%d-%H%M").to_string();
    if hash.len() >= 7 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        id.push('+');
        id.push_str(&hash[..8.min(hash.len())]);
    }
    println!("cargo:rustc-env=JCODE_MOBILE_DEV_ID={id}");
}
