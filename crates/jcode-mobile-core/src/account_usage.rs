//! Read-only provider limits from the attached runtime or a live computer.
//! Keep the sources separate: the phone's Cloud login is not a provider identity.
use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageWindow {
    pub label: String,
    /// Remaining quota, 0..=100.
    pub left_pct: u8,
    pub resets_at_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountUsageRow {
    pub provider: &'static str,
    /// Internal routing identity, never a display string.
    pub label: String,
    /// Masked email or method only. Never a route, nickname or raw address.
    pub name: String,
    pub windows: Vec<UsageWindow>,
    pub exhausted: bool,
    pub error: Option<String>,
    /// Claimable banked resets, when reported.
    pub banked_resets: Option<u64>,
    pub banked_expires_at_ms: Option<u64>,
}

impl AccountUsageRow {
    /// A reset deadline invalidates the number. It is not proof that the
    /// provider refilled the window or made a reset available.
    pub fn discard_expired(&mut self, now: u64) {
        let count = self.windows.len();
        self.windows
            .retain(|w| w.resets_at_ms.is_none_or(|ms| ms > now));
        if self.windows.len() != count {
            self.exhausted = false;
        }
        if self.banked_expires_at_ms.is_some_and(|ms| ms <= now) {
            self.banked_resets = None;
            self.banked_expires_at_ms = None;
        }
    }

    /// Red when out, amber when the daemon could not read usage, else green.
    pub fn status(&self) -> AccountStatus {
        if self.error.is_some() {
            AccountStatus::Unknown
        } else if self.exhausted || self.windows.iter().any(|w| w.left_pct == 0) {
            AccountStatus::Exhausted
        } else if self.windows.is_empty() {
            AccountStatus::Unknown
        } else {
            AccountStatus::Available
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountStatus {
    Available,
    Unknown,
    Exhausted,
}

/// True for errors that mean "this account is out of quota right now".
pub fn is_rate_limit(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| part == "429")
        || m.contains("rate limit")
        || m.contains("rate_limit")
        || m.contains("usage limit")
        || m.contains("usage_limit")
        || m.contains("too many requests")
        || m.contains("quota")
        || m.contains("selected serverless account is cooling down")
}

fn valid_email(value: &str) -> Option<(&str, &str)> {
    let (local, domain) = value.split_once('@')?;
    (value.len() <= 1016
        && value.chars().count() <= 254
        && !local.is_empty()
        && !domain.is_empty()
        && domain
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-'))
        && local
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '+' | '-' | '_' | '*')))
    .then_some((local, domain))
}

/// Match the two masks the computer account store is allowed to publish.
pub fn masked_email(value: &str) -> Option<&str> {
    let (local, _) = valid_email(value)?;
    let visible = |c: &char| *c != '*';
    match local.chars().collect::<Vec<_>>().as_slice() {
        [a, '*'] if visible(a) => Some(value),
        [a, '*', '*', '*', b] if visible(a) && visible(b) => Some(value),
        _ => None,
    }
}

/// A heartbeat can report the selected credential before the daemon has a
/// usage snapshot. Apply the same redaction to both sources of live identity.
pub fn reported_name<'a>(method: &str, email: Option<&'a str>) -> Option<&'a str> {
    match method {
        "oauth" => Some(email.and_then(masked_email).unwrap_or("OAuth")),
        "api_key" => Some("API key"),
        _ => None,
    }
}

fn display_name(value: &str) -> Option<String> {
    if let Some(mask) = masked_email(value) {
        return Some(mask.to_owned());
    }
    let (local, domain) = valid_email(value)?;
    Some(format!("{}***@{domain}", local.chars().next()?))
}

fn window_label(value: &str) -> Option<&'static str> {
    ["5h", "7d", "Gemini", "Claude", "Sonnet", "Opus", "Other"]
        .into_iter()
        .find(|label| value == *label)
}

fn safe_error(status: &str) -> Option<String> {
    match status {
        "expired" => Some("Login expired".into()),
        "throttled" => Some("Limit lookup throttled".into()),
        "unavailable" => Some("Limits unavailable".into()),
        _ => None,
    }
}

fn millis(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .filter(|n| (1..=253_402_300_799_999).contains(n))
}

