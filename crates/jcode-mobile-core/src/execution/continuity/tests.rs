//! The only configurable origins are two numeric test ports on 127.0.0.1.
//! These tests never open a saved login, produce a local cache, or connect to
//! the production gateway, relay, SSH, a provider or a computer.
use super::*;
use serde_json::{Value, json};
use std::thread;

mod dispatch;
mod http;
use http::*;

const SID: &str = "session_otter_1234567890123_ab";
const TOKEN: &str = "synthetic-mobile-key";
const TENANT: &str = "synthetic-owner";
const REV: &str = "20c914cf-f22a-4cd1-8850-13b2dad0d034";
const ACTIVE: &str = "def3198c-49cb-4eb3-abff-abaaf771d4ab";
const CURSOR: &str = "1234567890abcdef1234567890abcdef1234567890abcdef1234567890abcdef";

fn account() -> Account {
    Account { given_name: None, name: None, email: None, api_key: TOKEN.into(), api_base: DEFAULT_API_BASE.into() }
}

fn loopback(account: &Account, id: &str, gateway: u16, relay: u16) -> Result<Arc<View>> {
    assert!(gateway > 0 && relay > 0);
    let config = crate::Config::cloud(account.clone());
    let client = Gateway::for_connection(&config).for_test_ports((gateway, relay));
    View::new(account, id, client)
}

fn ready() -> Value {
    json!({"session_id":SID,"tenant_id":TENANT,"state":"ready","revision":REV,"provider":"openai",
        "history":{"ev":"history","session_id":SID,"messages":[
            {"role":"user","content":"native prompt"}, {"role":"assistant","content":"native answer"}
        ]},"cursor":CURSOR})
}

fn active() -> Value {
    let mut value = ready();
    value["state"] = "active".into();
    value["active_turn_id"] = ACTIVE.into();
    value["cursor"] = "c".repeat(64).into();
    value["history"]["messages"][1]["content"] = "partial reply".into();
    value["execution_environments"] = json!([
        {"kind":"device","name":"Laptop","state":"offline"},
        {"kind":"sandbox","name":"Sandbox 1","state":"busy"},
        {"kind":"device","name":"/untrusted/path","state":"busy"}
    ]);
    value
}

fn blocked() -> Value {
    json!({"session_id":SID,"tenant_id":TENANT,"state":"blocked","reason":"unknown_outcome","revision":REV})
}

#[test]
fn continuity_tools_mobile_read_preserves_live_phases_and_legacy_success() {
    use crate::{SessionState, ToolStatus};
    let (view, task) = serve(|s| {
        let mut snapshot = active();
        snapshot["history"]["messages"] = json!([
            {"role":"user","content":"Verify the build"},
            {"role":"tool","content":"","tool":{"id":"old","name":"read"}},
            {"role":"tool_succeeded","content":"","tool":{"id":"a","name":"read","input":{"intent":"Read manifest","output_bytes":80000}}},
            {"role":"tool_failed","content":"","tool":{"id":"b","name":"bash","input":{"intent":"Check build","output_bytes":24}}},
            {"role":"tool_running","content":"","tool":{"id":"c","name":"bash","input":{"intent":"Run tests","output_bytes":65536}}},
            {"role":"tool_start","content":"","tool":{"id":"d","name":"read","input":{"intent":"Review errors"}}}
        ]);
        s.open(snapshot);
    });
    let snapshot = view.refresh(None).unwrap();
    task.join().unwrap();
    let Some(ApiEvent::History { session_id, messages, images }) = snapshot.history else { panic!("missing history") };
    let state = SessionState::from_continuity_history(session_id, messages, images, snapshot.state == State::Active);
    let calls = &state.transcript[1].tool_calls;
    assert_eq!(calls.len(), 5);
    let sizes: Vec<_> = calls.iter().map(|c| c.preview.as_ref().and_then(|p| p.output_bytes)).collect();
    assert_eq!(sizes, [None, Some(80000), Some(24), None, None]);
    for (call, (status, intent)) in calls.iter().zip([
        (ToolStatus::Succeeded, None),
        (ToolStatus::Succeeded, Some("Read manifest")),
        (ToolStatus::Failed(String::new()), Some("Check build")),
        (ToolStatus::Running, Some("Run tests")),
        (ToolStatus::StreamingInput, Some("Review errors")),
    ]) {
        assert_eq!(call.status, status);
        assert_eq!(call.preview_intent(), intent);
        assert!(call.input.is_empty() && call.output.is_empty());
    }
}

