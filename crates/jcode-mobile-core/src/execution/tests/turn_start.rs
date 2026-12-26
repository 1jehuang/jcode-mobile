use super::*;

const START: u64 = 1_700_000_000_000;

#[test]
fn pump_emits_remote_start_after_connected_running_attachment_or_history_join() {
    for (attached_turn, attach_ms) in [(true, json!(START)), (true, json!("bad")), (false, json!(START + 1))] {
        let (tx, held) = std::sync::mpsc::channel();
        let (port, server) = fixture(move |s| {
            s.login();
            let history_ms = if attach_ms == json!(START) { START + 1 } else { START };
            s.rpc("attach_session").ok(json!({"event":attached(),
                "active_turn_id":attached_turn.then_some("remote"), "active_turn_started_at_ms":attach_ms}));
            // Result polling may race validation and all three startup reads.
            for _ in 0..5 {
                let rpc = s.next();
                if rpc.path.ends_with("/result") {
                    tx.send(rpc).unwrap();
                    continue;
                }
                match rpc.body["req"].as_str().unwrap() {
                    "get_runtime_info" => rpc.event(runtime()),
                    "get_history" => rpc.ok(json!({"event":history(SID, "initial"), "active_turn_id":"remote",
                        "active_turn_started_at_ms":history_ms})),
                    "list_models" => rpc.event(json!({"ev":"models", "session_id":SID, "models":["claude"]})),
                    "list_sessions" => rpc.event(json!({"ev":"sessions", "sessions":[]})),
                    _ => panic!("unexpected request"),
                }
            }
        });
        let (_conn, rx) = Connection::start_with_channel(config(port), Some(SID.into()));
        let mut connected = false;
        let mut running = false;
        loop {
            match rx.recv_timeout(WAIT).unwrap() {
                ConnectionOutput::Phase(ConnectionPhase::Connected) => connected = true,
                ConnectionOutput::Event(E::Attached { session }) => running = session.status == "running",
                ConnectionOutput::Event(E::SessionStatus { status, .. }) => {
                    assert!(!attached_turn);
                    running = status == "running";
                }
                ConnectionOutput::ActiveTurnStarted { session_id, started_at_ms } => {
                    assert!(connected && running);
                    assert_eq!((session_id.as_str(), started_at_ms), (SID, START));
                    break;
                }
                _ => {}
            }
        }
        let result = held.recv_timeout(WAIT).unwrap();
        assert_eq!(result.path, format!("/v1/sessions/{SID}/turns/remote/result"));
        server.join().unwrap();
    }
}

#[test]
fn pending_start_does_not_follow_cancel_or_session_switch() {
    for cancel in [true, false] {
        let (tx, held) = std::sync::mpsc::channel();
        let (port, server) = fixture(move |s| {
            s.login();
            s.rpc("attach_session").ok(json!({"event":attached(), "active_turn_id":"remote",
                "active_turn_started_at_ms":START}));
            tx.send(s.expect(&format!("/v1/sessions/{SID}/turns/remote/result"))).unwrap();
            if cancel {
                s.expect(&format!("/v1/sessions/{SID}/turns/remote/cancel")).respond(202, json!({"cancelled":true}));
            } else {
                let mut another = attached();
                another["session"]["session_id"] = json!(OTHER);
                s.rpc("attach_session").event(another);
            }
        });
        let (client, lease) = local(port).connect(&account(), &|_| {}, &|| false).unwrap();
        client.attach_session(SID).unwrap();
        let _result = held.recv_timeout(WAIT).unwrap();
        if cancel {
            client.cancel(SID).unwrap();
        } else {
            client.attach_session(OTHER).unwrap();
        }
        assert!(lease.take_turn_start(SID).is_none());
        assert!(lease.take_turn_start(OTHER).is_none());
        server.join().unwrap();
    }
}

#[test]
fn history_clock_only_fills_matching_remote_turn_once() {
    let (tx, held) = std::sync::mpsc::channel();
    let (port, server) = fixture(move |s| {
        s.login();
        s.attach(Some("remote"));
        tx.send(s.expect(&format!("/v1/sessions/{SID}/turns/remote/result"))).unwrap();
        for id in ["other", "remote", "remote"] {
            s.rpc("get_history").ok(json!({"event":history(SID, "initial"), "active_turn_id":id,
                "active_turn_started_at_ms":START}));
        }
        let mut post = s.expect("/v1/mobile/turn");
        post.stream();
        s.rpc("get_history").ok(json!({"event":history(SID, "initial"),
            "active_turn_id":post.headers["x-jcode-turn-id"], "active_turn_started_at_ms":START}));
        tx.send(post).unwrap();
    });
    let (client, lease) = local(port).connect(&account(), &|_| {}, &|| false).unwrap();
    let events = client.events(Some(SID));
    client.attach_session(SID).unwrap();
    let result = held.recv_timeout(WAIT).unwrap();
    client.get_history(SID).unwrap();
    assert!(lease.take_turn_start(SID).is_none());
    client.get_history(SID).unwrap();
    assert!(lease.take_turn_start(OTHER).is_none());
    assert_eq!(lease.take_turn_start(SID), Some(ConnectionOutput::ActiveTurnStarted {
        session_id: SID.into(), started_at_ms: START,
    }));
    client.get_history(SID).unwrap();
    assert!(lease.take_turn_start(SID).is_none());
    result.ok(json!({"session_id":SID, "turn_id":"remote", "response":"done"}));
    assert!(matches!(next(&events), E::TextDelta { .. }));
    assert!(matches!(next(&events), E::TextDone { .. }));
    done(&events);
    client.send_message(SID, "local", vec![], None).unwrap();
    assert!(matches!(next(&events), E::MessageAccepted { .. }));
    client.get_history(SID).unwrap();
    assert!(lease.take_turn_start(SID).is_none());
    server.join().unwrap();
}
