//! Owner-gated direct Cloud sessions. Discovery is read-only. Only an explicit
//! negative discovery selects a persistent VM, never a gateway failure.
use crate::cloud::{Account, CLIENT_NAME, DEFAULT_API_BASE};
use jcode_sdk::{ConnectOptions, Error, ErrorKind, JcodeClient, Result};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use ureq::http::HeaderValue;

pub mod continuity;
mod direct;
pub(crate) use direct::Lease;
#[cfg(test)]
mod tests;

const ORIGIN: &str = "https://runtime.jcode.sh";
const REQUIRED: &[&str] = &["mobile.cloud.v1", "turns.stream.v1", "turns.cancel.v1", "turn_context.v1"];
const GITHUB: &str = "sandbox.github.v1";
const HANDOFF: &str = "handoff.mobile.v1";
const CONTACT: &str = "Could not reach the Jcode serverless runtime.";
const INVALID: &str = "Unexpected Jcode serverless response.";
const LOGIN: &str = "Sync your provider logins from Jcode on your computer and reconnect.";
const SMALL: u64 = 64 * 1024;
type Response = ureq::http::Response<ureq::Body>;

// The SDK carries a fixed display message, never the gateway's error body.
pub const VIDEO_UNSUPPORTED: &str = "Cloud couldn't read this video. Try sending still frames or remove the video.";
pub const LOGIN_REFRESH_FAILED: &str =
    "Cloud couldn't refresh the selected provider login. Sign in to that provider again or choose another model.";

// Local display bridge through the pinned SDK, never an HTTP command or a worker name.
pub(crate) const SANDBOX_ACTIVE: &str = "mobile_sandbox_active";
pub(crate) const RUNTIME_DETAIL: &str = "mobile_runtime_detail";

pub fn is_execution_session(id: &str) -> bool {
    id.starts_with("session_exec-")
}

pub(crate) fn clear_device() {
    // Remove the previous release's guest SSH identity at sign-out. Direct
    // Cloud connections never create, read or authorize a device key.
    #[cfg(target_os = "ios")]
    let _ = security_framework::passwords::delete_generic_password("sh.jcode.mobile", "execution-device-v1");
}

fn agent_config() -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
    ureq::Agent::config_builder()
        .https_only(true)
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent(CLIENT_NAME)
}

fn fatal(message: &'static str) -> Error {
    Error::new(ErrorKind::StartupFailed, message)
}

fn check_cancel(cancel: &dyn Fn() -> bool) -> Result<()> {
    if cancel() {
        return Err(Error::new(ErrorKind::Cancelled, "Connection cancelled"));
    }
    Ok(())
}

fn sensitive(value: &str, prefix: &str) -> Result<HeaderValue> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(fatal(INVALID));
    }
    let mut header = HeaderValue::from_str(&format!("{prefix}{value}")).map_err(|_| fatal(INVALID))?;
    header.set_sensitive(true);
    Ok(header)
}

pub(crate) fn bearer(token: &str) -> Result<HeaderValue> {
    sensitive(token, "Bearer ")
}

// Only static messages cross into the SDK, UI, or diagnostics. Neither HTTP
// errors nor response bodies are safe to format, even for a failed exchange.
fn unreachable(_: ureq::Error) -> Error {
    Error::new(ErrorKind::ConnectFailed, CONTACT)
}

fn http_error(status: u16) -> Error {
    match status {
        401 => Error::new(ErrorKind::CloudAuth, "Sign in to Jcode again."),
        403 => Error::new(ErrorKind::CloudNotEntitled, "Cloud access is not available for this account."),
        404 => fatal("Cloud session not found."),
        409 => fatal("Cloud session changed or busy. Refresh it and try again."),
        429 | 500..=599 => Error::new(ErrorKind::ConnectFailed, CONTACT),
        _ => fatal(INVALID),
    }
}

fn read<T: DeserializeOwned>(mut response: Response, expected: u16, limit: u64) -> Result<T> {
    if response.status().as_u16() != expected {
        return Err(http_error(response.status().as_u16()));
    }
    response.body_mut().with_config().limit(limit).read_json().map_err(|_| fatal(INVALID))
}

