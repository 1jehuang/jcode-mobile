//! The GPUI unit test links core without cfg(test). Enable only via its Linux
//! dev-dependency, only with debug assertions, and only on explicit installation.
//! No saved account, custom URL, host override, or process-wide token cache.
use super::*;
use std::env::var;

static PORTS: OnceLock<(u16, u16)> = OnceLock::new();

fn api_base(port: u16) -> String {
    format!("http://127.0.0.1:{port}/v1")
}

#[doc(hidden)]
pub fn install_test_loopback() -> Option<Account> {
    if var("JCODE_TEST_SESSION").as_deref() != Ok("1") {
        return None;
    }
    let port = |name| var(name).ok()?.parse::<u16>().ok().filter(|p| *p != 0);
    let ports = (port("JCODE_CONTINUITY_GATEWAY_PORT")?, port("JCODE_CONTINUITY_RELAY_PORT")?);
    let key = var("JCODE_CONTINUITY_TOKEN").ok()?;
    bearer(&key).ok()?;
    if *PORTS.get_or_init(|| ports) != ports {
        return None;
    }
    Some(Account { api_base: api_base(ports.1), api_key: key, email: None, given_name: None, name: None })
}

pub(in crate::execution) fn test_ports(account: &Account) -> Option<(u16, u16)> {
    let ports = *PORTS.get()?;
    (account.api_base == api_base(ports.1)
        && var("JCODE_TEST_SESSION").as_deref() == Ok("1")
        && var("JCODE_CONTINUITY_TOKEN").as_deref() == Ok(&account.api_key)
        && bearer(&account.api_key).is_ok())
    .then_some(ports)
}