#[test]
fn active_partial_history_conditional_ready_and_blocked_preserve_the_same_session() {
    let (view, task) = serve(|s| {
        s.open(active());
        let cursor = "c".repeat(64);
        let mut same = active();
        same.as_object_mut().unwrap().remove("history");
        s.get(VIEW, Some(&cursor)).ok(same);
        let mut committed = ready();
        committed["revision"] = ACTIVE.into();
        s.get(VIEW, Some(&cursor)).ok(committed);
        s.get(VIEW, Some(CURSOR)).ok(blocked());
        s.get(VIEW, None).reply(404, json!({"message":"private account data"}));
    });
    let mut snapshot = view.refresh(None).unwrap();
    assert!(snapshot.confirms(ACTIVE) && snapshot.confirms(REV) && !snapshot.ready());
    assert_eq!(snapshot.execution_environments.as_ref().unwrap().len(), 2);
    assert!(prepare_send(&account(), &snapshot, "wait").is_err());
    let mut state = crate::SessionState::default();
    state.session_id = Some(SID.into());
    state.apply_peek_history(snapshot.history.take().unwrap());
    assert_eq!(state.transcript[0].text, "native prompt");
    assert_eq!(state.transcript[1].text, "partial reply");
    let same = refresh(&account(), SID, Some(&snapshot)).unwrap();
    assert!(same.history.is_none() && same.confirms(ACTIVE));
    let mut complete = refresh(&account(), SID, Some(&same)).unwrap();
    assert!(complete.ready() && complete.confirms(ACTIVE));
    state.apply_peek_history(complete.history.take().unwrap());
    assert_eq!(state.transcript.len(), 2);
    assert_eq!(state.transcript[1].text, "native answer");
    let blocked = refresh(&account(), SID, Some(&complete)).unwrap();
    assert_eq!(blocked.reason.as_deref(), Some("unknown_outcome"));
    assert!(blocked.history.is_none() && blocked.confirms(REV) && !blocked.confirms(ACTIVE));
    assert!(prepare_send(&account(), &blocked, "no").is_err());
    let error = refresh(&account(), SID, Some(&blocked)).unwrap_err();
    assert!(!error.contains("private account data"));
    assert_eq!(state.transcript[1].text, "native answer");
    task.join().unwrap();
}

#[test]
fn malformed_identity_state_history_or_cursor_cannot_replace_a_verified_snapshot() {
    let mut bad = vec![unchanged(), unchanged(), unchanged()];
    bad[0]["cursor"] = "b".repeat(64).into();
    bad[1]["revision"] = ACTIVE.into();
    bad[2]["state"] = "active".into();
    bad[2]["active_turn_id"] = ACTIVE.into();
    for (field, value) in [
        ("tenant_id", json!("other")),
        ("session_id", json!("session_other")),
        ("state", json!("future")),
        ("state", json!("active")),
        ("state", json!("blocked")),
        ("reason", json!("private failure")),
        ("active_turn_id", json!(ACTIVE)),
        ("failed_turn_id", json!(ACTIVE)),
        ("revision", json!("incorrect")),
        ("provider", json!("other")),
        ("history", json!({"ev":"ok"})),
        ("history", json!({"ev":"history","session_id":"other","messages":[]})),
        ("cursor", json!(CURSOR.to_uppercase())),
        ("cursor", json!("x\r\ny")),
    ] {
        let mut value_with_error = ready();
        value_with_error[field] = value;
        bad.push(value_with_error);
    }
    let mut oversized = ready();
    oversized["history"]["messages"] = Value::Array(vec![json!({"role":"user","content":"a"}); 4097]);
    bad.push(oversized);
    let count = bad.len();
    let (view, task) = serve(move |s| {
        s.open(ready());
        for invalid in bad {
            s.get(VIEW, Some(CURSOR)).ok(invalid);
        }
        s.get(VIEW, Some(CURSOR)).ok(unchanged());
    });
    let snapshot = view.refresh(None).unwrap();
    for _ in 0..count {
        assert_eq!(refresh(&account(), SID, Some(&snapshot)).unwrap_err(), INVALID);
    }
    assert!(prepare_send(&account(), &snapshot, "stale").is_err());
    assert!(refresh(&account(), SID, Some(&snapshot)).unwrap().ready());
    task.join().unwrap();
}

#[test]
fn viewer_requires_durable_runtime_capability_and_complete_initial_history() {
    let (view, task) = serve(|s| {
        let mut legacy = presence();
        legacy.as_object_mut().unwrap().remove("runtime");
        legacy["context"] = json!({"runtime":"serverless"});
        s.relay().ok(json!({"session":legacy}));
        s.relay().ok(json!({"session":presence()}));
        s.health().ok(json!({"ok":true,"capabilities":REQUIRED}));
        s.open(unchanged());
        let mut no_revision = ready();
        no_revision.as_object_mut().unwrap().remove("revision");
        s.open(no_revision);
    });
    assert_eq!(view.refresh(None).unwrap_err().message, UNSUPPORTED);
    assert_eq!(view.refresh(None).unwrap_err().message, UNSUPPORTED);
    assert_eq!(view.refresh(None).unwrap_err().message, INVALID);
    let display = view.refresh(None).unwrap();
    assert!(!display.ready() && display.history.is_some());
    assert!(prepare_send(&account(), &display, "must not send").is_err());
    task.join().unwrap();
}

