use super::*;
use serde_json::json;

#[test]
fn runtime_and_live_heartbeat_report_the_same_remaining_quota() {
    let runtime = parse(&json!({"openai":[{
        "label":"work", "email":"a***z@example.test",
        "primary_label":"5-hour window", "five_hour_ratio":0.125,
        "five_hour_resets_at":"2030-01-01T00:00:00Z",
        "secondary_label":"7-day window", "seven_day_ratio":0.995
    }]}));
    let synced: crate::mobile_sync::SyncedSession = serde_json::from_value(json!({
        "session_id":"new", "source":"local", "host":"laptop", "message_count":0, "live":true,
        "context":{"account_usage":[{
            "provider":"openai", "auth_method":"oauth", "email":"a***z@example.test",
            "windows":[{"label":"5h", "left_pct":87, "resets_at_ms":1_893_456_000_000u64},
                       {"label":"7d", "left_pct":0}]
        }]}
    }))
    .unwrap();
    let live = synced.context.unwrap().account_usage;
    assert_eq!(runtime[0].windows, live[0].windows);
    assert_eq!(runtime[0].name, live[0].name);
    assert_eq!(runtime[0].status(), AccountStatus::Exhausted);
}

#[test]
fn runtime_supports_extra_windows_without_legacy_slots_and_hides_failed_lookups() {
    let rows = parse(&json!({"anthropic":[
        {"label":"primary", "additional_windows":vec![json!({"label":"Opus 7d", "usage_ratio":0.5}); 9]},
        {"label":"secondary", "error":"Couldn't fetch usage (429: lookup throttled)",
         "five_hour_ratio":0.4, "additional_windows":[{"label":"Opus 7d", "usage_ratio":0.25}]}
    ]}));
    assert_eq!(rows[0].windows.len(), 6);
    assert!(rows[1].windows.is_empty());
    assert_eq!(rows[1].error.as_deref(), Some("Limit lookup throttled"));
    assert_eq!(rows[1].status(), AccountStatus::Unknown);
}

#[test]
fn a_missing_inventory_must_not_expose_unmasked_identities_or_account_routes() {
    let context: crate::mobile_sync::LiveContext = serde_json::from_value(json!({
        "auth_method":"oauth", "account_masked_email":"a***z@example.test",
        "account_usage":{"not":"a list"}
    }))
    .unwrap();
    assert!(context.account_usage.is_empty());
    assert_eq!(
        reported_name(
            context.auth_method.as_deref().unwrap(),
            context.account_masked_email.as_deref()
        ),
        Some("a***z@example.test")
    );
    assert_eq!(
        reported_name("api_key", Some("a***z@example.test")),
        Some("API key")
    );
    assert_eq!(
        reported_name("oauth", Some("private@example.test")),
        Some("OAuth")
    );
    assert_eq!(reported_name("openai-oauth@private", None), None);
}
