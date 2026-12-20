use super::*;
use crate::{EnvironmentKind::*, EnvironmentState::*, ExecutionEnvironment, LocalIntent, SessionState};

fn row(kind: crate::EnvironmentKind, name: &str, state: crate::EnvironmentState) -> ExecutionEnvironment {
    ExecutionEnvironment { kind, name: name.into(), state }
}

#[test]
fn optional_context_preserves_only_safe_typed_facts_in_server_order() {
    let context = |rows: Value| {
        let value = json!({"session_id":"desk", "source":"local", "live":true, "context":{
            "runtime":"serverless", "execution_machine":"legacy", "execution_environments":rows,
        }});
        let session: crate::mobile_sync::SyncedSession = serde_json::from_value(value).unwrap();
        let context = session.context.unwrap();
        assert_eq!(context.execution_machine.as_deref(), Some("legacy"));
        context.execution_environments
    };
    let device = |name: &str| json!({"kind":"device", "name":name, "state":"idle"});
    let sandbox = |n: &str| json!({"kind":"sandbox", "name":format!("Sandbox {n}"), "state":"busy"});
    assert_eq!(context(json!([])), Some(vec![]));
    for invalid in [
        Value::Null,
        json!("xps14"),
        json!({}),
        json!([
            device(""), device("a@b.test"), device("a/b"), device(".dot"), device("bad\nlabel"),
            device("bad name"), device(&"x".repeat(49)), device("SK-secret"), device("jck_foo"),
            device("ghp_hidden"), device("github_pat_secret"), device("Gateway"), device("local"),
            device("sandbox"), device("RUNTIME"), device("jcode-cloud"), sandbox("0"), sandbox("02"),
            sandbox("1.0"), sandbox("+1"), sandbox(&"1".repeat(41)),
            {"kind":"future", "name":"laptop", "state":"idle"},
            {"kind":"device", "name":"xps14", "state":"future"}
        ]),
    ] {
        assert_eq!(context(invalid), None);
    }
    assert_eq!(
        context(json!([
            sandbox("2"), Value::Null, device("xps14"), device("bad label"),
            {"kind":"device", "name":"xps14", "state":"busy"}, sandbox("1"),
            {"kind":"device", "name":"Z_1.example-test", "state":"offline", "extra":"ignored"}
        ]))
        .unwrap(),
        [
            row(Sandbox, "Sandbox 2", Busy),
            row(Device, "xps14", Idle),
            row(Sandbox, "Sandbox 1", Busy),
            row(Device, "Z_1.example-test", Offline)
        ]
    );
    assert_eq!(context(Value::Array((1..=40).map(|n| sandbox(&n.to_string())).collect())).unwrap().len(), 32);
    let mut invalid = vec![Value::Null; 32];
    invalid.push(device("unreachable"));
    assert!(context(Value::Array(invalid)).is_none());
}

#[test]
fn snapshots_never_transfer_or_drive_the_turn_and_busy_always_settles() {
    let snapshot = |sid: &str| ConnectionOutput::ExecutionEnvironments {
        session_id: sid.into(),
        environments: vec![row(Device, "xps14", Offline), row(Sandbox, "Sandbox 2", Busy)],
    };
    let mut state = SessionState::default();
    state.apply(ConnectionOutput::Event(serde_json::from_value(attached()).unwrap()));
    state.apply(ConnectionOutput::Phase(ConnectionPhase::Connected));
    state.apply(snapshot(OTHER));
    assert!(state.execution_environments.is_none());
    state.apply(snapshot(SID));
    assert!(!state.is_processing && state.transcript.is_empty());
    state.apply(ConnectionOutput::Event(E::TurnDone {
        session_id: OTHER.into(),
        pending_soft_interrupts: None,
    }));
    assert_eq!(state.execution_environments.as_ref().unwrap()[1].state, Busy);
    let settled = [row(Device, "xps14", Offline), row(Sandbox, "Sandbox 2", Idle)];
    for event in [
        E::TurnDone { session_id: SID.into(), pending_soft_interrupts: None },
        E::TurnStopped {
            session_id: SID.into(),
            reason: TurnStopReason::Interrupted,
            message: "Interrupted".into(),
            provider_stop_reason: None,
        },
        E::SessionStatus { session_id: SID.into(), status: "idle".into(), pending_soft_interrupts: None },
        E::Error { code: jcode_sdk::api::ErrorCode::Internal, message: "Failed".into() },
    ] {
        state.apply(snapshot(SID));
        state.apply(ConnectionOutput::Event(event));
        assert_eq!(state.execution_environments.as_deref(), Some(settled.as_slice()));
    }
    for phase in [
        ConnectionPhase::Reconnecting { attempt: 1 },
        ConnectionPhase::Sleeping,
        ConnectionPhase::Disconnected,
        ConnectionPhase::Failed { reason: "offline".into() },
    ] {
        state.apply(snapshot(SID));
        state.apply(ConnectionOutput::Phase(phase));
        state.apply(snapshot(SID)); // Stale activity after disconnect has no authority.
        assert_eq!(state.execution_environments.as_deref(), Some(settled.as_slice()));
        state.apply(ConnectionOutput::Phase(ConnectionPhase::Connected));
    }
    // An older response on the same chat is not an explicit clear.
    state.apply(ConnectionOutput::Event(serde_json::from_value(attached()).unwrap()));
    state.apply(ConnectionOutput::Event(serde_json::from_value(history(SID, "same")).unwrap()));
    assert_eq!(state.execution_environments.as_deref(), Some(settled.as_slice()));
    state.apply(snapshot(SID));
    state.apply_intent(LocalIntent::ClearedConversation);
    assert_eq!(state.execution_environments, Some(vec![]));
    state.apply(snapshot(SID));
    state.apply(ConnectionOutput::Event(serde_json::from_value(history(OTHER, "new")).unwrap()));
    assert!(state.execution_environments.is_none());
}