#[test]
fn unsafe_id_origin_account_or_forged_send_facts_stop_before_network() {
    for id in ["session_exec-existing", "session_", "other", "session_a?", "session_x/y", "session_a#b"] {
        assert!(loopback(&account(), id, 1, 2).is_err());
    }
    let custom = Account { api_base: "https://api.jcode.sh/v1.other".into(), ..account() };
    let user_b = Account { api_key: "other-owner".into(), ..account() };
    for invalid in [&custom, &Account { api_key: "cannot\r\nescape".into(), ..account() }] {
        assert!(!eligible(invalid));
        assert!(loopback(invalid, SID, 1, 2).is_err());
    }
    let (view, task) = serve(|s| {
        s.open(ready());
        s.prepare();
        s.get(VIEW, Some(CURSOR)).ok(unchanged());
    });
    let snapshot = view.refresh(None).unwrap();
    for invalid in [&custom, &user_b] {
        assert!(refresh(invalid, SID, Some(&snapshot)).is_err());
        assert!(prepare_send(invalid, &snapshot, "private draft").is_err());
    }
    assert!(refresh(&account(), "session_other", Some(&snapshot)).is_err());
    for n in 0..5 {
        let mut altered = snapshot.clone();
        match n {
            0 => altered.tenant_id = "other".into(),
            1 => altered.session_id = "session_other".into(),
            2 => altered.provider = Some("anthropic".into()),
            3 => altered.revision = Some(ACTIVE.into()),
            _ => altered.cursor = Some("f".repeat(64)),
        }
        assert!(prepare_send(&account(), &altered, "private draft").is_err());
    }
    assert!(prepare_send(&account(), &snapshot, " \n ").is_err());
    assert!(prepare_send(&account(), &snapshot, &"🙂".repeat(50_001)).is_err());
    let prepared = prepare_send(&account(), &snapshot, "private draft").unwrap();
    assert_eq!(format!("{prepared:?}"), "PreparedSend");
    assert!(matches!(prepared.submit(&user_b), SendOutcome::Rejected(_)));
    assert!(refresh(&account(), SID, Some(&snapshot)).unwrap().ready());
    task.join().unwrap();
}

#[test]
fn discovery_provider_revision_and_fresh_exact_relay_all_fail_closed() {
    let mut cases = Vec::new();
    for (field, value) in [
        ("session_id", json!("session_other")),
        ("source", json!("cloud")),
        ("runtime", json!("local")),
        ("live", json!(true)),
        ("busy", json!(true)),
        ("pending_delivery", json!(true)),
        ("pending_delivery", json!("false")),
    ] {
        let mut row = presence();
        row[field] = value;
        cases.push(row);
    }
    for field in ["runtime", "live", "busy", "pending_delivery"] {
        let mut row = presence();
        row.as_object_mut().unwrap().remove(field);
        cases.push(row);
    }
    let count = cases.len();
    let (view, task) = serve(move |s| {
        s.open(ready());
        s.discovery().ok(json!({"enabled":false}));
        s.discovery().ok(json!({"enabled":true}));
        s.health().ok(json!({"ok":true,"capabilities":REQUIRED}));
        for (field, value) in [
            ("provider", json!("anthropic")),
            ("tenant_id", json!("other")),
            ("stored_providers", json!(["anthropic"])),
            ("imported_providers", json!(1)),
        ] {
            s.enroll();
            let mut response = exchange("openai", WRITE);
            response[field] = value;
            s.auth("openai").ok(response);
        }
        s.check().ok(active());
        s.check().ok(blocked());
        for (field, value) in [
            ("revision", json!(ACTIVE)),
            ("provider", json!("anthropic")),
            ("revision", Value::Null),
            ("provider", Value::Null),
        ] {
            let mut response = unchanged();
            response[field] = value;
            s.check().ok(response);
        }
        for row in cases {
            s.check().ok(unchanged());
            s.relay().ok(json!({"session":row}));
        }
        s.get(VIEW, Some(CURSOR)).ok(unchanged());
    });
    let snapshot = view.refresh(None).unwrap();
    for _ in 0..(12 + count) {
        assert!(prepare_send(&account(), &snapshot, "must not be posted").is_err());
    }
    assert!(refresh(&account(), SID, Some(&snapshot)).unwrap().ready());
    task.join().unwrap();
}

