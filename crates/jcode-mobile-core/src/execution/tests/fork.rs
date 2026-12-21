//! The source is OTHER. Only the new child SID may reach the app.
use super::*;

fn fork_config(port: u16) -> Config {
    let mut cfg = config(port);
    cfg.fork_from = Some(OTHER.into());
    cfg.max_reconnect_attempts = Some(1);
    cfg.base_backoff = Duration::from_millis(5);
    cfg
}

fn fork_request(s: &Server) -> Http {
    s.login();
    let source = s.rpc("attach_session");
    assert_eq!(source.body["session_id"], OTHER);
    // Reading this source turn's result would be an unplanned gateway route.
    source.ok(json!({"event":{"ev":"attached","session":{"session_id":OTHER,"status":"running"}},
        "provider":"openai", "active_turn_id":"source-turn"}));
    let fork = s.rpc("fork_session");
    assert_eq!(fork.body["session_id"], OTHER);
    fork
}

fn concurrent_reads(s: &Server, first: &str, second: &str) -> (Http, Http) {
    // Neither response is released until both requests have reached the
    // gateway, so a serial implementation fails without a timing threshold.
    let a = s.expect("/v1/mobile/cloud");
    let b = s.expect("/v1/mobile/cloud");
    for request in [&a, &b] {
        assert_eq!(request.headers["x-jcode-tenant-grant"], "grant-anthropic");
        if request.body["req"] != "list_sessions" {
            assert_eq!(request.body["session_id"], SID);
        }
    }
    let (a, b) = if a.body["req"] == first { (a, b) } else { (b, a) };
    assert_eq!(a.body["req"], first);
    assert_eq!(b.body["req"], second);
    (a, b)
}

fn fork_reads(s: &Server) -> (Http, Http) {
    fork_request(s).event(json!({"ev":"session_forked","session":{"session_id":SID,"status":"idle"}}));
    s.attach(None);
    concurrent_reads(s, "get_runtime_info", "get_history")
}

fn remaining_metadata(s: &Server) {
    let (models, sessions) = concurrent_reads(s, "list_models", "list_sessions");
    models.event(json!({"ev":"models", "session_id":SID, "models":[]}));
    sessions.event(json!({"ev":"sessions", "sessions":[]}));
}

#[test]
fn overlapping_history_is_published_once_only_after_child_runtime_validation() {
    for invalid in [None, Some(("provider", "local")), Some(("session_id", OTHER))] {
        let (port, server) = fixture(move |s| {
            let (check, snapshot) = fork_reads(&s);
            snapshot.event(history(SID, "inherited"));
            let mut info = runtime();
            if let Some((key, value)) = invalid {
                info[key] = json!(value);
                check.event(info);
                return;
            }
            check.event(info);
            remaining_metadata(&s);
        });
        let (connection, rx) = Connection::start_with_channel(fork_config(port), None);
        if invalid.is_some() {
            connection.send(|id| Request::Message { id, content: "must not dispatch".into() });
        }
        let (mut verified, mut attached, mut connected) = (false, false, false);
        let (mut inherited, mut models, mut sessions) = (false, false, false);
        loop {
            match rx.recv_timeout(WAIT).unwrap() {
                ConnectionOutput::Phase(ConnectionPhase::Failed { reason }) => {
                    assert!(invalid.is_some() && reason.contains("No mobile prompt was sent"));
                    break;
                }
                ConnectionOutput::Event(E::RuntimeInfo { session_id, provider, .. }) => {
                    assert!(invalid.is_none() && session_id == SID && provider.as_deref() == Some("serverless"));
                    verified = true;
                }
                ConnectionOutput::Event(E::Attached { session }) => {
                    assert!(verified && session.session_id == SID && session.status == "idle");
                    attached = true;
                }
                ConnectionOutput::Phase(ConnectionPhase::Connected) => {
                    assert!(attached);
                    connected = true;
                }
                ConnectionOutput::ServingRoute { session_id, route } => {
                    assert!(verified && connected && session_id == SID);
                    assert_ne!(route.provider, Some("openai"), "inherited the fork source's provider");
                    assert!(route.session_api_cost.is_none());
                }
                ConnectionOutput::Event(E::History { session_id, messages, .. }) => {
                    assert!(connected && !inherited && session_id == SID);
                    assert_eq!(messages[0].content, "inherited");
                    inherited = true;
                }
                ConnectionOutput::Event(E::Models { .. }) => models = true,
                ConnectionOutput::Event(E::Sessions { .. }) => sessions = true,
                ConnectionOutput::Event(E::HelloOk { .. })
                | ConnectionOutput::Phase(ConnectionPhase::Connecting | ConnectionPhase::Provisioning { .. }) => {}
                other => panic!("unexpected fork output: {other:?}"),
            }
            if inherited && models && sessions {
                break;
            }
        }
        connection.stop();
        server.join().unwrap();
    }
}

