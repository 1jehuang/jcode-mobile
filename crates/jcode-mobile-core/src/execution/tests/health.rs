use super::*;
use crate::session::LinkHealth::{Healthy, Interrupted, Slow};

#[test]
fn held_post_quiet_heartbeat_and_dropped_stream_use_wire_progress() {
    let (wire, requests) = std::sync::mpsc::channel();
    let (port, server) = fixture(move |s| {
        s.login();
        s.attach(None);
        let post = s.expect("/v1/mobile/turn");
        let path = format!("/v1/sessions/{SID}/turns/{}/result", post.headers["x-jcode-turn-id"]);
        wire.send(post).unwrap();
        for _ in 0..2 {
            wire.send(s.expect(&path)).unwrap();
        }
    });
    let (client, lease) = local(port).connect(&account(), &|_| {}, &|| false).unwrap();
    let events = client.events(Some(SID));
    client.attach_session(SID).unwrap();
    // Project the poll clock while the test holds the actual HTTP reads open.
    let after = |secs| lease.turn_health_at(Instant::now() + Duration::from_secs(secs));
    assert_eq!(after(60), Healthy);
    client.send_message(SID, "only once", vec![], None).unwrap();
    let mut post = requests.recv_timeout(WAIT).unwrap();
    let tid = post.headers["x-jcode-turn-id"].clone();
    assert_eq!(lease.turn_health(), Healthy);
    assert_eq!(after(6), Slow);

    // Headers alone admit the stream. No text, blank separator or SDK event
    // can explain the subsequent deadline update, just this one comment.
    write!(post.socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").unwrap();
    assert!(matches!(next(&events), E::MessageAccepted { .. }));
    assert_eq!(after(20), Healthy);
    let expiry = Instant::now() + Duration::from_secs(25);
    assert_eq!(lease.turn_health_at(expiry), Slow);
    thread::sleep(Duration::from_millis(2)); // Cross the deadline's millisecond resolution.
    writeln!(post.socket, ": keepalive").unwrap();
    let deadline = Instant::now() + WAIT;
    while lease.turn_health_at(expiry) != Healthy {
        assert!(Instant::now() < deadline, "heartbeat was not observed");
        thread::yield_now();
    }
    assert_eq!(after(26), Slow);

    drop(post);
    let lookup = requests.recv_timeout(WAIT).unwrap();
    assert_eq!(lease.turn_health(), Interrupted);
    assert_eq!(after(60), Interrupted);
    lookup.respond(202, json!({})); // No new transcript content.
    let result = requests.recv_timeout(WAIT).unwrap();
    assert_eq!(lease.turn_health(), Healthy);
    assert_eq!(after(6), Slow);
    result.ok(json!({"session_id":SID,"turn_id":tid,"response":""}));
    assert!(matches!(next(&events), E::TextDone { .. }));
    done(&events);
    assert_eq!(after(60), Healthy);
    server.join().unwrap();
}

#[test]
fn reattachment_is_not_transport_loss_and_replaces_an_interrupted_lookup() {
    let (wire, requests) = std::sync::mpsc::channel();
    let (port, server) = fixture(move |s| {
        s.login();
        for id in ["joined", "replacement"] {
            s.attach(Some(id));
            for _ in 0..2 {
                wire.send(s.expect(&format!("/v1/sessions/{SID}/turns/{id}/result"))).unwrap();
            }
        }
    });
    let (client, lease) = local(port).connect(&account(), &|_| {}, &|| false).unwrap();
    let events = client.events(Some(SID));
    let attach = || {
        assert_eq!(client.attach_session(SID).unwrap().status, "running");
        let lookup = requests.recv_timeout(WAIT).unwrap();
        assert_eq!(lease.turn_health(), Healthy);
        assert_eq!(lease.turn_health_at(Instant::now() + Duration::from_secs(6)), Slow);
        lookup
    };
    attach().respond(503, json!({"error":PRIVATE}));
    let retired = requests.recv_timeout(WAIT).unwrap();
    assert_eq!(lease.turn_health(), Interrupted);
    let current = attach();
    current.respond(202, json!({}));
    retired.respond(503, json!({"error":PRIVATE}));
    let result = requests.recv_timeout(WAIT).unwrap();
    assert_eq!(lease.turn_health(), Healthy);
    result.respond(404, json!({"error":PRIVATE}));
    assert!(matches!(next(&events), E::Error { .. }));
    done(&events);
    assert_eq!(lease.turn_health_at(Instant::now() + Duration::from_secs(60)), Healthy);
    server.join().unwrap();
}

#[test]
fn session_loop_reports_loss_and_quiet_recovery_before_turn_done() {
    let (release, observed) = std::sync::mpsc::channel();
    let (port, server) = fixture(move |s| {
        s.resume();
        let mut post = s.expect("/v1/mobile/turn");
        let tid = post.headers["x-jcode-turn-id"].clone();
        let path = format!("/v1/sessions/{SID}/turns/{tid}/result");
        post.stream();
        drop(post);
        // Neither the empty 202 nor completion can race ahead of the poll
        // that published the preceding change to the phone.
        let lookup = s.expect(&path);
        observed.recv_timeout(WAIT).unwrap();
        lookup.respond(202, json!({}));
        let result = s.expect(&path);
        observed.recv_timeout(WAIT).unwrap();
        result.ok(json!({"session_id":SID,"turn_id":tid,"response":"finished"}));
    });
    let (conn, rx) = Connection::start_with_channel(config(port), Some(SID.into()));
    let mut state = crate::SessionState::default();
    while state.transcript.is_empty() || state.session_list.is_empty() || state.available_models.is_empty() {
        state.apply(rx.recv_timeout(WAIT).unwrap());
    }
    conn.send(|id| Request::Message { id, content: "once".into() });
    let mut changes = Vec::new();
    loop {
        match rx.recv_timeout(WAIT).unwrap() {
            ConnectionOutput::LinkHealth(health) => {
                changes.push(health);
                release.send(()).unwrap();
            }
            ConnectionOutput::Event(E::TurnDone { .. }) => break,
            ConnectionOutput::Event(E::Error { .. }) | ConnectionOutput::Phase(
                ConnectionPhase::Failed { .. } | ConnectionPhase::Reconnecting { .. },
            ) => panic!("read-only recovery should keep the session connected"),
            _ => {}
        }
    }
    assert_eq!(changes, [Interrupted, Healthy]);
    conn.stop();
    server.join().unwrap();
}