#[test]
fn a_display_snapshot_is_never_send_authority() {
    let snapshot: Snapshot = serde_json::from_value(ready()).unwrap();
    assert!(snapshot.ready() && snapshot.confirms(REV) && !snapshot.confirms(ACTIVE));
    assert!(prepare_send(&account(), &snapshot, "draft").is_err());
    assert!(refresh(&account(), SID, Some(&snapshot)).is_err());
    assert!(!format!("{snapshot:?}").contains("native prompt"));
}

/// Run only with a synthetic local relay, grant issuer and native worker. The
/// harness may drop the laptop immediately after JCODE_CONTINUITY_ACTIVE.
#[test]
#[ignore = "requires a synthetic loopback relay and gateway"]
fn continuity_loopback() {
    use std::env::var;
    use std::io::Write;
    assert_eq!(var("JCODE_TEST_SESSION").as_deref(), Ok("1"));
    let port = |name| var(name).expect("missing loopback port").parse::<u16>().unwrap();
    let account = Account { api_key: var("JCODE_CONTINUITY_TOKEN").expect("missing synthetic token"), ..account() };
    let id = var("JCODE_CONTINUITY_SESSION_ID").unwrap();
    let active = var("JCODE_CONTINUITY_ACTIVE_ID").ok();
    let prompt = var("JCODE_CONTINUITY_PROMPT")
        .unwrap_or_else(|_| "Continue this synthetic conversation from the phone.".into());
    let view =
        loopback(&account, &id, port("JCODE_CONTINUITY_GATEWAY_PORT"), port("JCODE_CONTINUITY_RELAY_PORT")).unwrap();
    // Registration can briefly precede checkpoint publication, and the
    // active lease can briefly outlive a commit. Never retry a submission.
    let poll = |known: Option<&Snapshot>| {
        for _ in 0..20 {
            let response = match known {
                Some(previous) => refresh(&account, &id, Some(previous)),
                None => view.refresh(None).map_err(|e| e.message),
            };
            match response {
                Err(e) if e == http_error(409).message => thread::sleep(Duration::from_millis(100)),
                result => return result.unwrap(),
            }
        }
        panic!("gateway remained in transition");
    };
    let mut snapshot = poll(None);
    let deadline = Instant::now() + Duration::from_secs(180);
    let mut saw_active = false;
    loop {
        assert!(Instant::now() < deadline, "timed out waiting for native readiness and an offline relay");
        assert_eq!(snapshot.session_id, id);
        if snapshot.state == State::Active && !saw_active {
            if let Some(turn) = &active {
                assert_eq!(snapshot.active_turn_id.as_ref(), Some(turn));
            }
            assert!(matches!(&snapshot.history, Some(ApiEvent::History { session_id, messages, .. })
                if session_id == &id && messages.iter().any(|m| m.role == "user")));
            saw_active = true;
            println!("JCODE_CONTINUITY_ACTIVE");
            std::io::stdout().flush().unwrap();
        }
        assert_ne!(snapshot.state, State::Blocked, "native chat became blocked");
        if snapshot.ready() && view.relay_offline().unwrap() {
            break;
        }
        thread::sleep(Duration::from_millis(250));
        snapshot = poll(Some(&snapshot));
    }
    if let Some(active) = active {
        assert!(saw_active && snapshot.confirms(&active), "did not observe the expected native turn commit");
    }
    println!("JCODE_CONTINUITY_READY");
    let prepared = prepare_send(&account, &snapshot, &prompt).unwrap();
    let turn = prepared.turn_id().to_owned();
    assert_eq!(prepared.submit(&account), SendOutcome::Accepted);
    println!("JCODE_CONTINUITY_ACCEPTED {turn}");
    std::io::stdout().flush().unwrap();
    let deadline = Instant::now() + Duration::from_secs(180);
    let mut saw_prompt = false;
    loop {
        assert!(Instant::now() < deadline, "timed out waiting for the exact phone turn commit");
        snapshot = poll(Some(&snapshot));
        assert_ne!(snapshot.state, State::Blocked, "phone turn became blocked");
        if let Some(ApiEvent::History { session_id, messages, .. }) = &snapshot.history {
            assert_eq!(session_id, &id);
            saw_prompt |= messages.iter().any(|m| m.role == "user" && m.content == prompt.trim());
        }
        if snapshot.ready() && snapshot.revision.as_ref() == Some(&turn) {
            assert!(saw_prompt, "committed phone prompt missing from same-chat history");
            println!("JCODE_CONTINUITY_COMMITTED {turn}");
            break;
        }
        thread::sleep(Duration::from_millis(250));
    }
}
