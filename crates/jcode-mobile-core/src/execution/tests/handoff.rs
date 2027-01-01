//! Real SDK and TCP. Only the expected initial POST may submit the message.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

const CAP: &str = "handoff.mobile.v1";
const FIRST: &str = "11111111-1111-4111-8111-aaaaaaaaaaaa";
const SECOND: &str = "22222222-2222-4222-8222-bbbbbbbbbbbb";

fn login(s: &Server, capability: &str) {
    let mut capabilities = REQUIRED.to_vec();
    capabilities.extend([capability, "sandbox.github.v1"]);
    s.expect("/health").ok(json!({"ok":true, "capabilities":capabilities}));
    s.auth("anthropic").ok(grant("anthropic"));
    s.attach(None);
}

fn initial(s: &Server) -> Http {
    let post = s.read_request(false, true);
    assert_eq!(post.path, "/v1/mobile/turn");
    assert_eq!(post.headers["x-jcode-tenant-grant"], "grant-anthropic");
    assert_eq!(post.headers["content-type"], "application/json; charset=utf-8");
    post
}

fn resumed(s: &Server, original: &Http, token: &str) -> Http {
    let post = s.read_request(false, true);
    assert_eq!(post.path, "/v1/mobile/resume");
    let mut expected = original.headers.clone();
    expected.insert("x-jcode-resume".into(), token.into());
    assert_eq!(post.headers, expected);
    assert_eq!(post.bytes, original.bytes);
    post
}

fn receipt(token: &str) -> String {
    json!({"mobile_handoff":token}).to_string()
}

fn recover(s: &Server, id: &str) {
    s.expect(&format!("/v1/sessions/{SID}/turns/{id}/result"))
        .ok(json!({"session_id":SID, "turn_id":id, "response":"recovered"}));
}

fn text(events: &EventStream, expected: &str) {
    assert!(matches!(next(events), E::TextDelta { text, .. } if text == expected));
}

fn complete(events: &EventStream, tail: &str) {
    text(events, tail);
    assert!(matches!(next(events), E::TextDone { .. }));
    done(events);
}

#[test]
fn runtime_hints_only_change_the_live_cloud_activity_detail() {
    use crate::{LocalIntent, SessionState};
    use ConnectionOutput::Event;
    let (port, server) = fixture(|s| {
        login(&s, CAP);
        let mut original = initial(&s);
        original.stream();
        let current =
            json!({"revision":"abcdef123", "semver":"1.11.439", "min_protocol":1, "protocol":2, "checkpoint":1});
        let target = json!({"revision":"123abcdef", "semver":"1.12.2", "min_protocol":2, "protocol":2, "checkpoint":1,
            "handoffs":[CAP, PRIVATE], "execution_machine":"sandbox"});
        let mut snapshot = json!({"current":current, "target":target, "stage":"waiting_for_tasks",
            "mobile_handoff":SECOND, "message":PRIVATE, "url":"https://invalid.example/download"});
        original.sse(json!({"type":"progress", "seq":8, "runtime":snapshot}));
        original.sse(json!({"type":"progress", "seq":9, "runtime":snapshot}));
        snapshot["stage"] = json!("moving");
        original.sse(json!({"type":"progress", "seq":7, "runtime":snapshot}));
        original.sse(json!({"type":"progress", "seq":10, "runtime":snapshot}));
        snapshot["stage"] = json!(PRIVATE);
        original.sse(json!({"type":"progress", "seq":11, "runtime":snapshot}));
        original.sse(json!({"type":"progress", "seq":12, "runtime":{"current":false}, "text":"keep"}));
        original.end("200 OK", receipt(FIRST));
        let mut resume = resumed(&s, &original, FIRST);
        resume.stream();
        resume.sse(json!({"type":"progress", "seq":1, "runtime":{"current":target, "stage":"running"}}));
        resume.end("200 OK", json!({"session_id":SID, "response":"keep going"}).to_string());
    });
    let client = sdk(port);
    let events = client.events(Some(SID));
    let mut state = SessionState::default();
    state.apply(Event(E::HelloOk {
        version: 1,
        server: "direct".into(),
        capabilities: vec!["mobile.cloud.v1".into()],
    }));
    state.apply(Event(E::Attached { session: client.attach_session(SID).unwrap() }));
    state.apply(ConnectionOutput::Phase(ConnectionPhase::Connected));
    state.apply(ConnectionOutput::ExecutionEnvironments { session_id: SID.into(), environments: vec![] });
    state.apply_intent(LocalIntent::UserSentMessage("hello".into()));
    client.send_message(SID, "hello", vec![], None).unwrap();
    let accepted = next(&events);
    assert!(matches!(accepted, E::MessageAccepted { .. }));
    state.apply(Event(accepted));
    let detail = |state: &mut SessionState, expected: Option<&str>| {
        let event = next(&events);
        assert_eq!(
            event,
            E::RuntimeCommandResult {
                session_id: SID.into(),
                command: jcode_sdk::RuntimeCommand::Info,
                message: Default::default(),
                data: json!({"mobile_runtime_detail":expected}),
            }
        );
        let mut wanted = state.clone();
        wanted.status_detail = expected.map(str::to_owned);
        state.apply(Event(event));
        assert_eq!(*state, wanted, "runtime hints must never act as execution evidence or change content");
    };
    detail(&mut state, Some("Waiting for tasks · 1.11.439 (abcdef1) → 1.12.2 (123abcd) · protocol ≥2"));
    detail(&mut state, Some("Moving turn · 1.11.439 (abcdef1) → 1.12.2 (123abcd) · protocol ≥2"));
    state.apply(Event(next(&events)));
    assert_eq!(state.transcript.last().unwrap().text, "keep");
    detail(&mut state, None);
    detail(&mut state, Some("Cloud 1.12.2 (123abcd) · protocol ≥2"));
    for _ in 0..3 {
        state.apply(Event(next(&events)));
    }
    assert_eq!(state.transcript.len(), 2);
    assert_eq!(state.transcript.last().unwrap().text, "keep going");
    assert!(state.status_detail.is_none() && !state.is_processing);
    server.join().unwrap();
}

