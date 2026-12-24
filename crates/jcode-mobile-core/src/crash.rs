//! Crash capture: a panic hook writes a report (location, backtrace, build,
//! OS, and outside iOS the panic message) to the app data dir. On iOS both
//! capture and upload require an opted-in login. The next launch posts to
//! `POST /v1/mobile/crash` and deletes it. The hook runs before unwinding, so
//! it also works with `panic = "abort"` release profiles.

use std::path::{Path, PathBuf};

use crate::cloud::{Account, CLIENT_NAME, DEFAULT_API_BASE};

/// Server cap is 64 KB for the whole JSON body; keep the report under it.
pub const MAX_REPORT_BYTES: usize = 60 * 1024;
const FILE_NAME: &str = "crash-report.txt";

/// Where the report lives: `~/Documents` on iOS (the app container), the XDG
/// data dir elsewhere.
pub fn default_path() -> PathBuf {
    #[cfg(target_os = "ios")]
    let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Documents"));
    #[cfg(not(target_os = "ios"))]
    let base = dirs::data_dir().map(|d| d.join("jcode-mobile"));
    base.unwrap_or_else(std::env::temp_dir).join(FILE_NAME)
}

/// Ask the installed bundle, not an XML parser: iOS also uses binary plists.
#[cfg(target_os = "ios")]
fn bundle_string(key: &str) -> Option<String> {
    use core_foundation::{bundle::CFBundle, string::CFString};
    CFBundle::main_bundle()
        .info_dictionary()
        .find(&CFString::new(key))?
        .downcast::<CFString>()
        .map(|s| s.to_string())
        .filter(|s| !s.trim().is_empty())
}

#[cfg(not(target_os = "ios"))]
fn bundle_string(key: &str) -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let text = std::fs::read_to_string(exe.parent()?.join("Info.plist")).ok()?;
    plist_string(&text, key)
}

#[cfg(any(not(target_os = "ios"), test))]
fn plist_string(text: &str, key: &str) -> Option<String> {
    let (_, rest) = text.split_once(&format!("<key>{key}</key>"))?;
    let rest = rest.trim_start().strip_prefix("<string>")?;
    let value = rest.split_once("</string>")?.0.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// The Apple build ID is the lookup key for archived symbols, not a counter.
pub fn bundle_version() -> Option<String> {
    bundle_string("CFBundleVersion")
}

/// Only distribution builds carry a TestFlight ordinal. Never infer it from
/// timestamps, Git history, local installs, or the current time.
pub fn testflight_ordinal() -> Option<u32> {
    parse_ordinal(&bundle_string("JcodeTestFlightOrdinal")?)
}

fn parse_ordinal(value: &str) -> Option<u32> {
    if value.len() > 9 || value.starts_with('0') || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

pub(crate) fn build_identifier() -> String {
    bundle_version().unwrap_or_else(|| concat!("dev.", env!("JCODE_MOBILE_DEV_ID")).into())
}

pub fn os_description() -> String {
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

/// Formats one report. Truncates the backtrace so the file fits the server cap.
pub fn format_report(message: &str, location: Option<&str>, backtrace: &str, build: &str, os: &str) -> String {
    let thread = std::thread::current();
    let mut out = format!(
        "panic: {message}\nlocation: {}\nthread: {}\nbuild: {build}\napp_version: {}\nos: {os}\ntime_unix: {}\n\nbacktrace:\n",
        location.unwrap_or("unknown"),
        thread.name().unwrap_or("<unnamed>"),
        crate::APP_VERSION,
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
    );
    out.push_str(backtrace);
    truncate_utf8(&mut out, MAX_REPORT_BYTES);
    out
}

fn truncate_utf8(s: &mut String, max: usize) {
    if s.len() <= max {
        return;
    }
    let mut cut = max;
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    s.truncate(cut);
}

fn payload_message(info: &std::panic::PanicHookInfo<'_>) -> String {
    let p = info.payload();
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "<non-string panic payload>".into())
}

/// Installs the hook writing to `path`, then chains to the previous hook.
pub fn install_hook(path: PathBuf) {
    let build = build_identifier();
    let os = os_description();
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // Do not capture or upload an unscoped panic on iOS. In particular a
        // later opt-in must not send a report from a previous login or build.
        let scoped;
        let destination = if cfg!(target_os = "ios") {
            let Some(file) = crate::diagnostics::ios_crash_path(&path) else {
                previous(info);
                return;
            };
            scoped = file;
            &scoped
        } else {
            &path
        };
        let loc = info.location().map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()));
        // Raw addresses first: stripped release binaries symbolize to <unknown>,
        // so scripts/crash_fetch.py needs these plus the image base.
        let mut bt = raw_frames();
        bt.push_str(&std::backtrace::Backtrace::force_capture().to_string());
        let message = if cfg!(target_os = "ios") {
            "redacted".into()
        } else {
            payload_message(info)
        };
        let report = format_report(&message, loc.as_deref(), &bt, &build, &os);
        let _ = write_report(destination, &report);
        previous(info);
    }));
}