#[test]
fn attach_progress_only_sse_and_recovery_replace_the_same_chats_snapshot() {
    let (wire, posts) = std::sync::mpsc::channel();
    let (port, server) = fixture(move |s| {
        s.login();
        s.rpc("attach_session").ok(json!({"event":attached(), "execution_environments":[
            {"kind":"device", "name":"xps14", "state":"idle"}
        ]}));
        s.rpc("get_runtime_info").event(runtime());
        for _ in 0..3 {
            let rpc = s.expect("/v1/mobile/cloud");
            let event = match rpc.body["req"].as_str().unwrap() {
                "get_history" => history(SID, "previous"),
                "list_models" => json!({"ev":"models", "session_id":SID, "models":["claude"]}),
                "list_sessions" => json!({"ev":"sessions", "sessions":[]}),
                _ => panic!("unexpected metadata"),
            };
            // Unrelated metadata is not an authority for the attached chat.
            rpc.ok(json!({"event":event, "execution_environments":[]}));
        }
        let mut post = s.expect("/v1/mobile/turn");
        let id = post.headers["x-jcode-turn-id"].clone();
        let path = format!("/v1/sessions/{SID}/turns/{id}/result");
        post.stream();
        wire.send(post).unwrap();
        s.expect(&path).respond(
            202,
            json!({"execution_environments":[
                {"kind":"sandbox", "name":"Sandbox 1", "state":"idle"},
                {"kind":"device", "name":"xps14", "state":"busy"}
            ]}),
        );
        s.expect(&path).ok(json!({"session_id":SID, "turn_id":id, "response":"done",
            "execution_environments":[{"kind":"device", "name":"xps14", "state":"offline"}]}));
        let mut post = s.expect("/v1/mobile/turn");
        post.stream();
        post.end("200 OK", json!({"session_id":SID,"response":"ok","execution_environments":[]}).to_string());
    });
    let (conn, rx) = Connection::start_with_channel(config(port), Some(SID.into()));
    let mut state = SessionState::default();
    let mut initial = 0;
    while initial < 3 {
        let output = rx.recv_timeout(WAIT).unwrap();
        if matches!(output, ConnectionOutput::Event(E::History { .. } | E::Models { .. } | E::Sessions { .. }))
        {
            initial += 1;
        }
        state.apply(output);
    }
    assert_eq!(state.execution_environments, Some(vec![row(Device, "xps14", Idle)]));
    let next_status = |state: &mut SessionState| loop {
        let output = rx.recv_timeout(WAIT).unwrap();
        let update = matches!(output, ConnectionOutput::ExecutionEnvironments { .. });
        state.apply(output);
        if update {
            break;
        }
    };
    conn.send(|id| Request::Message { id, content: "work".into() });
    let mut post = posts.recv_timeout(WAIT).unwrap();
    // No event or token count to wake the SDK subscriber.
    post.sse(json!({"type":"progress", "seq":3, "execution_machine":"", "execution_environments":[
        {"kind":"sandbox", "name":"Sandbox 1", "state":"busy"}
    ]}));
    next_status(&mut state);
    assert_eq!(state.execution_environments, Some(vec![row(Sandbox, "Sandbox 1", Busy)]));
    assert!(state.sandbox_active());
    // A stale list and a newer legacy selection cannot erase a verified report.
    post.sse(json!({"type":"progress", "seq":2, "execution_environments":[], "output_tokens":2}));
    post.sse(json!({"type":"progress", "seq":4, "execution_machine":"sandbox", "execution_environments":"bad", "events":[
        {"kind":"text", "text":"{\"execution_environments\":[]}"},
        {"kind":"tool_done", "id":"x", "output":"Sandbox 7"}
    ]}));
    post.sse(json!({"type":"progress", "input_tokens":3}));
    while state.token_input != 3 {
        let output = rx.recv_timeout(WAIT).unwrap();
        assert!(!matches!(&output, ConnectionOutput::Event(E::RuntimeCommandResult { data, .. })
            if data.get("mobile_sandbox_active").is_some()));
        state.apply(output);
    }
    assert_eq!(state.execution_environments, Some(vec![row(Sandbox, "Sandbox 1", Busy)]));
    drop(post); // Recover without resubmitting.
    next_status(&mut state);
    assert_eq!(
        state.execution_environments,
        Some(vec![row(Sandbox, "Sandbox 1", Idle), row(Device, "xps14", Busy)])
    );
    next_status(&mut state);
    assert_eq!(state.execution_environments, Some(vec![row(Device, "xps14", Offline)]));
    assert!(!state.sandbox_active());
    while state.is_processing {
        state.apply(rx.recv_timeout(WAIT).unwrap());
    }
    conn.send(|id| Request::Message { id, content: "again".into() });
    next_status(&mut state);
    assert_eq!(state.execution_environments, Some(vec![]));
    conn.stop();
    server.join().unwrap();
}