#[test]
fn fresh_receipts_resume_identical_image_request_without_repreparing_or_reaccepting() {
    const CONTENT: &str = "first line\n\"café\" 🐝";
    let images = vec![("image/png".to_string(), "AQID".to_string())];
    let request = A::SendMessage {
        session_id: SID.into(),
        content: CONTENT.into(),
        images: images.clone(),
        system_reminder: None,
        no_reply: false,
    };
    let (port, server) = fixture(move |s| {
        login(&s, CAP);
        let mut original = initial(&s);
        assert_eq!(original.bytes, serde_json::to_vec_pretty(&request).unwrap());
        original.stream();
        original.sse(json!({"type":"progress", "seq":99, "execution_machine":"sandbox", "text":"first "}));
        // A selection for a later turn must not change this submission's grant.
        s.rpc("set_model").ok(json!({"event":{"ev":"ok"}, "provider":"openai"}));
        original.end("200 OK", receipt(FIRST));
        let mut second = resumed(&s, &original, FIRST);
        second.stream();
        second.sse(json!({"type":"progress", "seq":1, "execution_machine":null,
            "events":[{"kind":"text", "text":"second "}]}));
        let end = json!({"type":"end", "status":"200 OK", "body":receipt(SECOND)});
        write!(second.socket, "data: {end}\r\n\r\n").unwrap();
        let mut third = resumed(&s, &original, SECOND);
        third.stream();
        third.sse(json!({"type":"progress", "seq":1, "execution_machine":"sandbox", "text":"third"}));
        third.end("200 OK", json!({"session_id":SID, "response":"first second third!"}).to_string());
    });
    let mut gateway = local(port);
    let reads = Arc::new(AtomicUsize::new(0));
    let count = reads.clone();
    gateway.test_github = Some(Box::new(move |_| {
        assert_eq!(count.fetch_add(1, Ordering::SeqCst), 0, "login re-read during resume");
        None
    }));
    let (client, lease) = gateway.connect(&account(), &|_| {}, &|| false).unwrap();
    let events = client.events(Some(SID));
    client.attach_session(SID).unwrap();
    client.send_message(SID, CONTENT, images, None).unwrap();
    assert!(matches!(next(&events), E::MessageAccepted { .. }));
    assert_eq!(next(&events), sandbox_event(true));
    text(&events, "first ");
    assert!(lease.has_handoff());
    client.set_model(SID, "openai:gpt").unwrap();
    assert_eq!(next(&events), sandbox_event(false));
    text(&events, "second ");
    assert_eq!(next(&events), sandbox_event(true));
    text(&events, "third");
    complete(&events, "!");
    assert!(!lease.has_handoff());
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    server.join().unwrap();
}