/// Optional metadata is never a reason to reject an otherwise valid session.
/// Rebuild rows from allowlisted values even when the server is older or buggy.
pub(crate) fn live_rows<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<AccountUsageRow>, D::Error> {
    let data = Value::deserialize(d)?;
    let mut rows = Vec::new();
    for account in data.as_array().into_iter().flatten().take(16) {
        let Some(provider) = ["openai", "anthropic", "google", "gemini"]
            .into_iter()
            .find(|p| account["provider"].as_str() == Some(*p))
        else {
            continue;
        };
        let Some(name) = account["auth_method"]
            .as_str()
            .and_then(|method| reported_name(method, account["email"].as_str()))
        else {
            continue;
        };
        let status = account["status"].as_str().unwrap_or_default();
        let error = safe_error(status);
        let windows = account["windows"]
            .as_array()
            .into_iter()
            .flatten()
            .take(6)
            .filter(|_| error.is_none())
            .filter_map(|w| {
                Some(UsageWindow {
                    label: window_label(w["label"].as_str()?)?.to_string(),
                    left_pct: w["left_pct"].as_u64().filter(|&p| p <= 100)? as u8,
                    resets_at_ms: millis(&w["resets_at_ms"]),
                })
            })
            .collect();
        let banked_resets = account["banked_resets"]
            .as_u64()
            .filter(|n| (1..=1000).contains(n));
        rows.push(AccountUsageRow {
            provider,
            name: name.into(),
            label: String::new(),
            windows,
            error,
            exhausted: status == "exhausted",
            banked_resets,
            banked_expires_at_ms: banked_resets
                .and_then(|_| millis(&account["banked_expires_at_ms"])),
        });
    }
    Ok(rows)
}

/// The runtime command has a different wire format: ratios are *used* quota,
/// timestamps are RFC3339, and a failed lookup may carry stale last-known data.
pub fn parse(data: &Value) -> Vec<AccountUsageRow> {
    let mut rows = vec![];
    for provider in ["openai", "anthropic"] {
        for account in data[provider].as_array().into_iter().flatten().take(16) {
            let Some(label) = account["label"].as_str() else {
                continue;
            };
            let error = account["error"]
                .as_str()
                .map(str::to_ascii_lowercase)
                .and_then(|e| {
                    safe_error(
                        if e.contains("401") || e.contains("expired") || e.contains("unauthorized")
                        {
                            "expired"
                        } else if is_rate_limit(&e) || e.contains("throttled") {
                            "throttled"
                        } else {
                            "unavailable"
                        },
                    )
                });
            let mut windows = vec![];
            let mut add = |ratio: &Value, name: &str, reset: &Value| {
                let Some(ratio) = ratio.as_f64().filter(|v| (0.0..=1.0).contains(v)) else {
                    return;
                };
                if error.is_some() || windows.len() == 6 {
                    return;
                }
                let label = match name {
                    "Fable 7d" | "Sonnet 7d" | "Opus 7d" => name,
                    "5-hour" | "5-hour window" => "5h",
                    "7-day" | "7-day window" => "7d",
                    "" => return,
                    _ => window_label(name).unwrap_or("Other"),
                };
                windows.push(UsageWindow {
                    label: label.into(),
                    // The daemon rounds *used* f32 percentages before subtracting.
                    left_pct: 100 - (ratio as f32 * 100.0).round() as u8,
                    resets_at_ms: reset.as_str().and_then(crate::timing::timestamp_ms),
                });
            };
            add(
                &account["five_hour_ratio"],
                account["primary_label"].as_str().unwrap_or("5h"),
                &account["five_hour_resets_at"],
            );
            add(
                &account["seven_day_ratio"],
                account["secondary_label"].as_str().unwrap_or("7d"),
                &account["seven_day_resets_at"],
            );
            for window in account["additional_windows"]
                .as_array()
                .into_iter()
                .flatten()
                .take(6)
            {
                if let Some(label) = window["label"].as_str() {
                    add(&window["usage_ratio"], label, &window["resets_at"]);
                }
            }
            rows.push(AccountUsageRow {
                provider,
                label: label.into(),
                name: account["email"]
                    .as_str()
                    .and_then(display_name)
                    .unwrap_or_else(|| "OAuth".into()),
                windows,
                error,
                exhausted: account["exhausted"].as_bool().unwrap_or(false),
                banked_resets: account["banked_resets"]
                    .as_u64()
                    .filter(|n| (1..=1000).contains(n)),
                banked_expires_at_ms: account["banked_expires_at"]
                    .as_str()
                    .and_then(crate::timing::timestamp_ms),
            });
        }
    }
    rows
}

