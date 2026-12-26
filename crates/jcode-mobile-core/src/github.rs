//! A verified fine-grained GitHub login for the signed-in Jcode account.
//! Only the phone's protected account record and the dedicated turn envelope
//! carry the token. In particular it is never a field on the SDK `Account`.

use crate::cloud::{Account, CLIENT_NAME, DEFAULT_API_BASE};
use serde::{Deserialize, Serialize};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

pub const CREATE_URL: &str = "https://github.com/settings/personal-access-tokens/new?name=Jcode%20Mobile&contents=write&expires_in=30";
pub const MANAGE_URL: &str = "https://github.com/settings/personal-access-tokens";

const INVALID_TOKEN: &str = "Enter a fine-grained GitHub token starting with github_pat_.";
const INVALID_USER: &str = "Could not verify your GitHub identity.";
const UNAVAILABLE: &str = "Could not reach GitHub. Try again.";
const CHANGED: &str = "Your Jcode sign-in changed. Try again.";
const STORAGE: &str = "Could not update GitHub in secure storage. Try again.";

/// Opaque outside mobile core. Deliberately neither Debug nor Deserialize:
/// callers can only obtain a login through verification.
#[derive(Clone, Serialize)]
pub struct Login {
    pub(crate) token: String,
    pub(crate) login: String,
    pub(crate) id: u64,
}

#[derive(Deserialize)]
struct Identity {
    login: String,
    id: u64,
}

fn fine_grained(token: &str) -> bool {
    token.strip_prefix("github_pat_").is_some_and(|secret| {
        (20..=244).contains(&secret.len())
            && secret
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

impl Identity {
    fn checked(self, token: String) -> Option<Login> {
        // These are the only two profile fields used for Git's noreply identity.
        // Enterprise managed users can have a shortcode suffix after an underscore.
        if !(1..=i64::MAX as u64).contains(&self.id)
            || !(1..=39).contains(&self.login.len())
            || self.login.starts_with(['-', '_'])
            || self.login.ends_with(['-', '_'])
            || !self
                .login
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return None;
        }
        Some(Login {
            token,
            login: self.login,
            id: self.id,
        })
    }
}

/// Blocking. Never include GitHub's response body, error, or request in a
/// message returned to the app. Do not follow a redirect with a credential.
pub fn verify(token: String) -> Result<Login, String> {
    verify_with(token, |request| request.call())
}

fn verification_config() -> ureq::config::Config {
    ureq::Agent::config_builder()
        .https_only(true)
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(15)))
        .user_agent(CLIENT_NAME)
        .build()
}

fn verify_with(
    token: String,
    send: impl FnOnce(
        ureq::RequestBuilder<ureq::typestate::WithoutBody>,
    ) -> Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<Login, String> {
    if !fine_grained(&token) {
        return Err(INVALID_TOKEN.into());
    }
    let auth = crate::execution::bearer(&token).map_err(|_| INVALID_TOKEN)?;
    let agent: ureq::Agent = verification_config().into();
    let mut response = send(
        agent
            .get("https://api.github.com/user")
            .header("Authorization", auth)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2026-03-10")
            .header("Cache-Control", "no-store"),
    )
    .map_err(|_| UNAVAILABLE)?;
    match response.status().as_u16() {
        200 => {}
        401 | 403 => {
            return Err("GitHub rejected this token. Check its access and expiration.".into());
        }
        429 | 500..=599 => return Err(UNAVAILABLE.into()),
        _ => return Err(INVALID_USER.into()),
    }
    let user: Identity = response
        .body_mut()
        .with_config()
        .limit(64 * 1024)
        .read_json()
        .map_err(|_| INVALID_USER)?;
    user.checked(token).ok_or_else(|| INVALID_USER.into())
}

// The gateway supplies the exact account key, not an origin. Only a signed-in
// production account may activate this slot. Don't retain another raw API key.
type Owner = [u8; 32];

fn owner(key: &str) -> Owner {
    ring::digest::digest(&ring::digest::SHA256, key.as_bytes())
        .as_ref()
        .try_into()
        .expect("SHA-256 output size")
}

/// GitHub credentials are only delivered by Jcode's production Cloud gateway.
pub fn supported(account: &Account) -> bool {
    // Only phone builds have protected storage. Desktop development and
    // synthetic tests can exercise the same API with process memory only.
    cfg!(any(
        target_os = "ios",
        target_os = "android",
        debug_assertions,
        test
    )) && account.api_base == DEFAULT_API_BASE
        && !account.api_key.is_empty()
        && account.api_key.bytes().all(|b| b.is_ascii_graphic())
}

/// One lock serializes account loads, replacement, profile saves, sign-out and
/// GitHub edits. Neither verification nor turn submission holds it over HTTP.
#[derive(Default)]
pub(crate) struct Session {
    owner: Option<Owner>,
    login: Option<Login>,
    signed_out: bool,
}

pub(crate) fn session() -> MutexGuard<'static, Session> {
    static ACTIVE: Mutex<Session> = Mutex::new(Session {
        owner: None,
        login: None,
        signed_out: false,
    });
    ACTIVE.lock().unwrap()
}

