//! Owner-gated on-demand workspaces. No VM cache, account key, or provider
//! credentials on the guest. Only an explicit negative discovery selects a VM.
use crate::cloud::{Account, CLIENT_NAME, DEFAULT_API_BASE};
use crate::cloud_ssh::{CloudSsh, CloudSshKey};
use base64::{Engine, engine::general_purpose::STANDARD};
use jcode_sdk::{Error, ErrorKind, JcodeClient, Result, cloud::CloudTarget};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use std::net::Ipv4Addr;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const ADMISSION: &str = "https://api.jcode.sh/v1/cloud/execution";
const EXCHANGE: &str = "https://runtime.jcode.sh/v1/auth/exchange";
const START_LIMIT: Duration = Duration::from_secs(240);
const CONTACT: &str = "Could not reach the on-demand workspace service.";
const INVALID: &str = "Unexpected on-demand workspace response.";

pub fn is_execution_session(id: &str) -> bool {
    id.starts_with("session_exec-")
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .max_redirects(0)
            .http_status_as_error(false)
            .user_agent(CLIENT_NAME)
            .build()
            .into()
    })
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

// Never map HTTP bodies, headers or transport errors to UI text or diagnostics.
fn read<T: DeserializeOwned>(
    response: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<(u16, T)> {
    let mut response = response.map_err(|_| Error::new(ErrorKind::ConnectFailed, CONTACT))?;
    let status = response.status().as_u16();
    match status {
        200 | 202 => {}
        401 => return Err(Error::new(ErrorKind::CloudAuth, "Sign in to Jcode again.")),
        403 => {
            return Err(Error::new(
                ErrorKind::CloudNotEntitled,
                "On-demand access is not available for this account.",
            ));
        }
        409 => {
            return Err(fatal(
                "Another device is using this workspace. Close it there and try again in a few minutes.",
            ));
        }
        429 | 500..=599 => return Err(Error::new(ErrorKind::ConnectFailed, CONTACT)),
        _ => return Err(fatal(INVALID)),
    }
    let value = response
        .body_mut()
        .with_config()
        .limit(64 * 1024)
        .read_json()
        .map_err(|_| fatal(INVALID))?;
    Ok((status, value))
}

fn production(account: &Account) -> bool {
    account.api_base.trim_end_matches('/') == DEFAULT_API_BASE
}

pub(crate) fn enabled(account: &Account) -> Result<bool> {
    #[derive(Deserialize)]
    struct Availability {
        enabled: bool,
    }
    // Never send a custom deployment's credentials to production.
    if !production(account) {
        return Ok(false);
    }
    let (200, info) = crate::timing::timed("execution discovery", || {
        read::<Availability>(
            agent()
                .get(ADMISSION)
                .header("Authorization", format!("Bearer {}", account.api_key))
                .call(),
        )
    })?
    else {
        return Err(fatal(INVALID));
    };
    Ok(info.enabled)
}

// The device identity must remain stable across tabs and retries. Do not reuse
// a key authorized on a persistent machine. Keep the iOS key across app kills
// so the phone can reclaim its own lease during the guest's grace period.
static DEVICE: Mutex<Option<(u64, CloudSshKey)>> = Mutex::new(None);
#[cfg(target_os = "ios")]
const KEY_ITEM: (&str, &str) = ("sh.jcode.mobile", "execution-device-v1");

pub(crate) fn clear_device() {
    let mut device = DEVICE.lock().unwrap();
    *device = None;
    #[cfg(target_os = "ios")]
    let _ = security_framework::passwords::delete_generic_password(KEY_ITEM.0, KEY_ITEM.1);
}

fn device_key(account: &Account) -> Result<CloudSshKey> {
    let id = crate::cloud_direct::account_id(account);
    let mut device = DEVICE.lock().unwrap();
    if let Some((owner, key)) = device.as_ref()
        && *owner == id
    {
        return Ok(key.clone());
    }
    #[cfg(target_os = "ios")]
    if let Ok(saved) = security_framework::passwords::get_generic_password(KEY_ITEM.0, KEY_ITEM.1)
        && let Ok((owner, pem)) = serde_json::from_slice::<(u64, String)>(&saved)
        && owner == id
        && let Some(key) = CloudSshKey::from_private_openssh(&pem, "")
    {
        *device = Some((id, key.clone()));
        return Ok(key);
    }
    let key = CloudSshKey::generate("")?;
    #[cfg(target_os = "ios")]
    if let Some(pem) = key.private_openssh()
        && let Ok(bytes) = serde_json::to_vec(&(id, pem))
    {
        let _ = security_framework::passwords::set_generic_password(KEY_ITEM.0, KEY_ITEM.1, &bytes);
    }
    *device = Some((id, key.clone()));
    Ok(key)
}

#[derive(Deserialize)]
#[serde(tag = "state", rename_all = "lowercase")]
enum Admission {
    Starting,
    Ready {
        address: Ipv4Addr,
        port: u16,
        user: String,
        host_keys: Vec<String>,
    },
}

fn target(status: u16, reply: Admission) -> Result<Option<CloudTarget>> {
    match (status, reply) {
        (202, Admission::Starting) => Ok(None),
        (
            200,
            Admission::Ready {
                address,
                port: 22,
                user,
                host_keys,
            },
        ) => {
            let [a, b, c, _] = address.octets();
            if a == 0
                || a >= 224
                || address.is_private()
                || address.is_loopback()
                || address.is_link_local()
                || address.is_documentation()
                || matches!(
                    (a, b, c),
                    (100, 64..=127, _) | (192, 0, 0) | (192, 88, 99) | (198, 18..=19, _)
                )
                || user != "jcode"
                || host_keys.len() != 1
                || host_keys[0].len() != 80
                || !host_keys[0].starts_with("ssh-ed25519 ")
                || russh::keys::PublicKey::from_openssh(&host_keys[0]).is_err()
            {
                return Err(fatal(INVALID));
            }
            Ok(Some(CloudTarget {
                address: address.into(),
                port: 22,
                user,
                host_keys,
            }))
        }
        _ => Err(fatal(INVALID)),
    }
}

// Deserialize a strict projection: an added field in a future exchange reply
// must never be forwarded to the guest. In particular, omit all named slots.
#[derive(Serialize, Deserialize)]
struct Grant {
    tenant_id: String,
    provider: String,
    grant: String,
    expires_in: u64,
    imported_providers: usize,
    stored_providers: Vec<String>,
}

impl Grant {
    fn has(&self, provider: &str) -> bool {
        self.stored_providers.iter().any(|slot| slot == provider)
    }

    fn preface(mut self) -> Result<Vec<u8>> {
        self.stored_providers
            .retain(|slot| matches!(slot.as_str(), "anthropic" | "openai"));
        if self.tenant_id.is_empty()
            || self.grant.is_empty()
            || self.imported_providers != 0
            || !(300..=3600).contains(&self.expires_in)
            || !self.has(&self.provider)
        {
            return Err(fatal(
                "Sync your provider logins from Jcode on your computer and reconnect.",
            ));
        }
        let encoded = STANDARD.encode(serde_json::to_vec(&self).map_err(|_| fatal(INVALID))?);
        let line = format!("JCODE_GRANT_V1 {encoded}\n");
        if line.len() > 65536 {
            return Err(fatal(INVALID));
        }
        Ok(line.into_bytes())
    }
}

fn authorize(account: &Account) -> Result<(Vec<u8>, Instant)> {
    let exchange = |provider: &str| -> Result<Grant> {
        let (200, grant) = read::<Grant>(agent().post(EXCHANGE).send_json(json!({
            "account_token": account.api_key, "provider": provider, "credentials": {}
        })))?
        else {
            return Err(fatal(INVALID));
        };
        if grant.provider != provider || grant.imported_providers != 0 {
            return Err(fatal(INVALID));
        }
        Ok(grant)
    };
    let now = Instant::now();
    let mut grant = exchange("anthropic")?;
    if !grant.has("anthropic") && grant.has("openai") {
        let other = exchange("openai")?;
        if grant.tenant_id != other.tenant_id {
            return Err(fatal(INVALID));
        }
        grant = other;
    }
    let renew = now + Duration::from_secs(grant.expires_in.clamp(300, 3600) - 180);
    Ok((grant.preface()?, renew))
}

fn admit(
    account: &Account,
    key: &CloudSshKey,
    cancel: &dyn Fn() -> bool,
) -> Result<CloudTarget> {
    let deadline = Instant::now() + START_LIMIT;
    loop {
        check_cancel(cancel)?;
        if Instant::now() >= deadline {
            return Err(fatal("Workspace startup timed out. Try reconnecting."));
        }
        let (status, reply) = read(
            agent()
                .post(format!("{ADMISSION}/connect"))
                .header("Authorization", format!("Bearer {}", account.api_key))
                .send_json(json!({ "public_key": key.public_openssh() })),
        )?;
        if let Some(ready) = target(status, reply)? {
            return Ok(ready);
        }
        for _ in 0..20 {
            check_cancel(cancel)?;
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

pub(crate) fn connect(
    account: &Account,
    progress: &dyn Fn(&str),
    cancel: &dyn Fn() -> bool,
) -> Result<(JcodeClient, Instant)> {
    if !production(account) {
        return Err(fatal("This session belongs to Jcode Cloud."));
    }
    check_cancel(cancel)?;
    let key = device_key(account)?;
    progress("Starting your on-demand workspace…");
    let target = crate::timing::timed("execution admission", || admit(account, &key, cancel))?;
    check_cancel(cancel)?;
    progress("Authorizing your on-demand workspace…");
    CloudSsh::connect_execution(
        target,
        key,
        || crate::timing::timed("execution grant", || authorize(account)),
        || check_cancel(cancel),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn execution_admission_requires_one_public_endpoint_and_one_pin() {
        let key = CloudSshKey::generate("").unwrap();
        let pin = key.public_openssh();
        let ready = |ip: &str, pins: Vec<&str>| Admission::Ready {
            address: ip.parse().unwrap(),
            port: 22,
            user: "jcode".into(),
            host_keys: pins.into_iter().map(String::from).collect(),
        };
        assert!(target(202, Admission::Starting).unwrap().is_none());
        assert!(target(200, Admission::Starting).is_err());
        assert!(target(202, ready("1.2.3.4", vec![pin])).is_err());
        for ip in [
            "0.0.0.0",
            "127.0.0.1",
            "10.0.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "192.168.1.1",
            "224.0.0.1",
        ] {
            assert!(target(200, ready(ip, vec![pin])).is_err());
        }
        for pins in [vec![], vec!["bad"], vec![pin, pin]] {
            assert!(target(200, ready("1.2.3.4", pins)).is_err());
        }
        assert!(target(200, ready("1.2.3.4", vec![pin])).unwrap().is_some());
    }

    #[test]
    fn execution_grant_projection_never_forwards_named_credentials() {
        let mut response = json!({"tenant_id":"owner", "provider":"openai", "grant":"signed", "expires_in":3600,
            "imported_providers":0, "stored_providers":["openai", "openai:secret"], "account_token":"secret"});
        let line = String::from_utf8(
            serde_json::from_value::<Grant>(response.clone())
                .unwrap()
                .preface()
                .unwrap(),
        )
        .unwrap();
        let bytes = STANDARD
            .decode(
                line.strip_prefix("JCODE_GRANT_V1 ")
                    .unwrap()
                    .strip_suffix('\n')
                    .unwrap(),
            )
            .unwrap();
        assert!(!String::from_utf8(bytes).unwrap().contains("secret"));
        for (key, bad) in [
            ("expires_in", json!(30)),
            ("provider", json!("other")),
            ("imported_providers", json!(1)),
        ] {
            let prev = std::mem::replace(&mut response[key], bad);
            assert!(
                serde_json::from_value::<Grant>(response.clone())
                    .unwrap()
                    .preface()
                    .is_err()
            );
            response[key] = prev;
        }
    }
}