fn production(account: &Account) -> bool {
    account.api_base.trim_end_matches('/') == DEFAULT_API_BASE
}

// A provider is a default vault slot, never an arbitrary name from a model
// string, a worker, or the list of an account's other saved logins.
#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Provider {
    Anthropic,
    Openai,
}

struct Grant {
    tenant: String,
    provider: Provider,
    header: HeaderValue,
    renew_at: Instant,
}

// Keep only runtime support, never a linked login. Renewing or switching a
// provider grant on the same connection does not change runtime capabilities.
struct TurnCapabilities {
    github: bool,
    handoff: bool,
}

struct Authorization {
    grant: Grant,
    capabilities: TurnCapabilities,
}

// Private HTTP envelope, never an SDK request. Consume both values here so
// neither the login nor the user's attachments live through a long SSE read.
fn send_linked_turn<T: Serialize>(
    post: ureq::RequestBuilder<ureq::typestate::WithBody>,
    capabilities: &str,
    github: crate::github::Login,
    request: T,
) -> std::result::Result<Response, ureq::Error> {
    #[derive(Serialize)]
    struct Envelope<'a, T> {
        github: &'a crate::github::Login,
        request: &'a T,
    }
    post.header("X-Jcode-Capabilities", format!("{capabilities},{GITHUB}"))
        .header("Cache-Control", "no-store")
        .send_json(Envelope { github: &github, request: &request })
}

/// One unattached, single-use authorization for the next new tab. Owned by
/// the login, not a process-global credential cache. No session, VM, sandbox
/// or prompt is created by preparation. Never wait for it on a cache miss.
#[derive(Clone)]
pub struct CloudPreparation {
    started: SystemTime,
    ready: Arc<Mutex<Option<(Account, Authorization)>>>,
    #[cfg(test)]
    loopback: Option<u16>,
}

impl std::fmt::Debug for CloudPreparation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CloudPreparation")
    }
}

impl CloudPreparation {
    pub fn fresh(&self) -> bool {
        // Instant can pause during phone suspension. Also reject clock rollback.
        self.started.elapsed().is_ok_and(|age| age < Duration::from_secs(90))
    }

    pub(crate) fn start(config: &crate::Config, account: &Account) -> Option<(Self, std::thread::JoinHandle<()>)> {
        if !production(account) { return None; }
        let slot = Self {
            started: SystemTime::now(),
            ready: Arc::default(),
            #[cfg(test)]
            loopback: config.gateway_loopback,
        };
        let weak = Arc::downgrade(&slot.ready);
        let account = account.clone();
        let gateway = Gateway::for_connection(config);
        let worker = std::thread::Builder::new().name("cloud-preparation".into()).spawn(move || {
            // Only a positive enrollment can initiate a background exchange.
            // Dropping the login prevents a late result from being published.
            if !matches!(gateway.enabled(&account), Ok(true)) || weak.strong_count() == 0 { return; }
            let Ok(auth) = gateway.authorized(&account, &|| weak.strong_count() == 0) else { return };
            if let Some(ready) = weak.upgrade() {
                *ready.lock().unwrap() = Some((account, auth));
            }
        }).ok()?;
        Some((slot, worker))
    }

    fn take(&self, account: &Account) -> Option<Authorization> {
        let (owner, auth) = self.ready.lock().unwrap().take()?;
        (self.fresh() && owner.api_key == account.api_key && owner.api_base == account.api_base
            && auth.grant.renew_at > Instant::now()).then_some(auth)
    }
}

pub(crate) struct Gateway {
    agent: ureq::Agent,
    prepared: Option<CloudPreparation>,
    fork_source: Option<String>,
    #[cfg(any(test, all(feature = "continuity-loopback-test", debug_assertions, target_os = "linux")))]
    loopback: Option<(u16, u16)>,
    #[cfg(test)]
    test_github: Option<Box<dyn Fn(&str) -> Option<crate::github::Login> + Send + Sync>>,
}