impl Session {
    pub(crate) fn clear(&mut self) {
        self.owner = None;
        self.login = None;
    }

    pub(crate) fn sign_out(&mut self) {
        self.clear();
        self.signed_out = true;
    }

    // Block even a same-process reload if the OS refused both secure deletion
    // and the persistent marker. Only a successful account save lifts this.
    #[cfg(any(target_os = "ios", target_os = "android", test))]
    pub(crate) fn begin_restore(&mut self) -> bool {
        self.clear();
        !self.signed_out
    }

    pub(crate) fn activate(&mut self, account: &Account) {
        let next = supported(account).then(|| owner(&account.api_key));
        if self.owner != next {
            self.login = None;
        }
        self.owner = next;
    }

    pub(crate) fn save_account(
        &mut self,
        account: &Account,
        save: impl FnOnce(Option<&Login>) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        if !self.owns(account) {
            // Never carry the old login over a replacement, even if saving the
            // new sign-in fails and the UI adopts it only for this launch.
            self.clear();
        }
        save(self.login.as_ref())?;
        self.signed_out = false;
        self.activate(account);
        Ok(())
    }

    fn owns(&self, account: &Account) -> bool {
        supported(account) && self.owner == Some(owner(&account.api_key))
    }

    fn login(&self, key: &str) -> Option<&Login> {
        let login = self.login.as_ref()?;
        (self.owner == Some(owner(key))).then_some(login)
    }

    fn update(
        &mut self,
        account: &Account,
        login: Option<Login>,
        persist: impl FnOnce(&Account, Option<&Login>) -> std::io::Result<()>,
    ) -> Result<(), String> {
        if !self.owns(account) {
            return Err(CHANGED.into());
        }
        persist(account, login.as_ref()).map_err(|_| STORAGE)?;
        self.login = login;
        Ok(())
    }
}

/// Only the GitHub username is suitable for display. No storage or network I/O.
pub fn connected(account: &Account) -> Option<String> {
    if !supported(account) {
        return None;
    }
    session()
        .login(&account.api_key)
        .map(|github| github.login.clone())
}

pub fn connect(account: &Account, login: Login) -> Result<(), String> {
    session().update(account, Some(login), crate::cloud::save_github)
}

pub fn disconnect(account: &Account) -> Result<(), String> {
    session().update(account, None, crate::cloud::save_github)
}

pub(crate) fn for_turn(account_key: &str) -> Option<Login> {
    session().login(account_key).cloned()
}

// This format only goes to Keychain / Keystore. Keeping the SDK fields at the
// top level lets older versions read the account. A malformed optional login
// must not invalidate sign-in, and a plaintext migration cannot supply one.
#[cfg(any(target_os = "ios", target_os = "android", test))]
pub(crate) fn protected_bytes(
    account: &Account,
    login: Option<&Login>,
) -> std::io::Result<Vec<u8>> {
    #[derive(Serialize)]
    struct Protected<'a> {
        #[serde(flatten)]
        account: &'a Account,
        #[serde(skip_serializing_if = "Option::is_none")]
        github: Option<Bound<'a>>,
    }
    #[derive(Serialize)]
    struct Bound<'a> {
        owner: Owner,
        #[serde(flatten)]
        login: &'a Login,
    }
    let github = login.filter(|_| supported(account)).map(|login| Bound {
        owner: owner(&account.api_key),
        login,
    });
    serde_json::to_vec(&Protected { account, github }).map_err(std::io::Error::other)
}