#[test]
fn reattach_joins_the_current_turn_but_rejects_another_turns_result() {
    let (wire, replies) = std::sync::mpsc::channel();
    let (port, server) = fixture(move |s| {
        s.login();
        s.rpc("create_session").ok(json!({"event":attached(), "execution_environments":[
            {"kind":"device", "name":"xps14", "state":"idle"}
        ]}));
        s.rpc("attach_session").ok(json!({"event":attached(), "active_turn_id":"joined",
            "execution_environments":[{"kind":"sandbox", "name":"Sandbox 2", "state":"busy"}]}));
        wire.send(s.expect(&format!("/v1/sessions/{SID}/turns/joined/result"))).unwrap();
        let mut another = attached();
        another["session"]["session_id"] = json!(OTHER);
        s.rpc("attach_session").event(another);
    });
    let (client, lease) = local(port).connect(&account(), &|_| {}, &|| false).unwrap();
    let events = client.events(Some(SID));
    assert_eq!(client.create_session(None).unwrap().session_id, SID);
    assert!(lease.take_environments(OTHER).is_none());
    assert_eq!(
        lease.take_environments(SID),
        Some(ConnectionOutput::ExecutionEnvironments {
            session_id: SID.into(),
            environments: vec![row(Device, "xps14", Idle)],
        })
    );
    assert!(lease.take_environments(SID).is_none());
    assert_eq!(client.attach_session(SID).unwrap().status, "running");
    let mut state = SessionState::default();
    state.session_id = Some(SID.into());
    state.phase = ConnectionPhase::Connected;
    state.apply(lease.take_environments(SID).unwrap());
    assert_eq!(state.execution_environments, Some(vec![row(Sandbox, "Sandbox 2", Busy)]));
    replies.recv_timeout(WAIT).unwrap().ok(json!({"session_id":SID, "turn_id":"other", "response":"wrong",
        "execution_environments":[{"kind":"device", "name":"foreign", "state":"busy"}]}));
    let error = next(&events);
    assert!(matches!(&error, E::Error { message, .. } if message == INVALID));
    state.apply(ConnectionOutput::Event(error));
    done(&events);
    assert!(lease.take_environments(SID).is_none());
    assert_eq!(state.execution_environments, Some(vec![row(Sandbox, "Sandbox 2", Idle)]));
    assert_eq!(client.attach_session(OTHER).unwrap().session_id, OTHER);
    assert!(lease.take_environments(OTHER).is_none());
    server.join().unwrap();
}
