//! User preferences that outlive a session. Kept separate from the account
//! (which lives in the Keychain on iOS) because none of it is secret.

use crate::{Account, cloud_direct::account_id, startup_sessions::TabHistory};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Cloud directory new sessions start in when none is chosen explicitly.
    /// `None` keeps the server default (the cloud machine's home).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_dir: Option<String>,
    /// Existing choices predate on-demand execution and point to the VM.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default_dir_execution: bool,
    /// Off by default: a newer laptop focus can hand off to this phone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mobile_tab_only: bool,
    /// Off by default: ring swipes at the computer also move between chats here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follow_ring: bool,
    /// Off by default: connect a ring and glasses to this phone over Bluetooth.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wearables: bool,
    /// Avoid negotiating a hands-free route on every recording unless requested.
    /// Older builds wrote true for Off, but omitted the key entirely for Auto.
    #[serde(skip_serializing_if = "is_true")]
    pub disable_bluetooth_mic: bool,
}

fn is_true(value: &bool) -> bool {
    *value
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            default_dir: None,
            default_dir_execution: false,
            mobile_tab_only: false,
            follow_ring: false,
            wearables: false,
            disable_bluetooth_mic: true,
        }
    }
}

impl Prefs {
    /// Normalized setter: trims, drops a trailing slash (but keeps `/`), and
    /// treats an empty value as "no default".
    pub fn set_default_dir(&mut self, dir: Option<&str>) {
        self.default_dir = dir.and_then(normalize_dir);
        self.default_dir_execution = false;
    }
}

/// Trim and drop a trailing slash. Only absolute paths are accepted: the
/// server uses the path literally, so `~` and relative paths would not resolve.
pub fn normalize_dir(dir: &str) -> Option<String> {
    let dir = dir.trim();
    if !dir.starts_with('/') || dir.contains('\0') {
        return None;
    }
    let trimmed = dir.trim_end_matches('/');
    Some(if trimmed.is_empty() { "/".into() } else { trimmed.into() })
}

pub struct PrefsStore {
    path: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Sharing {
    login: u64,
    // A local queue key, not a device identifier. Every opt-in starts fresh.
    reports: Option<u64>,
}

impl PrefsStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// `<data dir>/jcode-mobile/prefs.json`, beside `account.json`.
    pub fn default_location() -> Self {
        let base = dirs::data_dir().unwrap_or_else(std::env::temp_dir);
        Self::new(base.join("jcode-mobile").join("prefs.json"))
    }

