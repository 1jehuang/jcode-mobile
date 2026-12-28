//! Display receipts only. These are not credentials, model selections or
//! permission to dispatch a turn. Never price the latest token counters here:
//! they can include OAuth, cached input, or just one of many tool rounds.
use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// Cumulative API-key estimate in billionths of a US dollar, not a delta.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionApiCost {
    pub nanos: u64,
    pub partial: bool,
}

impl SessionApiCost {
    pub(crate) fn parse(value: &Value) -> Option<Self> {
        // A decimal string preserves every bit through the account relay.
        let raw = value.get("nanos")?.as_str()?;
        if raw.len() > 20 || !raw.bytes().all(|c| c.is_ascii_digit()) || (raw.len() > 1 && raw.starts_with('0')) {
            return None;
        }
        let partial = match value.get("partial") {
            None => false,
            Some(flag) => flag.as_bool()?,
        };
        Some(Self {
            nanos: raw.parse().ok()?,
            partial,
        })
    }
}

/// The serving provider can differ from the runtime (`serverless`) and the
/// served model can differ from the selection in the picker.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServingRoute {
    pub provider: Option<&'static str>,
    pub model: Option<String>,
    /// Method confirmed by a serving receipt.
    pub auth_method: Option<&'static str>,
    /// Direct Cloud selection for display before serving. Never evidence of API usage or price.
    pub selected_auth_method: Option<&'static str>,
    /// Redacted first-attempt hint, not a pin or a serving receipt.
    pub selected_account_masked_email: Option<String>,
    pub reasoning_effort: Option<String>,
    pub session_api_cost: Option<SessionApiCost>,
}

pub(crate) fn provider(name: &str) -> Option<&'static str> {
    match name {
        "anthropic" | "claude" => Some("anthropic"),
        "openai" => Some("openai"),
        "copilot" => Some("copilot"),
        "antigravity" => Some("antigravity"),
        "gemini" => Some("gemini"),
        "cursor" => Some("cursor"),
        "bedrock" => Some("bedrock"),
        "openrouter" => Some("openrouter"),
        _ => None,
    }
}

pub(crate) fn method(name: &str) -> Option<&'static str> {
    match name {
        "api_key" => Some("api_key"),
        "oauth" => Some("oauth"),
        _ => None,
    }
}

pub(crate) fn model(name: &str) -> Option<String> {
    (name.len() <= 256
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:/+".contains(&b))
        && !name.contains("//")
        && !["sk-", "sess-", "eyJ", "jck_", "ghp_", "github_pat_"]
            .iter()
            .any(|p| name.starts_with(p))
        && !matches!(name, "unknown" | "worker" | "serverless" | "default")
        && !name.rsplit_once('.').is_some_and(|(head, tail)| {
            head.contains(':') && tail.len() == 64 && tail.bytes().all(|b| b.is_ascii_hexdigit())
        }))
    .then(|| name.to_owned())
}

pub(crate) fn optional_cost<'de, D: Deserializer<'de>>(d: D) -> Result<Option<SessionApiCost>, D::Error> {
    Ok(SessionApiCost::parse(&Value::deserialize(d)?))
}

pub(crate) fn optional_provider<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Value::deserialize(d)?.as_str().and_then(provider).map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cost_is_lossless_and_bad_optional_data_does_not_discard_live_context() {
        let context = |cost| {
            serde_json::from_value::<crate::mobile_sync::LiveContext>(json!({
                "provider":"openai:private", "auth_method":"api_key", "model":"gpt-test", "session_api_cost":cost
            }))
            .unwrap()
        };
        for bad in [
            json!(1),
            json!(null),
            json!({"nanos":1}),
            json!({"nanos":"01"}),
            json!({"nanos":"+1"}),
            json!({"nanos":"1", "partial":1}),
            json!({"nanos":"18446744073709551616"}),
        ] {
            let live = context(bad);
            assert_eq!(live.model.as_deref(), Some("gpt-test"));
            assert_eq!((live.provider, live.session_api_cost), (None, None));
        }
        assert_eq!(
            context(json!({"nanos":"0"})).session_api_cost,
            Some(SessionApiCost {
                nanos: 0,
                partial: false
            })
        );
        assert_eq!(
            context(json!({"nanos":u64::MAX.to_string(), "partial":true})).session_api_cost,
            Some(SessionApiCost {
                nanos: u64::MAX,
                partial: true
            })
        );
    }
}