#[test]
fn lost_resume_and_repeated_or_cyclic_receipts_only_read_the_original_result() {
    let cases = ["lost", "proxy", "duplicate", "cycle"];
    let (port, server) =
        fixture(move |s| {
            login(&s, CAP);
            for case in cases {
                let mut original = initial(&s);
                let id = original.headers["x-jcode-turn-id"].clone();
                original.stream();
                original.sse(json!({"type":"progress", "events":[{"kind":"text", "text":"re"}]}));
                original.end("200 OK", receipt(FIRST));
                let mut resume = resumed(&s, &original, FIRST);
                match case {
                    "lost" => {
                        drop(resume);
                        // A 202 is a snapshot of this leg only, not a resume receipt.
                        s.expect(&format!("/v1/sessions/{SID}/turns/{id}/result")).respond(202,
                        json!({"events":[{"kind":"text", "text":"cov"}], "mobile_handoff":SECOND, "runtime":PRIVATE}));
                    }
                    "proxy" => resume.respond(502, json!({"mobile_handoff":SECOND})),
                    _ => {
                        resume.stream();
                        if case == "cycle" {
                            resume.end("200 OK", receipt(SECOND));
                            resume = resumed(&s, &original, SECOND);
                            resume.stream();
                        }
                        resume.end("200 OK", receipt(FIRST));
                    }
                }
                recover(&s, &id);
            }
        });
    let (client, lease) = local(port).connect(&account(), &|_| {}, &|| false).unwrap();
    let events = client.events(Some(SID));
    client.attach_session(SID).unwrap();
    for case in cases {
        client.send_message(SID, case, vec![], None).unwrap();
        assert!(matches!(next(&events), E::MessageAccepted { .. }));
        text(&events, "re");
        if case == "lost" {
            text(&events, "cov");
            assert!(!lease.has_handoff(), "recovery must not retain the request");
        }
        complete(&events, if case == "lost" { "ered" } else { "covered" });
    }
    server.join().unwrap();
}

