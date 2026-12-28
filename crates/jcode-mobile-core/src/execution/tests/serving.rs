use super::*;
use crate::{ServingRoute, SessionApiCost, SessionState};

mod selection;

fn opened(s: &Server) {
    s.login();
    s.attach(None);
    s.rpc("get_runtime_info").ok(json!({
        "event":runtime(), "provider":"anthropic", "auth_method":"api_key",
        "served_model":"claude-live", "session_api_cost":{"nanos":"2500000"}
    }));
    initial_reads(s);
}

fn initial_reads(s: &Server) {
    for _ in 0..3 {
        let rpc = s.expect("/v1/mobile/cloud");
        let event = match rpc.body["req"].as_str().unwrap() {
            "get_history" => history(SID, "before"),
            "list_models" => json!({"ev":"models", "session_id":SID, "models":[], "current":"old-selection"}),
            "list_sessions" => json!({"ev":"sessions", "sessions":[]}),
            _ => panic!("unexpected metadata"),
        };
        rpc.event(event);
    }
}

fn until(
    state: &mut SessionState,
    rx: &std::sync::mpsc::Receiver<ConnectionOutput>,
    ready: impl Fn(&SessionState) -> bool,
) {
    while !ready(state) {
        let output = rx.recv_timeout(WAIT).unwrap();
        assert!(!format!("{output:?}").contains(PRIVATE));
        state.apply(output);
        assert!(state.error_banner.is_none());
    }
}

#[test]
fn metadata_only_stream_and_recovery_replace_exact_session_cost_without_rebilling() {
    let (tx, posts) = std::sync::mpsc::channel();
    let (port, server) = fixture(move |s| {
        opened(&s);
        let mut turn = s.expect("/v1/mobile/turn");
        let id = turn.headers["x-jcode-turn-id"].clone();
        let path = format!("/v1/sessions/{SID}/turns/{id}/result");
        turn.stream();
        tx.send(turn).unwrap();
        let poll = s.expect(&path);
        assert_eq!(poll.headers["x-jcode-serving-model"], "1");
        assert_eq!(poll.headers["x-jcode-session-api-cost"], "1");
        poll.respond(
            202,
            json!({"seq":8, "served_account":"openai-api", "served_model":"gpt-live",
            "session_api_cost":{"nanos":"85000000", "partial":true}}),
        );
        s.expect(&path)
            .ok(json!({"session_id":SID, "turn_id":id, "response":"done",
            "served_account":"openai-api", "served_model":"gpt-final",
            "session_api_cost":{"nanos":"81500000", "partial":false}}));
    });
    let (connection, rx) = Connection::start_with_channel(config(port), Some(SID.into()));
    let mut state = SessionState::default();
    until(&mut state, &rx, |s| {
        s.serving_route.is_some() && !s.transcript.is_empty()
    });
    let route = |s: &SessionState| s.serving_route.clone().unwrap();
    assert_eq!(
        route(&state),
        ServingRoute {
            provider: Some("anthropic"),
            auth_method: Some("api_key"),
            selected_auth_method: None,
            selected_account_masked_email: None,
            model: Some("claude-live".into()),
            session_api_cost: Some(SessionApiCost {
                nanos: 2_500_000,
                partial: false
            }),
            reasoning_effort: None,
        }
    );
    connection.send(|id| Request::Message {
        id,
        content: "go".into(),
    });
    let mut turn = posts.recv_timeout(WAIT).unwrap();
    turn.sse(
        json!({"type":"progress", "seq":2, "served_account":format!("claude:{PRIVATE}"),
        "served_model":"claude-fallback"}),
    );
    until(&mut state, &rx, |s| route(s).auth_method == Some("oauth"));
    assert_eq!(route(&state).model.as_deref(), Some("claude-fallback"));
    turn.sse(json!({"type":"progress", "seq":5, "served_account":"openai-api", "served_model":"gpt-live",
        "session_api_cost":{"nanos":"70000000"}, "execution_environments":[{"kind":"device","name":"desk","state":"busy"}]}));
    until(&mut state, &rx, |s| {
        route(s).provider == Some("openai") && s.execution_environments.is_some()
    });
    assert_eq!(route(&state).session_api_cost.unwrap().nanos, 70_000_000);
    turn.sse(
        json!({"type":"progress", "seq":4, "served_account":"claude", "served_model":"old",
        "session_api_cost":{"nanos":"999999999"}, "execution_environments":[]}),
    );
    turn.sse(
        json!({"type":"progress", "seq":6, "served_model":"sk-private-worker-error",
        "session_api_cost":{"nanos": "-1"}, "output_tokens":123}),
    );
    until(&mut state, &rx, |s| s.token_output == 123);
    assert_eq!(route(&state).model.as_deref(), Some("gpt-live"));
    assert_eq!(route(&state).session_api_cost.unwrap().nanos, 70_000_000);
    assert_eq!(state.execution_environments.as_ref().unwrap()[0].name, "desk");
    assert_eq!(state.provider_name.as_deref(), Some("serverless"));
    drop(turn);
    until(&mut state, &rx, |s| {
        route(s).session_api_cost.is_some_and(|c| c.partial)
    });
    assert_eq!(route(&state).session_api_cost.unwrap().nanos, 85_000_000);
    until(&mut state, &rx, |s| {
        !s.is_processing && route(s).model.as_deref() == Some("gpt-final")
    });
    assert_eq!(
        route(&state).session_api_cost,
        Some(SessionApiCost {
            nanos: 81_500_000,
            partial: false
        })
    );
    connection.stop();
    server.join().unwrap();
}