#[cfg(any(target_os = "ios", target_os = "android", test))]
pub(crate) fn update_protected(
    bytes: &[u8],
    account: &Account,
    login: Option<&Login>,
) -> std::io::Result<Vec<u8>> {
    let current: Account = serde_json::from_slice(bytes).map_err(std::io::Error::other)?;
    if account.api_key != current.api_key || account.api_base != current.api_base {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    protected_bytes(&current, login)
}

#[cfg(any(target_os = "ios", target_os = "android", test))]
impl Session {
    pub(crate) fn restore(&mut self, account: &Account, bytes: &[u8]) {
        #[derive(Deserialize)]
        struct Protected {
            github: Bound,
        }
        #[derive(Deserialize)]
        struct Bound {
            owner: Owner,
            token: String,
            #[serde(flatten)]
            identity: Identity,
        }
        self.activate(account);
        self.login = self.owner.and_then(|owner| {
            let stored = serde_json::from_slice::<Protected>(bytes).ok()?.github;
            if stored.owner != owner || !fine_grained(&stored.token) {
                return None;
            }
            stored.identity.checked(stored.token)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // All fixtures use synthetic bytes, isolated sessions and no network or disk.
    fn token() -> String {
        format!("github_pat_{}", "Example_123".repeat(3))
    }

    fn account() -> Account {
        Account {
            api_base: DEFAULT_API_BASE.into(),
            api_key: "account-fixture".into(),
            email: None,
            name: None,
            given_name: None,
        }
    }

    fn verify_response(status: u16, body: serde_json::Value) -> Result<Login, String> {
        verify_with(token(), |request| {
            assert_eq!(request.method_ref().unwrap(), "GET");
            assert_eq!(request.uri_ref().unwrap(), "https://api.github.com/user");
            let auth = &request.headers_ref().unwrap()["Authorization"];
            assert_eq!(
                request.headers_ref().unwrap()["X-GitHub-Api-Version"],
                "2026-03-10"
            );
            assert!(auth.is_sensitive());
            assert!(auth == &format!("Bearer {}", token()));
            assert!(!format!("{request:?}").contains(&token()));
            Ok(ureq::http::Response::builder()
                .status(status)
                .body(ureq::Body::builder().data(body.to_string()))
                .unwrap())
        })
    }

    fn login() -> Login {
        verify_response(
            200,
            json!({"login":"Ada-Code_org", "id":1234, "email":"ignored@example.test"}),
        )
        .unwrap()
    }

    #[test]
    fn links_and_verification_are_scoped_to_github() {
        assert_eq!(
            MANAGE_URL,
            "https://github.com/settings/personal-access-tokens"
        );
        assert_eq!(
            CREATE_URL,
            format!("{MANAGE_URL}/new?name=Jcode%20Mobile&contents=write&expires_in=30")
        );
        let config = verification_config();
        assert!(config.https_only());
        assert!(config.proxy().is_none());
        assert_eq!(config.max_redirects(), 0);
        let wire = serde_json::to_value(login()).unwrap();
        assert!(wire == json!({"token":token(), "login":"Ada-Code_org", "id":1234}));
    }

    #[test]
    fn non_fine_grained_or_malformed_tokens_never_issue_a_request() {
        for invalid in [
            String::new(),
            token().replace("github_pat_", "ghp_"),
            token().replace("github_pat_", "gho_"),
            format!("github_pat_{}", "a".repeat(19)),
            format!("github_pat_{}", "a".repeat(245)),
            format!("{}\r\nX-Injected: a", token()),
            format!("{}.", token()),
            format!("{}é", token()),
        ] {
            let result = verify_with(invalid, |_| panic!("sent invalid token"));
            assert_eq!(result.err().as_deref(), Some(INVALID_TOKEN));
        }
        for len in [20, 244] {
            assert!(fine_grained(&format!("github_pat_{}", "a".repeat(len))));
        }
    }

    #[test]
    fn unsafe_git_identities_and_untrusted_errors_are_not_displayed() {
        for name in [
            "",
            "-a",
            "a-",
            "_a",
            "a_",
            "a b",
            "a@b",
            "a/b",
            "a\nb",
            "ß",
            &"a".repeat(40),
        ] {
            assert_eq!(
                verify_response(200, json!({"login":name,"id":1}))
                    .err()
                    .as_deref(),
                Some(INVALID_USER)
            );
        }
        for id in [
            json!(0),
            json!(-1),
            json!(u64::MAX),
            json!(1.5),
            json!("42"),
            json!(null),
        ] {
            assert_eq!(
                verify_response(200, json!({"login":"a","id":id}))
                    .err()
                    .as_deref(),
                Some(INVALID_USER)
            );
        }
        assert!(verify_response(200, json!({"login":"a","id":1})).is_ok());
        assert!(verify_response(200, json!({"login":"a".repeat(39),"id":i64::MAX})).is_ok());
        assert!(
            verify_response(200, json!({"login":"a","id":1,"ignored":"a".repeat(65536)})).is_err()
        );
        for status in [201, 301, 307, 401, 403, 429, 500] {
            let error = verify_response(status, json!({"login":"a","id":42,"message":token()}))
                .err()
                .unwrap();
            assert!(!error.contains(&token()));
        }
        let result = verify_with(token(), |_| {
            Err(ureq::Error::Io(std::io::Error::other(token())))
        });
        assert_eq!(result.err().as_deref(), Some(UNAVAILABLE));
    }

    #[test]
    fn protected_restart_profile_refresh_and_disconnect_never_extend_account_serde() {
        let original = account();
        let mut profile = original.clone();
        profile.name = Some("Current profile".into());
        let mut session = Session::default();
        // Legacy sign-in lacks the optional credential.
        let mut record = serde_json::to_vec(&profile).unwrap();
        session.restore(&profile, &record);
        assert!(session.login(&profile.api_key).is_none());
        session
            .update(&original, Some(login()), |account, github| {
                record = update_protected(&record, account, github)?;
                Ok(())
            })
            .unwrap();
        let current: Account = serde_json::from_slice(&record).unwrap();
        assert_eq!(current, profile);
        assert!(!serde_json::to_string(&current).unwrap().contains("github"));
        profile.given_name = Some("Ada".into());
        session
            .save_account(&profile, |github| {
                record = protected_bytes(&profile, github)?;
                Ok(())
            })
            .unwrap();
        let mut restarted = Session::default();
        restarted.restore(&profile, &record);
        assert_eq!(
            restarted.login(&profile.api_key).unwrap().login,
            "Ada-Code_org"
        );
        assert!(restarted.login("other").is_none());
        restarted
            .update(&profile, None, |account, github| {
                record = update_protected(&record, account, github)?;
                Ok(())
            })
            .unwrap();
        assert!(restarted.login(&profile.api_key).is_none());
        assert_eq!(record, serde_json::to_vec(&profile).unwrap());
    }

    #[test]
    fn replacement_sign_out_and_stale_edits_fail_closed() {
        let a = account();
        let record = protected_bytes(&a, Some(&login())).unwrap();
        for other in [
            Account {
                api_key: "other".into(),
                ..a.clone()
            },
            Account {
                api_base: format!("{DEFAULT_API_BASE}/"),
                ..a.clone()
            },
            Account {
                api_base: "https://other.invalid/v1".into(),
                ..a.clone()
            },
            Account {
                api_key: String::new(),
                ..a.clone()
            },
        ] {
            let mut session = Session::default();
            session.restore(&a, &record);
            assert!(session.login(&a.api_key).is_some());
            assert!(update_protected(&record, &other, None).is_err());
            session
                .save_account(&other, |github| {
                    assert!(github.is_none());
                    Ok(())
                })
                .unwrap();
            assert!(session.login(&a.api_key).is_none());
            assert_eq!(
                session
                    .update(&a, Some(login()), |_, _| panic!("stale write"))
                    .unwrap_err(),
                CHANGED
            );
            session.restore(&other, &record);
            assert!(session.login(&other.api_key).is_none());
        }
        let mut session = Session::default();
        session.restore(&a, &record);
        session.sign_out();
        assert!(session.login(&a.api_key).is_none());
        assert!(
            session
                .update(&a, Some(login()), |_, _| panic!("signed-out write"))
                .is_err()
        );
    }

    #[test]
    fn failed_clear_and_failed_sign_in_cannot_reload_a_stale_credential() {
        let a = account();
        let mut session = Session::default();
        let mut stale = protected_bytes(&a, Some(&login())).unwrap();
        assert!(session.begin_restore());
        session.restore(&a, &stale);
        session.sign_out();
        assert!(!session.begin_restore());
        assert!(
            session
                .save_account(&a, |_| Err(std::io::ErrorKind::PermissionDenied.into()))
                .is_err()
        );
        assert!(!session.begin_restore());
        session
            .save_account(&a, |login| {
                assert!(login.is_none());
                stale = protected_bytes(&a, login)?;
                Ok(())
            })
            .unwrap();
        assert!(session.begin_restore());
        session.restore(&a, &stale);
        assert!(session.login(&a.api_key).is_none());
    }

    #[test]
    fn bad_optional_data_or_write_failure_never_publishes_a_credential() {
        let a = account();
        let mut session = Session::default();
        let record = protected_bytes(&a, Some(&login())).unwrap();
        for (field, value) in [
            ("token", json!("ghp_classic")),
            ("login", json!("a\nb")),
            ("id", json!(0)),
            ("owner", json!(null)),
        ] {
            let mut data: serde_json::Value = serde_json::from_slice(&record).unwrap();
            data["github"][field] = value;
            let bytes = serde_json::to_vec(&data).unwrap();
            assert_eq!(serde_json::from_slice::<Account>(&bytes).unwrap(), a);
            session.restore(&a, &bytes);
            assert!(session.login(&a.api_key).is_none());
        }
        let failed = session.update(&a, Some(login()), |_, _| {
            Err(std::io::Error::other(token()))
        });
        assert_eq!(failed.unwrap_err(), STORAGE);
        assert!(session.login(&a.api_key).is_none());
    }
}