#[cfg(target_vendor = "apple")]
fn raw_frames() -> String {
    unsafe extern "C" {
        fn backtrace(buf: *mut *mut std::ffi::c_void, size: i32) -> i32;
        fn _dyld_get_image_header(index: u32) -> *const std::ffi::c_void;
    }
    let mut buf = [std::ptr::null_mut(); 128];
    // SAFETY: libSystem APIs; buf is valid for its length, image 0 is the main executable.
    let (n, base) = unsafe { (backtrace(buf.as_mut_ptr(), buf.len() as i32), _dyld_get_image_header(0)) };
    let addrs: Vec<String> = buf[..n.max(0) as usize].iter().map(|p| format!("{:#x}", *p as usize)).collect();
    format!("image_base: {:#x}\nraw_frames: {}\n", base as usize, addrs.join(" "))
}

#[cfg(not(target_vendor = "apple"))]
fn raw_frames() -> String {
    String::new()
}

/// Keeps the first panic of a run (later ones are usually fallout).
fn write_report(path: &Path, report: &str) -> std::io::Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, report)
}

/// Uploads a pending report, deleting it on success (or on a permanent 4xx
/// rejection, so a bad file cannot retry forever).
pub fn upload_pending(path: &Path, account: Option<&Account>) -> Result<bool, String> {
    let Ok(report) = std::fs::read_to_string(path) else { return Ok(false) };
    let build = field(&report, "build: ").unwrap_or_default();
    // An update may have been installed between the crash and this upload.
    let version = field(&report, "app_version: ").unwrap_or_else(|| env!("CARGO_PKG_VERSION").into());
    let os = field(&report, "os: ").unwrap_or_default();
    let base = account.map(|a| a.api_base.as_str()).unwrap_or(DEFAULT_API_BASE).trim_end_matches('/');
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(20)))
        .http_status_as_error(false)
        .user_agent(CLIENT_NAME)
        .build()
        .into();
    let mut req = agent.post(&format!("{base}/mobile/crash"));
    if let Some(a) = account {
        req = req.header("Authorization", &format!("Bearer {}", a.api_key));
    }
    // Disk reads and HTTP setup may have raced a withdrawal or account switch.
    if cfg!(target_os = "ios")
        && (account.is_none() || crate::diagnostics::ios_crash_path(&default_path()).as_deref() != Some(path))
    {
        return Ok(false);
    }
    let status = req
        .send_json(serde_json::json!({ "report": report, "build": build, "os": os, "app_version": version }))
        .map_err(|e| e.to_string())?
        .status()
        .as_u16();
    if (200..300).contains(&status) || (400..500).contains(&status) && status != 429 {
        let _ = std::fs::remove_file(path);
    }
    if (200..300).contains(&status) { Ok(true) } else { Err(format!("HTTP {status}")) }
}

fn field(report: &str, prefix: &str) -> Option<String> {
    report.lines().find_map(|l| l.strip_prefix(prefix)).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_parsing() {
        let p = "<dict>\n  <key>CFBundleShortVersionString</key><string>1.0</string>\n  <key>CFBundleVersion</key><string>1793919915</string>\n</dict>";
        assert_eq!(plist_string(p, "CFBundleVersion").as_deref(), Some("1793919915"));
        assert_eq!(plist_string("<key>CFBundleVersion</key><string> </string>", "CFBundleVersion"), None);
        assert_eq!(plist_string(p, "Missing"), None);
    }

    #[test]
    fn testflight_ordinal_is_separate_from_the_symbol_lookup_key() {
        let xml = "<key>JcodeTestFlightOrdinal</key>\n<string>87</string>\n\
                   <key>CFBundleVersion</key><string>1797770610</string>";
        assert_eq!(plist_string(xml, "CFBundleVersion").as_deref(), Some("1797770610"));
        assert_eq!(parse_ordinal(&plist_string(xml, "JcodeTestFlightOrdinal").unwrap()), Some(87));
        assert_eq!(plist_string("<key>A</key><true/><key>B</key><string>20</string>", "A"), None);
        for invalid in ["", "0", "007", "+7", "1.2", "1797770610", "-1", "4\n5"] {
            assert_eq!(parse_ordinal(invalid), None);
        }
    }

    #[test]
    fn report_is_capped_and_parsable() {
        let bt = "é".repeat(MAX_REPORT_BYTES);
        let r = format_report("boom", Some("src/a.rs:1:2"), &bt, "42", "ios aarch64");
        assert!(r.len() <= MAX_REPORT_BYTES);
        assert!(r.starts_with("panic: boom\nlocation: src/a.rs:1:2\n"));
        assert_eq!(field(&r, "build: ").as_deref(), Some("42"));
        assert_eq!(field(&r, "app_version: ").as_deref(), Some(crate::APP_VERSION));
        assert_eq!(field(&r, "os: ").as_deref(), Some("ios aarch64"));
    }

    #[test]
    fn hook_writes_report_and_chains() {
        let dir = std::env::temp_dir().join(format!("jcode-crash-{}", std::process::id()));
        let path = dir.join(FILE_NAME);
        let _ = std::fs::remove_dir_all(&dir);
        install_hook(path.clone());
        let r = std::thread::spawn(|| panic!("test panic 123")).join();
        let _ = std::panic::take_hook();
        assert!(r.is_err());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("panic: test panic 123"), "{text}");
        assert!(text.contains("crash.rs"), "{text}");
        assert!(text.contains("backtrace:\n"));
        // A second panic does not overwrite the first report.
        write_report(&path, "other").unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("test panic 123"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn upload_without_file_is_noop() {
        assert_eq!(upload_pending(Path::new("/nonexistent/crash.txt"), None), Ok(false));
    }
}