    /// Missing or unreadable prefs fall back to defaults, never an error.
    pub fn load(&self) -> Prefs {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|text| serde_json::from_str::<Prefs>(&text).ok())
            .map(|mut p| {
                p.default_dir = p.default_dir.as_deref().and_then(normalize_dir);
                p
            })
            .unwrap_or_default()
    }

    pub fn save(&self, prefs: &Prefs) -> std::io::Result<()> {
        self.save_json(prefs)
    }

    // Keep the account-scoped file separate from device-wide settings. A
    // stale record must not restore a different login's IDs or dismissals.
    fn tabs(&self) -> Self {
        Self::new(self.path.with_file_name("tabs.json"))
    }

    pub fn load_tabs(&self, account: &Account) -> TabHistory {
        std::fs::read(self.tabs().path).ok()
            .and_then(|bytes| serde_json::from_slice::<(u64, TabHistory)>(&bytes).ok())
            .filter(|(owner, _)| *owner == account_id(account))
            .map(|(_, tabs)| tabs)
            .unwrap_or_default()
    }

    pub fn save_tabs(&self, account: &Account, tabs: &TabHistory) -> std::io::Result<()> {
        self.tabs().save_json(&(account_id(account), tabs))
    }

    pub fn clear_tabs(&self) {
        self.tabs().clear();
    }

    // Keep the disclosure version and login separate from device-wide preferences.
    fn ai_sharing(&self) -> Self {
        Self::new(self.path.with_file_name("ai-sharing-v1.json"))
    }

    fn sharing(&self, account: &Account) -> Option<Sharing> {
        std::fs::read(self.ai_sharing().path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Sharing>(&bytes).ok())
            .filter(|settings| settings.login == account_id(account))
    }

    pub fn allows_ai_sharing(&self, account: &Account) -> bool {
        self.sharing(account).is_some()
    }

    pub fn allow_ai_sharing(&self, account: &Account) -> std::io::Result<()> {
        self.ai_sharing().save_json(&Sharing {
            login: account_id(account),
            reports: None,
        })
    }

    pub fn report_scope(&self, account: &Account) -> Option<u64> {
        self.sharing(account)?.reports.filter(|id| *id != 0)
    }

    pub fn set_reports(&self, account: &Account, enabled: bool) -> std::io::Result<Option<u64>> {
        let mut sharing = self.sharing(account).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, "Sign in again")
        })?;
        sharing.reports = enabled.then(|| uuid::Uuid::new_v4().as_u64_pair().0);
        if let Err(error) = self.ai_sharing().save_json(&sharing) {
            if !enabled {
                // Revocation must also work when there is no space for a new
                // settings file. A missing receipt prompts again after restart.
                self.clear_ai_sharing();
            }
            return Err(error);
        }
        Ok(sharing.reports)
    }

    pub fn clear_ai_sharing(&self) {
        self.ai_sharing().clear();
    }

    fn save_json(&self, prefs: &impl Serialize) -> std::io::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(prefs).map_err(std::io::Error::other)?)?;
        std::fs::rename(tmp, &self.path)
    }

    pub fn clear(&self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (PrefsStore, PathBuf) {
        let dir = std::env::temp_dir().join(format!("jm-prefs-{}", uuid::Uuid::new_v4()));
        (PrefsStore::new(dir.join("prefs.json")), dir)
    }

    #[test]
    fn missing_file_is_default() {
        let (s, dir) = store();
        assert_eq!(s.load(), Prefs::default());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dictation_skips_headset_setup_unless_auto_is_saved() {
        let (store, dir) = store();
        assert!(store.load().disable_bluetooth_mic);
        std::fs::create_dir_all(&dir).unwrap();
        for old in [
            r#"{"mobile_tab_only":true}"#,
            r#"{"mobile_tab_only":true,"disable_bluetooth_mic":true}"#,
        ] {
            std::fs::write(&store.path, old).unwrap();
            let mut prefs = store.load();
            assert!(prefs.disable_bluetooth_mic && prefs.mobile_tab_only);
            prefs.disable_bluetooth_mic = false;
            store.save(&prefs).unwrap();
            assert_eq!(store.load(), prefs, "Auto must survive relaunch");
            prefs.disable_bluetooth_mic = true;
            store.save(&prefs).unwrap();
            assert_eq!(store.load(), prefs);
        }
        assert!(!std::fs::read_to_string(&store.path).unwrap().contains("bluetooth"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ai_sharing_requires_the_same_login_and_an_intact_choice() {
        let (s, dir) = store();
        let account = Account {
            api_key: "synthetic-login-key".into(),
            api_base: "https://one.invalid".into(),
            email: Some("demo@example.invalid".into()),
            given_name: None,
            name: None,
        };
        assert!(!s.allows_ai_sharing(&account));
        assert!(s.set_reports(&account, true).is_err());
        s.allow_ai_sharing(&account).unwrap();
        let reopened = PrefsStore::new(s.path.clone());
        assert!(reopened.allows_ai_sharing(&account));
        assert_eq!(reopened.report_scope(&account), None);
        let saved = std::fs::read_to_string(s.ai_sharing().path).unwrap();
        assert!(!saved.contains(&account.api_key));
        assert!(!saved.contains(account.email.as_deref().unwrap()));
        let first = s.set_reports(&account, true).unwrap().unwrap();
        assert_eq!(reopened.report_scope(&account), Some(first));
        assert!(s.set_reports(&account, false).unwrap().is_none());
        assert!(reopened.allows_ai_sharing(&account));
        assert!(reopened.report_scope(&account).is_none());
        assert_ne!(s.set_reports(&account, true).unwrap().unwrap(), first);
        let mut other = account.clone();
        other.api_key = "new-login".into();
        assert!(!s.allows_ai_sharing(&other));
        assert_eq!(s.report_scope(&other), None);
        other = account.clone();
        other.api_base = "https://two.invalid".into();
        assert!(!s.allows_ai_sharing(&other));
        s.clear_ai_sharing();
        assert!(!reopened.allows_ai_sharing(&account));
        assert_eq!(reopened.report_scope(&account), None);
        std::fs::write(s.ai_sharing().path, account_id(&account).to_string()).unwrap();
        assert!(!s.allows_ai_sharing(&account));
        assert!(s.report_scope(&account).is_none());
        s.allow_ai_sharing(&account).unwrap();
        assert!(s.report_scope(&account).is_none());
        s.set_reports(&account, true).unwrap();
        std::fs::create_dir(s.ai_sharing().path.with_extension("tmp")).unwrap();
        assert!(s.set_reports(&account, false).is_err());
        assert!(reopened.report_scope(&account).is_none());
        std::fs::write(s.ai_sharing().path, "true").unwrap();
        assert!(!s.allows_ai_sharing(&account));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tab_history_survives_restart_but_not_account_changes_or_logout() {
        use crate::startup_sessions::{ReviewSession, Tab};
        let (s, dir) = store();
        let account = Account { given_name: None, name: None, api_key: "test-private-key".into(), email: None, api_base: "https://a".into() };
        let mut tabs = s.load_tabs(&account);
        tabs.set_backlog(ReviewSession::Cloud("later".into()), true);
        tabs.record_mobile_prompt(ReviewSession::Cloud("sent".into()), 122);
        tabs.select(Tab::Computer("chosen".into()), 123);
        tabs.last_laptop = Some("desktop".into());
        tabs.dismiss("dismissed".into(), 120);
        s.save_tabs(&account, &tabs).unwrap();
        let reopened = PrefsStore::new(s.path.clone());
        assert_eq!(reopened.load_tabs(&account), tabs);
        assert!(!std::fs::read_to_string(s.tabs().path).unwrap().contains(&account.api_key));
        for other in [Account { api_key: "other".into(), ..account.clone() },
                      Account { api_base: "https://b".into(), ..account.clone() }] {
            assert_eq!(reopened.load_tabs(&other), TabHistory::default());
        }
        s.clear_tabs();
        assert_eq!(reopened.load_tabs(&account), TabHistory::default());
        std::fs::write(s.tabs().path, "broken").unwrap();
        assert_eq!(reopened.load_tabs(&account), TabHistory::default());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn round_trips_default_dir() {
        let (s, dir) = store();
        let mut p = Prefs::default();
        p.set_default_dir(Some("  /home/jeremy/jcode-mobile/  "));
        assert_eq!(p.default_dir.as_deref(), Some("/home/jeremy/jcode-mobile"));
        s.save(&p).unwrap();
        assert_eq!(s.load(), p);
        p.set_default_dir(Some(""));
        s.save(&p).unwrap();
        assert_eq!(s.load().default_dir, None);
        assert_eq!(std::fs::read_to_string(dir.join("prefs.json")).unwrap().trim(), "{}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn normalization_rejects_relative_and_empty() {
        assert_eq!(normalize_dir("/"), Some("/".into()));
        assert_eq!(normalize_dir("///"), Some("/".into()));
        assert_eq!(normalize_dir("~/src/app/"), None, "server does not expand ~");
        assert_eq!(normalize_dir("src/app"), None);
        assert_eq!(normalize_dir("   "), None);
        assert_eq!(normalize_dir("/a\0b"), None);
    }

    #[test]
    fn corrupt_or_invalid_file_falls_back() {
        let (s, dir) = store();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("prefs.json"), "not json").unwrap();
        assert_eq!(s.load(), Prefs::default());
        std::fs::write(dir.join("prefs.json"), r#"{"default_dir":"relative/path","future_field":1}"#).unwrap();
        assert_eq!(s.load(), Prefs::default());
        let _ = std::fs::remove_dir_all(dir);
    }
}
