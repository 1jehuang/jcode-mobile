//! The context figure is independent of the per-turn activity line.
use super::*;
use serde_json::{Value, json};

fn event(value: Value) -> ConnectionOutput {
    ConnectionOutput::Event(serde_json::from_value(value).unwrap())
}

fn tokens(id: &str) -> ConnectionOutput {
    event(json!({
        "ev":"token_usage", "session_id":id, "input":9_000, "output":501,
        "cache_read_input":5_000, "cache_creation_input":1_000, "effective_budget":32_000
    }))
}

fn route(provider: &str, model: &str) -> ConnectionOutput {
    event(json!({
        "ev":"runtime_info", "session_id":"s", "routes":[], "provider":provider,
        "model":model, "auth_method":"oauth", "account_label":"work"
    }))
}

#[test]
fn prompt_counts_match_daemon_without_changing_live_turn_counters() {
    for (provider, used) in [("anthropic", 15_000), ("Claude", 15_000), ("OpenAI", 9_000)] {
        let mut session = SessionState::default();
        session.session_id = Some("s".into());
        session.apply(route(provider, "model"));
        session.apply_intent(LocalIntent::UserSentMessage("test".into()));
        session.apply(tokens("s"));
        session.apply(tokens("s")); // streaming snapshot, not a delta
        assert_eq!(session.live_tokens(), Some((9_000, 501)));
        session.apply(event(json!({"ev":"turn_done", "session_id":"s"})));
        session.apply(route(provider, "model"));
        assert!(session.live_tokens().is_none());
        assert_eq!(session.context_window.used, Some(used));
        assert_eq!(session.context_window.budget, Some(32_000));

        // Legacy events omit both cache and budget. Neither carries over.
        session.apply(event(
            json!({"ev":"token_usage", "session_id":"s", "input":901, "output":99}),
        ));
        assert_eq!(session.context_window.used, Some(901));
        assert_eq!(session.context_window.budget, None);
        session.apply(event(json!({"ev":"context_cap_changed", "session_id":"s",
            "max_context_tokens":null, "effective_budget":128_000})));
        assert_eq!(session.context_window.budget, Some(128_000));
        assert_eq!(session.context_window.used, Some(901));
        session.apply(event(
            json!({"ev":"token_usage", "session_id":"s", "input":0,
            "output":99, "effective_budget":0}),
        ));
        assert_eq!(session.context_window, ContextWindow::default());
    }
}

#[test]
fn context_never_crosses_sessions_routes_or_compactions() {
    let mut session = SessionState::default();
    session.apply(tokens("other"));
    assert_eq!(session.context_window, ContextWindow::default());
    session.session_id = Some("s".into());
    session.apply(route("anthropic", "first"));
    session.apply(tokens("s"));
    let current = session.context_window;
    session.apply(tokens("other"));
    session.apply(event(
        json!({"ev":"context_cap_changed", "session_id":"other",
        "max_context_tokens":1, "effective_budget":1}),
    ));
    session.apply(event(
        json!({"ev":"compacted", "session_id":"other", "message":"wrong"}),
    ));
    assert_eq!(session.context_window, current);
    session.apply(event(
        json!({"ev":"compacted", "session_id":"s", "message":"done"}),
    ));
    assert!(session.context_window.used.is_none());
    for reset in [
        route("anthropic", "second"),
        event(json!({"ev":"model_info", "session_id":"s", "provider":"openai"})),
        ConnectionOutput::Phase(ConnectionPhase::Disconnected),
        event(json!({"ev":"attached", "session":{"session_id":"s", "status":"idle"}})),
    ] {
        session.apply(tokens("s"));
        assert!(session.context_window.used.is_some());
        session.apply(reset);
        assert_eq!(session.context_window, ContextWindow::default());
    }
    session.apply(tokens("s"));
    session.apply_intent(LocalIntent::ClearedConversation);
    assert_eq!(session.context_window, ContextWindow::default());
    session.apply(route("anthropic", "first"));
    session.apply(tokens("s"));
    session.apply(event(
        json!({"ev":"attached", "session":{"session_id":"new", "status":"idle"}}),
    ));
    session.apply(tokens("s"));
    assert_eq!(session.context_window, ContextWindow::default());
    assert!(session.account_label.is_none() && session.provider_name.is_none());
}