#[test]
fn incomplete_multiline_or_noncanonical_receipts_cannot_authorize_a_post() {
    let frame = |body: String| format!("data: {}", json!({"type":"end", "status":"200 OK", "body":body}));
    let valid = frame(receipt(FIRST));
    let mut cases = vec![
        valid.clone(),
        format!("{valid}\n"),
        format!("{valid}\r\n\r"),
        format!("{valid}\ndata: more\n\n"),
        format!("event: other\n{valid}\n\n"),
        format!("data: {{\"type\":\"progress\"}}\n{valid}\n\n"),
    ];
    for body in [
        receipt("not-a-uuid"),
        receipt(&FIRST.to_uppercase()),
        receipt(&FIRST.replace('-', "")),
        receipt(&format!("{FIRST}\r\nextra")),
        format!("{} ", receipt(FIRST)),
        json!({"mobile_handoff":FIRST, "extra":true}).to_string(),
        format!(r#"{{"mobile_handoff":"{FIRST}","mobile_handoff":"{SECOND}"}}"#),
    ] {
        cases.push(format!("{}\n\n", frame(body)));
    }
    let count = cases.len();
    let (port, server) = fixture(move |s| {
        login(&s, CAP);
        for wire in cases {
            let mut post = initial(&s);
            post.stream();
            post.socket.write_all(wire.as_bytes()).unwrap();
            drop(post.socket);
            recover(&s, &post.headers["x-jcode-turn-id"]);
        }
    });
    let client = sdk(port);
    let events = client.events(Some(SID));
    client.attach_session(SID).unwrap();
    for _ in 0..count {
        client.send_message(SID, "once", vec![], None).unwrap();
        assert!(matches!(next(&events), E::MessageAccepted { .. }));
        complete(&events, "recovered");
    }
    server.join().unwrap();
}

#[test]
fn only_exact_support_and_plain_messages_can_migrate() {
    for (cap, linked, content, mime) in [
        ("handoff.mobile.v10", false, "text", None),
        ("HANDOFF.MOBILE.V1", false, "text", None),
        (CAP, true, "linked", None),
        (CAP, false, "<transcription>voice</transcription>", None),
        (CAP, false, "audio", Some("audio/wav")),
        (CAP, false, "video", Some("video/mp4")),
    ] {
        let (port, server) = fixture(move |s| {
            login(&s, cap);
            let mut post = s.next_request(linked);
            assert_eq!(post.path, "/v1/mobile/turn");
            post.stream();
            post.end("200 OK", receipt(FIRST));
            recover(&s, &post.headers["x-jcode-turn-id"]);
        });
        let mut gateway = local(port);
        gateway.test_github = Some(Box::new(move |_| linked.then(synthetic_github)));
        let (client, _) = gateway.connect(&account(), &|_| {}, &|| false).unwrap();
        let events = client.events(Some(SID));
        client.attach_session(SID).unwrap();
        let media = mime.map(|kind| (kind.into(), "AQID".into())).into_iter().collect();
        client.send_message(SID, content, media, None).unwrap();
        assert!(matches!(next(&events), E::MessageAccepted { .. }));
        complete(&events, "recovered");
        server.join().unwrap();
    }
}

#[test]
fn cancelled_and_non_success_legs_cannot_authorize_a_resume() {
    let (ready, reached) = std::sync::mpsc::channel();
    let (cancelled, wait) = std::sync::mpsc::channel();
    let (port, server) = fixture(move |s| {
        login(&s, CAP);
        for pending_headers in [false, true] {
            let mut post = initial(&s);
            let path = format!("/v1/sessions/{SID}/turns/{}", post.headers["x-jcode-turn-id"]);
            post.stream();
            if pending_headers {
                post.end("200 OK", receipt(FIRST));
                post = resumed(&s, &post, FIRST);
            }
            ready.send(()).unwrap();
            s.expect(&format!("{path}/cancel")).respond(202, json!({"cancelled":true}));
            wait.recv_timeout(WAIT).unwrap();
            if pending_headers {
                post.stream();
            }
            post.end("200 OK", receipt(SECOND));
            s.expect(&format!("{path}/result")).respond(404, json!({}));
        }
        let mut post = initial(&s);
        post.stream();
        post.end("200", receipt(SECOND));
        s.rpc("get_history").event(history(SID, "unchanged"));
    });
    let (client, lease) = local(port).connect(&account(), &|_| {}, &|| false).unwrap();
    let events = client.events(Some(SID));
    client.attach_session(SID).unwrap();
    for _ in 0..2 {
        client.send_message(SID, "stop", vec![], None).unwrap();
        assert!(matches!(next(&events), E::MessageAccepted { .. }));
        reached.recv_timeout(WAIT).unwrap();
        assert!(lease.has_handoff());
        client.cancel(SID).unwrap();
        assert!(!lease.has_handoff(), "Stop releases the frozen request before SSE closes");
        cancelled.send(()).unwrap();
        assert!(matches!(next(&events), E::TurnStopped { reason: TurnStopReason::Interrupted, .. }));
        done(&events);
    }
    client.send_message(SID, "new", vec![], None).unwrap();
    assert!(matches!(next(&events), E::MessageAccepted { .. }));
    assert!(matches!(next(&events), E::Error { message, .. } if !message.contains(SECOND)));
    done(&events);
    assert_eq!(client.get_history(SID).unwrap()[0].content, "unchanged");
    server.join().unwrap();
}

#[test]
fn upgrade_required_is_static_terminal_guidance_on_either_post() {
    let (port, server) = fixture(|s| {
        login(&s, CAP);
        for resume in [false, true] {
            let mut post = initial(&s);
            if resume {
                post.stream();
                post.end("200 OK", receipt(FIRST));
                post = resumed(&s, &post, FIRST);
            }
            post.respond(426, json!({"message":PRIVATE, "url":"https://invalid.example/download"}));
        }
        s.rpc("get_history").event(history(SID, "unchanged"));
    });
    let (client, lease) = local(port).connect(&account(), &|_| {}, &|| false).unwrap();
    let events = client.events(Some(SID));
    client.attach_session(SID).unwrap();
    for resume in [false, true] {
        client.send_message(SID, "once", vec![], None).unwrap();
        if resume {
            assert!(matches!(next(&events), E::MessageAccepted { .. }));
        }
        assert!(matches!(next(&events), E::Error { message, .. }
            if message.contains("Update Jcode Mobile") && message.contains("TestFlight")
                && message.contains("reconnect") && !message.contains(PRIVATE) && !message.contains("https:")));
        done(&events);
        assert!(!lease.has_handoff());
    }
    assert_eq!(client.get_history(SID).unwrap()[0].content, "unchanged");
    server.join().unwrap();
}