impl Gateway {
    pub(crate) fn for_connection(config: &crate::Config) -> Self {
        // The connection pool contains no account headers or response cache.
        // Each tab still has a distinct SDK link, grant, session and turn.
        static HTTPS: OnceLock<ureq::Agent> = OnceLock::new();
        let agent = HTTPS.get_or_init(|| agent_config().build().into()).clone();
        let gateway = Self {
            agent,
            prepared: config.prepared.clone(),
            fork_source: config.fork_from.clone(),
            #[cfg(any(test, all(feature = "continuity-loopback-test", debug_assertions, target_os = "linux")))]
            loopback: None,
            #[cfg(test)]
            test_github: None,
        };
        #[cfg(test)]
        if let Some(port) = config.gateway_loopback {
            return gateway.for_test_ports((port, port));
        }
        gateway
    }

    #[cfg(any(test, all(feature = "continuity-loopback-test", debug_assertions, target_os = "linux")))]
    fn for_test_ports(mut self, ports: (u16, u16)) -> Self {
        self.loopback = Some(ports);
        self.agent = agent_config().https_only(false).build().into();
        self
    }

    fn account_origin(&self, account: &Account) -> bool {
        #[cfg(all(feature = "continuity-loopback-test", debug_assertions, target_os = "linux"))]
        if self.loopback.is_some() && self.loopback == continuity::test_ports(account) {
            return true;
        }
        production(account)
    }

    pub(crate) fn enabled(&self, account: &Account) -> Result<bool> {
        // Never send a custom deployment's credentials to production.
        if !self.account_origin(account) {
            return Ok(false);
        }
        #[derive(Deserialize)]
        struct Availability {
            enabled: bool,
        }
        let info: Availability = crate::timing::timed("execution discovery", || {
            read(
                self.agent.get(self.api_url("/cloud/execution"))
                    .header("Authorization", bearer(&account.api_key)?)
                    .header("Cache-Control", "no-cache, no-store")
                    .call().map_err(unreachable)?,
                200,
                SMALL,
            )
        })?;
        Ok(info.enabled)
    }

    fn api_url(&self, path: &str) -> String {
        #[cfg(any(test, all(feature = "continuity-loopback-test", debug_assertions, target_os = "linux")))]
        if let Some((_, port)) = self.loopback {
            return format!("http://127.0.0.1:{port}/v1{path}");
        }
        format!("{DEFAULT_API_BASE}{path}")
    }

    fn url(&self, path: &str) -> String {
        #[cfg(any(test, all(feature = "continuity-loopback-test", debug_assertions, target_os = "linux")))]
        if let Some((port, _)) = self.loopback {
            return format!("http://127.0.0.1:{port}{path}");
        }
        format!("{ORIGIN}{path}")
    }

    fn capabilities(&self, required: &[&str], unsupported: &'static str) -> Result<TurnCapabilities> {
        #[derive(Deserialize)]
        struct Health {
            ok: bool,
            capabilities: Vec<String>,
        }
        let response = self.agent.get(self.url("/health")).header("Cache-Control", "no-cache, no-store")
            .call().map_err(unreachable)?;
        let health: Health = read(response, 200, SMALL)?;
        let has = |name: &str| health.capabilities.iter().any(|c| c == name);
        if !health.ok || !required.iter().all(|name| has(name)) {
            return Err(fatal(unsupported));
        }
        Ok(TurnCapabilities { github: has(GITHUB), handoff: has(HANDOFF) })
    }

    fn health(&self) -> Result<TurnCapabilities> {
        self.capabilities(
            REQUIRED,
            "The Jcode serverless runtime does not support direct mobile chats. No prompt was sent.",
        )
    }

