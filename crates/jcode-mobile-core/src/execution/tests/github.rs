//! Synthetic logins are injected into a single loopback Gateway, never the store.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

fn advertise(s: &Server, optional: &str) {
    let mut capabilities = REQUIRED.to_vec();
    capabilities.push(optional);
    s.expect("/health").ok(json!({"ok":true,"capabilities":capabilities}));
    s.auth("anthropic").ok(grant("anthropic"));
}

#[test]
fn prepared_support_survives_provider_switch_but_login_is_read_for_each_new_turn_only() {
    let (port, server) = fixture(|s| {
        s.expect("/v1/cloud/execution").ok(json!({"enabled":true}));
        advertise(&s, "sandbox.github.v1");
        s.attach(None);
        s.rpc("set_model").ok(json!({"event":{"ev":"ok"}, "provider":"openai"}));
        s.auth("openai").ok(grant("openai"));
        let mut linked = s.next_request(true);
        assert_eq!(linked.headers["x-jcode-tenant-grant"], "grant-openai");
        assert_eq!(linked.body["images"], json!([["image/png", "AQID"]]));
        let id = linked.headers["x-jcode-turn-id"].clone();
        linked.stream();
        let path = format!("/v1/sessions/{SID}/turns/{id}");
        s.expect(&format!("{path}/interleave")).respond(202, json!({"queued":true}));
        // Interrupted SSE must only recover the result, never replay the envelope.
        drop(linked.socket);
        s.expect(&format!("{path}/result")).ok(json!({"session_id":SID, "turn_id":id, "response":"ok"}));
        let plain = s.expect("/v1/mobile/turn");
        assert_eq!(plain.body, linked.body);
        plain.respond(400, json!({"error":GITHUB_SECRET}));
    });
    let mut gateway = local(port);
    gateway.prepared = Some(prepared(port));
    let reads = Arc::new(AtomicUsize::new(0));
    let lookups = reads.clone();
    gateway.test_github = Some(Box::new(move |key| {
        assert_eq!(key, TOKEN);
        (lookups.fetch_add(1, Ordering::SeqCst) == 0).then(synthetic_github)
    }));
    let (client, _) = gateway.connect(&account(), &|_| {}, &|| false).unwrap();
    assert!(!client.supports("sandbox.github.v1"));
    let events = client.events(Some(SID));
    client.attach_session(SID).unwrap();
    client.set_model(SID, "openai:gpt").unwrap();
    assert_eq!(reads.load(Ordering::SeqCst), 0);
    let send = || client.send_message(SID, "same message", vec![("image/png".into(), "AQID".into())], None).unwrap();
    send();
    assert!(matches!(next(&events), E::MessageAccepted { .. }));
    client.soft_interrupt_with_id(SID, "second", vec![], false, Some("ios-1")).unwrap();
    assert!(matches!(next(&events), E::TextDelta { text, .. } if text == "ok"));
    assert!(matches!(next(&events), E::TextDone { .. }));
    done(&events);
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    send();
    assert!(matches!(next(&events), E::Error { message, .. } if !message.contains(GITHUB_SECRET)));
    done(&events);
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    server.join().unwrap();
}

#[test]
fn only_exact_health_capability_can_opt_in_and_refusal_cannot_redirect_or_downgrade() {
    for (supported, redirect) in [(false, false), (true, false), (true, true)] {
        let (port, server) = fixture(move |s| {
            advertise(&s, if supported { "sandbox.github.v1" } else { "sandbox.github.v10" });
            s.attach(None);
            let mut post = s.next_request(supported);
            if redirect {
                write!(post.socket, "HTTP/1.1 307 Temporary Redirect\r\nLocation: /never\r\nContent-Length: 0\r\n\r\n").unwrap();
                drop(post);
            } else {
                post.respond(400, json!({"error":GITHUB_SECRET}));
            }
            s.rpc("get_history").event(history(SID, "unchanged"));
        });
        let mut gateway = local(port);
        gateway.test_github = Some(Box::new(move |key| {
            assert!(supported, "must not access a login for a near-match capability");
            assert_eq!(key, TOKEN);
            Some(synthetic_github())
        }));
        let auth = gateway.authorized(&account(), &|| false).unwrap();
        let client = JcodeClient::connect_with(
            Box::new(direct::Direct::new(gateway, TOKEN.into(), auth)),
            ConnectOptions { supports_inline_html: true, ensure_runtime: false, ..Default::default() },
        ).unwrap();
        let events = client.events(Some(SID));
        client.attach_session(SID).unwrap();
        client.send_message(SID, "preview loopback", vec![], None).unwrap();
        assert!(matches!(next(&events), E::Error { message, .. } if !message.contains(GITHUB_SECRET)));
        done(&events);
        assert_eq!(client.get_history(SID).unwrap()[0].content, "unchanged");
        server.join().unwrap();
    }
}
