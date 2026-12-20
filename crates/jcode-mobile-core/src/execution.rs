//! Owner-gated direct Cloud sessions. Discovery is read-only. Only an explicit
//! negative discovery selects a persistent VM, never a gateway failure.
use crate::cloud::{Account, CLIENT_NAME, DEFAULT_API_BASE};
use jcode_sdk::{ConnectOptions, Error, ErrorKind, JcodeClient, Result};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::time::{Duration, Instant};
use ureq::http::HeaderValue;

mod direct;
#[cfg(test)]
mod tests;

const DISCOVERY: &str = "https://api.jcode.sh/v1/cloud/execution";
const ORIGIN: &str = "https://runtime.jcode.sh";
const REQUIRED: &[&str] = &["mobile.cloud.v1", "turns.stream.v1", "turns.cancel.v1", "turn_context.v1"];
const CONTACT: &str = "Could not reach the Jcode serverless runtime.";
const INVALID: &str = "Unexpected Jcode serverless response.";
const LOGIN: &str = "Sync your provider logins from Jcode on your computer and reconnect.";
const SMALL: u64 = 64 * 1024;
type Response = ureq::http::Response<ureq::Body>;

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

fn bearer(token: &str) -> Result<HeaderValue> {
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

pub(crate) struct Gateway {
    agent: ureq::Agent,
    #[cfg(test)]
    loopback: Option<u16>,
}

impl Gateway {
    pub(crate) fn for_connection(_config: &crate::Config) -> Self {
        let config = agent_config();
        #[cfg(test)]
        let config = config.https_only(_config.gateway_loopback.is_none());
        Self {
            agent: config.build().into(),
            #[cfg(test)]
            loopback: _config.gateway_loopback,
        }
    }

    pub(crate) fn enabled(&self, account: &Account) -> Result<bool> {
        // Never send a custom deployment's credentials to production.
        if !production(account) {
            return Ok(false);
        }
        #[derive(Deserialize)]
        struct Availability {
            enabled: bool,
        }
        let url = DISCOVERY.to_owned();
        #[cfg(test)]
        let url = if self.loopback.is_some() { self.url("/v1/cloud/execution") } else { url };
        let info: Availability = crate::timing::timed("execution discovery", || {
            read(
                self.agent.get(url).header("Authorization", bearer(&account.api_key)?).call().map_err(unreachable)?,
                200,
                SMALL,
            )
        })?;
        Ok(info.enabled)
    }

    fn url(&self, path: &str) -> String {
        #[cfg(test)]
        if let Some(port) = self.loopback {
            return format!("http://127.0.0.1:{port}{path}");
        }
        format!("{ORIGIN}{path}")
    }

    fn health(&self) -> Result<()> {
        #[derive(Deserialize)]
        struct Health {
            ok: bool,
            capabilities: Vec<String>,
        }
        let health: Health = read(self.agent.get(self.url("/health")).call().map_err(unreachable)?, 200, SMALL)?;
        if !health.ok || !REQUIRED.iter().all(|name| health.capabilities.iter().any(|c| c == name)) {
            return Err(fatal(
                "The Jcode serverless runtime does not support direct mobile chats. No prompt was sent.",
            ));
        }
        Ok(())
    }

    // The exchange is the only request body containing the account token.
    // Never upload provider credentials or send an account token in an SDK frame.
    fn authorize(&self, token: &str, selected: Option<Provider>, tenant: Option<&str>) -> Result<Grant> {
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
        let provider = selected.unwrap_or(Provider::Anthropic);
        let response: Exchange = read(
            self.agent
                .post(self.url("/v1/auth/exchange"))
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
        let header = sensitive(&response.grant, "")?;
        let has = |name: &str| response.stored_providers.iter().any(|slot| slot == name);
        match provider {
            Provider::Anthropic if !has("anthropic") && has("openai") && selected.is_none() => {
                return self.authorize(token, Some(Provider::Openai), Some(&response.tenant_id));
            }
            Provider::Anthropic if !has("anthropic") => return Err(fatal(LOGIN)),
            Provider::Openai if !has("openai") => return Err(fatal(LOGIN)),
            _ => {}
        }
        Ok(Grant {
            tenant: response.tenant_id,
            provider,
            header,
            renew_at: start + Duration::from_secs(response.expires_in - 180),
        })
    }

    pub(crate) fn connect(
        self,
        account: &Account,
        progress: &dyn Fn(&str),
        cancel: &dyn Fn() -> bool,
    ) -> Result<(JcodeClient, Instant)> {
        if !production(account) {
            return Err(fatal("This session belongs to Jcode Cloud."));
        }
        check_cancel(cancel)?;
        progress("Connecting to serverless…");
        self.health()?;
        check_cancel(cancel)?;
        let grant = crate::timing::timed("execution grant", || self.authorize(&account.api_key, None, None))?;
        check_cancel(cancel)?;
        let renew_at = grant.renew_at;
        let transport = direct::Direct::new(self, account.api_key.clone(), grant);
        let client = JcodeClient::connect_with(
            Box::new(transport),
            ConnectOptions {
                socket_path: Some(std::path::PathBuf::new()),
                client_name: format!("{CLIENT_NAME}/{}", env!("CARGO_PKG_VERSION")),
                supports_inline_html: crate::inline_html::available(),
                ensure_runtime: false,
                ..Default::default()
            },
        )?;
        Ok((client, renew_at))
    }
}