    fn github_for_turn(&self, capabilities: &TurnCapabilities, account_key: &str) -> Option<crate::github::Login> {
        if !capabilities.github {
            return None;
        }
        // Never consult saved credentials for a local test runtime, including
        // the Linux continuity bridge built without cfg(test).
        #[cfg(any(test, all(feature = "continuity-loopback-test", debug_assertions, target_os = "linux")))]
        if self.loopback.is_some() {
            #[cfg(test)]
            return self.test_github.as_ref().and_then(|lookup| lookup(account_key));
            #[cfg(not(test))]
            return None;
        }
        crate::github::for_turn(account_key)
    }

    // The exchange is the only request body containing the account token.
    // Never upload provider credentials or send an account token in an SDK frame.
    fn exchange(&self, token: &str, provider: Provider, tenant: Option<&str>) -> Result<(Grant, Vec<String>)> {
        #[derive(Deserialize)]
        struct Exchange {
            tenant_id: String,
            provider: Provider,
            grant: String,
            expires_in: u64,
            imported_providers: usize,
            stored_providers: Vec<String>,
        }
        let start = Instant::now();
        let response: Exchange = read(
            self.agent
                .post(self.url("/v1/auth/exchange"))
                .header("Cache-Control", "no-store")
                .send_json(serde_json::json!({"account_token": token, "provider": provider, "credentials": {}}))
                .map_err(unreachable)?,
            200,
            SMALL,
        )?;
        if response.tenant_id.is_empty()
            || tenant.is_some_and(|t| t != response.tenant_id)
            || response.provider != provider
            || response.imported_providers != 0
            || !(300..=3600).contains(&response.expires_in)
        {
            return Err(fatal(INVALID));
        }
        let grant = Grant {
            tenant: response.tenant_id,
            provider,
            header: sensitive(&response.grant, "")?,
            renew_at: start + Duration::from_secs(response.expires_in - 180),
        };
        Ok((grant, response.stored_providers))
    }

    fn authorize(&self, token: &str, selected: Option<Provider>, tenant: Option<&str>) -> Result<Grant> {
        let provider = selected.unwrap_or(Provider::Anthropic);
        let (grant, stored) = self.exchange(token, provider, tenant)?;
        let has = |name: &str| stored.iter().any(|slot| slot == name);
        match provider {
            Provider::Anthropic if !has("anthropic") && has("openai") && selected.is_none() => {
                self.authorize(token, Some(Provider::Openai), Some(&grant.tenant))
            }
            Provider::Anthropic if !has("anthropic") => Err(fatal(LOGIN)),
            Provider::Openai if !has("openai") => Err(fatal(LOGIN)),
            _ => Ok(grant),
        }
    }

    fn authorized(&self, account: &Account, cancel: &dyn Fn() -> bool) -> Result<Authorization> {
        let capabilities = crate::timing::timed("execution health", || self.health())?;
        check_cancel(cancel)?;
        let grant = crate::timing::timed("execution grant", || self.authorize(&account.api_key, None, None))?;
        Ok(Authorization { grant, capabilities })
    }

    pub(crate) fn connect(
        mut self,
        account: &Account,
        progress: &dyn Fn(&str),
        cancel: &dyn Fn() -> bool,
    ) -> Result<(JcodeClient, Lease)> {
        if !production(account) {
            return Err(fatal("This session belongs to Jcode Cloud."));
        }
        check_cancel(cancel)?;
        progress("Connecting to serverless…");
        let prepared = self.prepared.take().and_then(|slot| {
            #[cfg(test)]
            if slot.loopback != self.loopback.map(|(port, _)| port) { return None; }
            slot.take(account)
        });
        let auth = match prepared {
            Some(auth) => auth,
            None => self.authorized(account, cancel)?,
        };
        check_cancel(cancel)?;
        let renew_at = auth.grant.renew_at;
        let transport = direct::Direct::new(self, account.api_key.as_str().into(), auth);
        let lease = transport.lease(renew_at);
        let client = JcodeClient::connect_with(
            Box::new(transport),
            ConnectOptions {
                socket_path: Some(std::path::PathBuf::new()),
                client_name: crate::cloud::sdk_client_name(),
                supports_inline_html: crate::inline_html::available(),
                ensure_runtime: false,
                ..Default::default()
            },
        )?;
        Ok((client, lease))
    }
}
