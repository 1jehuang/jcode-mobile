//! Account router usage, shown when a turn hits a rate or usage limit.
//! Parsed from the daemon's `usage` runtime command JSON so unknown fields
//! and older daemons degrade to an empty list instead of an error.
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct UsageWindow {
    pub label: String,
    /// Remaining quota, 0..=100.
    pub left_pct: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AccountUsageRow {
    /// `anthropic` or `openai`.
    pub provider: &'static str,
    pub label: String,
    /// Masked email when the daemon knows it, else the account label.
    pub name: String,
    pub windows: Vec<UsageWindow>,
    pub exhausted: bool,
    pub error: Option<String>,
    /// Claimable banked resets, when reported.
    pub banked_resets: Option<u64>,
}

impl AccountUsageRow {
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
    m.split(|c: char| !c.is_ascii_alphanumeric()).any(|part| part == "429")
        || m.contains("rate limit")
        || m.contains("rate_limit")
        || m.contains("usage limit")
        || m.contains("usage_limit")
        || m.contains("too many requests")
        || m.contains("quota")
        || m.contains("selected serverless account is cooling down")
}

fn display_name(name: &str) -> String {
    let Some((local, domain)) = name.split_once('@') else { return name.to_owned() };
    if local.contains('*') { return name.to_owned() }
    format!("{}***@{}", local.chars().next().unwrap_or('*'), domain)
}

pub fn parse(data: &Value) -> Vec<AccountUsageRow> {
    let mut rows = vec![];
    for provider in ["anthropic", "openai"] {
        for account in data[provider].as_array().into_iter().flatten() {
            let Some(label) = account["label"].as_str() else { continue };
            let left = |ratio: &Value| {
                ratio.as_f64().map(|r| ((1.0 - r) * 100.0).round().clamp(0.0, 100.0) as u8)
            };
            let mut windows = vec![];
            for (ratio, name, fallback) in [
                ("five_hour_ratio", "primary_label", "5h"),
                ("seven_day_ratio", "secondary_label", "7d"),
            ] {
                if let Some(left_pct) = left(&account[ratio]) {
                    let label = account[name].as_str().unwrap_or(fallback).to_string();
                    windows.push(UsageWindow { label, left_pct });
                }
            }
            for window in account["additional_windows"].as_array().into_iter().flatten() {
                if let (Some(label), Some(left_pct)) =
                    (window["label"].as_str(), left(&window["usage_ratio"]))
                {
                    windows.push(UsageWindow { label: label.to_string(), left_pct });
                }
            }
            rows.push(AccountUsageRow {
                provider,
                label: label.to_string(),
                name: display_name(account["email"].as_str().unwrap_or(label)),
                windows,
                exhausted: account["exhausted"].as_bool().unwrap_or(false),
                error: account["error"].as_str().map(str::to_string),
                banked_resets: account["banked_resets"].as_u64().filter(|n| *n > 0),
            });
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn recognizes_rate_limit_errors_only() {
        assert!(is_rate_limit("turn failed (429 Too Many Requests): slow down"));
        assert!(is_rate_limit("You have hit your usage limit"));
        assert!(!is_rate_limit("turn failed (502 Bad Gateway): connection reset"));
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
        assert_eq!(rows[0].name, "j***5@gmail.com");
        assert_eq!(
            rows[0].windows.iter().map(|w| (w.label.as_str(), w.left_pct)).collect::<Vec<_>>(),
            [("5h", 100), ("7d", 0), ("Fable 7d", 93)]
        );
        assert_eq!(rows[0].status(), AccountStatus::Exhausted);
        assert_eq!(rows[1].name, "solo");
        assert_eq!(rows[1].banked_resets, Some(1));
        assert_eq!(rows[1].status(), AccountStatus::Available);
        assert!(parse(&json!({"unexpected": true})).is_empty());
    }
}