#[cfg(test)]
#[path = "account_usage_source_tests.rs"]
mod source_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_usage_on_attach_not_just_after_failure_and_never_crosses_sessions() {
        let mut session = crate::SessionState::default();
        let event = |v| crate::ConnectionOutput::Event(serde_json::from_value(v).unwrap());
        let attach =
            |id| event(json!({"ev":"attached", "session":{"session_id":id,"status":"idle"}}));
        let usage = |id| {
            event(
                json!({"ev":"runtime_command_result", "session_id":id, "command":"usage", "message":"", "data":{"openai":[{"label":"work","email":"private@example.test", "five_hour_ratio":0.9,"five_hour_resets_at":"2027-01-01T00:00:00Z","banked_resets":2,"banked_expires_at":"2027-01-01T00:00:00Z"}]}}),
            )
        };
        session.apply(attach("first"));
        assert!(std::mem::take(&mut session.account_usage_wanted));
        session.apply(usage("second"));
        assert!(session.account_usage.is_empty());
        session.apply(usage("first"));
        assert!(session.error_banner.is_none());
        assert!(session.account_usage_received.is_some());
        let row = &mut session.account_usage[0];
        assert_eq!(row.name, "p***@example.test");
        assert_eq!(row.windows[0].left_pct, 10);
        assert_eq!(row.banked_resets, Some(2));
        row.discard_expired(1_798_761_600_000);
        assert!(row.windows.is_empty());
        assert_eq!(row.banked_resets, None);
        assert_eq!(row.status(), AccountStatus::Unknown);
        session.apply(attach("second"));
        session.apply(usage("first"));
        assert!(session.account_usage.is_empty());
        assert!(session.account_usage_received.is_none());
    }

    #[test]
    fn live_summary_accepts_only_safe_names_labels_and_ranges() {
        let value = json!([
            {"provider":"openai","auth_method":"oauth","email":"p***e@example.test", "windows":[
                {"label":"5h","left_pct":0,"resets_at_ms":1337},{"label":"7d","left_pct":22},
                {"label":"private","left_pct":20},{"label":"5h","left_pct":101},{"label":"7d","left_pct":-1}],
                "banked_resets":1,"banked_expires_at_ms":1234},
            {"provider":"anthropic","auth_method":"oauth","email":"private@example.test","status":"expired","windows":[{"label":"5h","left_pct":100}]},
            {"provider":"google","auth_method":"api_key","email":"p***e@example.test","label":"private","error":"private"},
            {"provider":"private","auth_method":"oauth"}, null, "private"
        ]);
        let mut rows = live_rows(value).unwrap();
        assert_eq!(rows.len(), 3);
        assert!(!format!("{rows:?}").contains("private"));
        assert_eq!(rows[0].name, "p***e@example.test");
        assert_eq!(rows[0].status(), AccountStatus::Exhausted);
        assert_eq!(rows[0].windows.len(), 2);
        assert_eq!(rows[1].name, "OAuth");
        assert_eq!(rows[1].error.as_deref(), Some("Login expired"));
        assert!(rows[1].windows.is_empty());
        assert_eq!(rows[2].name, "API key");
        rows[0].discard_expired(1337);
        assert_eq!(rows[0].status(), AccountStatus::Available);
        assert_eq!(rows[0].windows[0].left_pct, 22);
        assert!(rows[0].banked_resets.is_none());
        assert!(masked_email("private*@example.test").is_none());
        assert!(masked_email("a***b@a@@b").is_none());
        assert!(masked_email("a*@example.test").is_some());
        assert!(live_rows(json!({"invalid":1})).unwrap().is_empty());
        let row = json!({"provider":"openai","auth_method":"oauth"});
        assert_eq!(live_rows(Value::Array(vec![row; 25])).unwrap().len(), 16);
    }

    #[test]
    fn recognizes_rate_limit_errors_only() {
        assert!(is_rate_limit(
            "turn failed (429 Too Many Requests): slow down"
        ));
        assert!(is_rate_limit("You have hit your usage limit"));
        assert!(!is_rate_limit(
            "turn failed (502 Bad Gateway): connection reset"
        ));
    }

    #[test]
    fn parses_router_snapshot() {
        let rows = parse(&json!({
            "anthropic": [{"label": "otter", "email": "j***5@gmail.com", "exhausted": true,
                "primary_label": "5h", "five_hour_ratio": 0.0, "secondary_label": "7d",
                "seven_day_ratio": 1.0, "error": null,
                "additional_windows": [{"label": "Fable 7d", "usage_ratio": 0.07}]}],
            "openai": [{"label": "solo", "email": null, "exhausted": false,
                "five_hour_ratio": 0.01, "seven_day_ratio": null, "error": null, "banked_resets": 1}],
        }));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].name, "j***5@gmail.com");
        assert_eq!(
            rows[1]
                .windows
                .iter()
                .map(|w| (w.label.as_str(), w.left_pct))
                .collect::<Vec<_>>(),
            [("5h", 100), ("7d", 0), ("Fable 7d", 93)]
        );
        assert_eq!(rows[1].status(), AccountStatus::Exhausted);
        assert_eq!(rows[0].name, "OAuth");
        assert_eq!(rows[0].banked_resets, Some(1));
        assert_eq!(rows[0].status(), AccountStatus::Available);
        assert!(parse(&json!({"unexpected": true})).is_empty());
    }
}