#[test]
fn withheld_history_does_not_block_the_verified_child_or_rewind_a_turn() {
    let (port, server) = fixture(|s| {
        let (check, snapshot) = fork_reads(&s);
        check.event(runtime());
        remaining_metadata(&s);
        // A later route change must take effect before the next turn.
        s.rpc("set_model").event(json!({"ev":"ok"}));
        s.rpc("get_runtime_info").ok(json!({"event":runtime(), "provider":"openai"}));
        s.auth("openai").ok(grant("openai"));
        let mut post = s.expect("/v1/mobile/turn");
        assert_eq!(post.headers["x-jcode-tenant-grant"], "grant-openai");
        post.stream();
        snapshot.event(history(SID, "stale"));
        post.end("200 OK", json!({"session_id":SID, "response":"fresh"}).to_string());
    });
    let (connection, rx) = Connection::start_with_channel(fork_config(port), None);
    let mut metadata = 0;
    let mut fresh = false;
    loop {
        match rx.recv_timeout(WAIT).unwrap() {
            ConnectionOutput::Event(E::Sessions { .. } | E::Models { .. }) => {
                metadata += 1;
                if metadata == 2 {
                    connection.send(|id| Request::SetModel { id, model: "openai:gpt".into() });
                    connection.send(|id| Request::Message { id, content: "continue".into() });
                }
            }
            ConnectionOutput::Event(E::TextDelta { session_id, text, .. }) => {
                fresh = session_id == SID && text == "fresh"
            }
            ConnectionOutput::Event(E::TurnDone { .. }) => break,
            ConnectionOutput::Event(E::History { .. } | E::Error { .. })
            | ConnectionOutput::Phase(ConnectionPhase::Failed { .. }) => panic!("fork rewound or failed"),
            _ => {}
        }
    }
    assert!(fresh);
    connection.stop();
    server.join().unwrap();
}

#[test]
fn lost_or_same_id_fork_reply_is_terminal_without_another_fork() {
    for reply in [None, Some(OTHER), Some("session_old_vm")] {
        let (port, server) = fixture(move |s| {
            let fork = fork_request(&s);
            if let Some(id) = reply {
                fork.event(json!({"ev":"session_forked","session":{"session_id":id,"status":"idle"}}));
            }
        });
        let (_connection, rx) = Connection::start_with_channel(fork_config(port), None);
        loop {
            match rx.recv_timeout(WAIT).unwrap() {
                ConnectionOutput::Phase(ConnectionPhase::Failed { reason }) => {
                    assert!(reason.contains("Could not fork session"));
                    break;
                }
                ConnectionOutput::Phase(ConnectionPhase::Connecting | ConnectionPhase::Provisioning { .. }) => {}
                other => panic!("ambiguous fork retried or published: {other:?}"),
            }
        }
        server.join().unwrap();
    }
}

#[test]
fn lost_child_attach_retries_only_the_child_as_an_ordinary_resume() {
    let (port, server) = fixture(|s| {
        fork_request(&s).event(json!({"ev":"session_forked","session":{"session_id":SID,"status":"idle"}}));
        let child = s.rpc("attach_session");
        assert_eq!(child.body["session_id"], SID);
        drop(child);
        s.login();
        s.attach(None);
        let mut wrong = runtime();
        wrong["provider"] = json!("local");
        s.rpc("get_runtime_info").event(wrong);
    });
    let (_connection, rx) = Connection::start_with_channel(fork_config(port), None);
    let mut retried = false;
    loop {
        match rx.recv_timeout(WAIT).unwrap() {
            ConnectionOutput::Phase(ConnectionPhase::Reconnecting { attempt: 1 }) => retried = true,
            ConnectionOutput::Phase(ConnectionPhase::Failed { reason }) => {
                assert!(retried && reason.contains("No mobile prompt was sent"));
                break;
            }
            ConnectionOutput::Phase(ConnectionPhase::Connecting | ConnectionPhase::Provisioning { .. }) => {}
            other => panic!("unverified child published: {other:?}"),
        }
    }
    server.join().unwrap();
}