#[test]
fn visible_idle_snapshot_changes_model_provider_price_and_environment_without_history() {
    let (port, server) = fixture(|s| {
        opened(&s);
        let info = s.rpc("runtime_command");
        assert_eq!(info.body["session_id"], SID);
        assert_eq!(info.body["command"], "info");
        info.ok(json!({"event":runtime(), "provider":"openai", "auth_method":"api_key",
            "served_model":"gpt-new", "session_api_cost":{"nanos":"1230000000"},
            "execution_environments":[{"kind":"sandbox", "name":"Sandbox 8", "state":"idle"}]}));
        // Reporting the actual provider must not authorize an exchange or reroute a send.
        let mut turn = s.expect("/v1/mobile/turn");
        assert_eq!(turn.headers["x-jcode-tenant-grant"], "grant-anthropic");
        turn.stream();
        turn.end("200 OK", json!({"session_id":SID,"response":"ok"}).to_string());
    });
    let (connection, rx) = Connection::start_with_channel(config(port), Some(SID.into()));
    let subscription = connection.watch_composer();
    subscription(true);
    let mut state = SessionState::default();
    until(&mut state, &rx, |s| !s.transcript.is_empty());
    let before = state.transcript.clone();
    until(&mut state, &rx, |s| {
        s.serving_route.as_ref().and_then(|r| r.provider) == Some("openai") && s.sandbox_active()
    });
    let route = state.serving_route.as_ref().unwrap();
    assert_eq!(route.model.as_deref(), Some("gpt-new"));
    assert_eq!(route.session_api_cost.unwrap().nanos, 1_230_000_000);
    assert!(!state.is_processing && state.transcript == before);
    drop(subscription);
    connection.send(|id| Request::Message {
        id,
        content: "next".into(),
    });
    until(&mut state, &rx, |s| s.transcript.last().unwrap().text == "ok");
    connection.stop();
    server.join().unwrap();
}

#[test]
fn late_idle_read_does_not_rewind_a_new_stream() {
    let (tx, held) = std::sync::mpsc::channel();
    let (port, server) = fixture(move |s| {
        s.login();
        s.attach(None);
        tx.send(s.rpc("runtime_command")).unwrap();
        let mut turn = s.expect("/v1/mobile/turn");
        turn.stream();
        turn.end(
            "200 OK",
            json!({"session_id":SID,"response":"done", "served_account":"openai-api",
            "served_model":"gpt-final", "session_api_cost":{"nanos":"7"}})
            .to_string(),
        );
    });
    let (client, lease) = local(port).connect(&account(), &|_| {}, &|| false).unwrap();
    client.attach_session(SID).unwrap();
    let events = client.events(Some(SID));
    let probe = client.clone();
    let read = thread::spawn(move || {
        probe.request(A::RuntimeCommand {
            session_id: SID.into(),
            command: jcode_sdk::RuntimeCommand::Info,
            args: vec![],
        })
    });
    let old = held.recv_timeout(WAIT).unwrap();
    client.send_message(SID, "one", vec![], None).unwrap();
    while !matches!(next(&events), E::TurnDone { .. }) {}
    old.ok(
        json!({"event":runtime(),"provider":"anthropic","session_api_cost":{"nanos":"0"},"execution_environments":[]}),
    );
    read.join().unwrap().unwrap();
    assert!(lease.take_route(OTHER).is_none());
    let Some(ConnectionOutput::ServingRoute { route, .. }) = lease.take_route(SID) else {
        panic!()
    };
    assert_eq!(route.model.as_deref(), Some("gpt-final"));
    assert_eq!(route.session_api_cost.unwrap().nanos, 7);
    assert!(lease.take_environments(SID).is_none());
    server.join().unwrap();
}
