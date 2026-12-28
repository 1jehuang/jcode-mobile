use super::*;

fn selected(method: &str) -> Value {
    let mut event = runtime();
    event["auth_method"] = json!(method);
    event
}

#[test]
fn fresh_cloud_selection_survives_idle_then_switches_and_yields_to_actual_serving() {
    let (port, server) = fixture(|s| {
        s.expect("/v1/cloud/execution").ok(json!({"enabled":true}));
        s.login();
        s.rpc("create_session").event(attached());
        s.rpc("get_runtime_info").ok(json!({"provider":"anthropic", "event":selected("oauth"),
            "selected_account_masked_email":"p***l@example.test"}));
        initial_reads(&s);

        let poll = s.rpc("runtime_command");
        assert_eq!(poll.body["command"], "info");
        let mut idle = runtime();
        idle["reasoning_effort"] = json!("high");
        poll.ok(json!({"event":idle, "provider":"anthropic", "selected_account_masked_email":"w***k@example.test"}));

        let switch = s.rpc("set_model");
        assert_eq!(switch.body["model"], "openai:gpt");
        switch.ok(json!({"event":{"ev":"ok"}, "provider":"openai"}));
        let mut changed = selected("api_key");
        changed["model"] = json!("gpt");
        // A subtotal from the session does not confirm the new selection.
        s.rpc("get_runtime_info")
            .ok(json!({"event":changed, "provider":"openai",
            "selected_account_masked_email":"p***l@example.test",
            "session_api_cost":{"nanos":"42"}}));
        s.auth("openai").ok(grant("openai"));
        let mut turn = s.expect("/v1/mobile/turn");
        assert_eq!(turn.headers["x-jcode-tenant-grant"], "grant-openai");
        turn.stream();
        turn.sse(json!({"type":"progress", "served_account":format!("openai:{PRIVATE}"),
            "served_model":"gpt-fallback"}));
        turn.end("200 OK", json!({"session_id":SID,"response":"done"}).to_string());
    });
    let (connection, rx) = Connection::start_with_channel(config(port), None);
    let watch = connection.watch_composer();
    watch(true);
    let mut state = SessionState::default();
    until(&mut state, &rx, |s| s.serving_route.is_some());
    let route = |s: &SessionState| s.serving_route.as_ref().unwrap().clone();
    let first = route(&state);
    assert_eq!(first.provider, Some("anthropic"));
    assert_eq!(first.model.as_deref(), Some("claude"));
    assert_eq!(first.selected_auth_method, Some("oauth"));
    assert_eq!(first.selected_account_masked_email.as_deref(), Some("p***l@example.test"));
    assert!(state.account_masked_email.is_none() && state.account_label.is_none());
    assert!(first.auth_method.is_none() && first.session_api_cost.is_none() && state.auth_method.is_none());

    until(&mut state, &rx, |s| {
        route(s).reasoning_effort.as_deref() == Some("high")
    });
    assert_eq!(route(&state).selected_auth_method, Some("oauth"));
    assert_eq!(route(&state).selected_account_masked_email, first.selected_account_masked_email);
    drop(watch);
    connection.send(|id| Request::SetModel {
        id,
        model: "openai:gpt".into(),
    });
    until(&mut state, &rx, |s| route(s).model.as_deref() == Some("gpt"));
    let switched = route(&state);
    assert_eq!(switched.provider, Some("openai"));
    assert_eq!(switched.selected_auth_method, Some("api_key"));
    assert!(switched.selected_account_masked_email.is_none());
    assert_eq!(switched.session_api_cost.unwrap().nanos, 42);
    assert!(switched.auth_method.is_none() && state.auth_method.is_none());

    connection.send(|id| Request::Message {
        id,
        content: "go".into(),
    });
    until(&mut state, &rx, |s| route(s).model.as_deref() == Some("gpt-fallback"));
    let served = route(&state);
    assert_eq!((served.auth_method, served.selected_auth_method), (Some("oauth"), None));
    assert!(served.selected_account_masked_email.is_none());
    connection.stop();
    server.join().unwrap();
}

fn full(client: &JcodeClient) {
    let reply = client.request(A::GetRuntimeInfo { session_id: SID.into() }).unwrap();
    assert!(matches!(reply.event, E::RuntimeInfo { auth_method: None, .. }));
}

fn passive(client: &JcodeClient) {
    let reply = client
        .request(A::RuntimeCommand {
            session_id: SID.into(),
            command: jcode_sdk::RuntimeCommand::Info,
            args: vec![],
        })
        .unwrap();
    assert!(matches!(reply.event, E::Ok));
}

fn take(lease: &Lease) -> ServingRoute {
    let Some(ConnectionOutput::ServingRoute { route, .. }) = lease.take_route(SID) else {
        panic!("missing route")
    };
    assert!(!format!("{route:?}").contains(PRIVATE));
    route
}

#[test]
fn account_preview_accepts_only_masks_and_yields_to_an_actual_receipt() {
    let (port, server) = fixture(move |s| {
        s.login();
        s.attach(None);
        for hint in [json!(PRIVATE), json!("raw@example.test"), json!({}), json!("p***l@example.test")] {
            s.rpc("get_runtime_info").ok(json!({"event":selected("oauth"), "provider":"anthropic",
                "selected_account_masked_email":hint}));
        }
        s.rpc("get_runtime_info").ok(json!({"event":selected("oauth"), "provider":"anthropic",
            "auth_method":"oauth", "served_model":"claude", "selected_account_masked_email":"p***l@example.test"}));
    });
    let (client, lease) = local(port).connect(&account(), &|_| {}, &|| false).unwrap();
    client.attach_session(SID).unwrap();
    full(&client);
    let route = take(&lease);
    assert_eq!(route.selected_auth_method, Some("oauth"));
    assert!(route.selected_account_masked_email.is_none());
    for _ in 0..2 {
        full(&client);
        assert!(lease.take_route(SID).is_none(), "invalid metadata cannot change the selection");
    }
    full(&client);
    assert_eq!(take(&lease).selected_account_masked_email.as_deref(), Some("p***l@example.test"));
    full(&client);
    let served = take(&lease);
    assert_eq!(served.auth_method, Some("oauth"));
    assert!(served.selected_account_masked_email.is_none());
    server.join().unwrap();
}

#[test]
fn old_idle_result_cannot_override_selection_and_same_session_reattach_forgets_it() {
    let (tx, held) = std::sync::mpsc::channel();
    let (port, server) = fixture(move |s| {
        s.login();
        s.attach(None);
        s.rpc("get_runtime_info").event(selected("oauth"));
        tx.send(s.rpc("runtime_command")).unwrap();
        s.rpc("set_model").event(json!({"ev":"ok"}));
        s.rpc("get_runtime_info").event(selected("api_key"));
        s.attach(None);
        s.rpc("runtime_command").event(runtime());
    });
    let (client, lease) = local(port).connect(&account(), &|_| {}, &|| false).unwrap();
    client.attach_session(SID).unwrap();
    full(&client);
    assert_eq!(take(&lease).selected_auth_method, Some("oauth"));
    let probe = client.clone();
    let read = thread::spawn(move || passive(&probe));
    let old = held.recv_timeout(WAIT).unwrap();
    client.set_model(SID, "anthropic:claude").unwrap();
    assert_eq!(take(&lease).selected_auth_method, None);
    full(&client);
    assert_eq!(take(&lease).selected_auth_method, Some("api_key"));
    old.ok(json!({"event":runtime(), "provider":"anthropic", "auth_method":"oauth", "served_model":"stale"}));
    read.join().unwrap();
    assert!(lease.take_route(SID).is_none());
    client.attach_session(SID).unwrap();
    passive(&client);
    assert_eq!(take(&lease).selected_auth_method, None);
    server.join().unwrap();
}

#[test]
fn newer_runtime_receipt_wins_over_nested_method_and_older_idle_read() {
    let (tx, held) = std::sync::mpsc::channel();
    let (port, server) = fixture(move |s| {
        s.login();
        s.attach(None);
        s.rpc("get_runtime_info").event(selected("api_key"));
        tx.send(s.rpc("runtime_command")).unwrap();
        s.rpc("get_runtime_info")
            .ok(json!({"event":selected("api_key"), "provider":"anthropic",
            "auth_method":"oauth", "served_model":"claude-live", "session_api_cost":{"nanos":"7"}}));
    });
    let (client, lease) = local(port).connect(&account(), &|_| {}, &|| false).unwrap();
    client.attach_session(SID).unwrap();
    full(&client);
    assert_eq!(take(&lease).selected_auth_method, Some("api_key"));
    let probe = client.clone();
    let read = thread::spawn(move || passive(&probe));
    let old = held.recv_timeout(WAIT).unwrap();
    // No SetModel, turn or reattach intervened. Read order alone fences this response.
    full(&client);
    old.event(runtime());
    read.join().unwrap();
    let receipt = take(&lease);
    assert_eq!(
        (receipt.auth_method, receipt.selected_auth_method),
        (Some("oauth"), None)
    );
    assert_eq!(receipt.model.as_deref(), Some("claude-live"));
    assert_eq!(receipt.session_api_cost.unwrap().nanos, 7);
    server.join().unwrap();
}

#[test]
fn unknown_stream_account_retires_the_hint_without_retaining_a_private_label() {
    let (port, server) = fixture(|s| {
        s.login();
        s.attach(None);
        s.rpc("get_runtime_info").event(selected("api_key"));
        let mut post = s.expect("/v1/mobile/turn");
        post.stream();
        post.sse(json!({"type":"progress", "served_account":PRIVATE, "session_api_cost":{"nanos":"7"}}));
        post.end("200 OK", json!({"session_id":SID,"response":"done"}).to_string());
    });
    let (client, lease) = local(port).connect(&account(), &|_| {}, &|| false).unwrap();
    client.attach_session(SID).unwrap();
    full(&client);
    assert_eq!(take(&lease).selected_auth_method, Some("api_key"));
    let events = client.events(Some(SID));
    client.send_message(SID, "go", vec![], None).unwrap();
    while !matches!(next(&events), E::TurnDone { .. }) {}
    let route = take(&lease);
    assert_eq!((route.auth_method, route.selected_auth_method), (None, None));
    assert_eq!(route.session_api_cost.unwrap().nanos, 7);
    server.join().unwrap();
}

#[test]
fn incompatible_or_legacy_snapshots_and_unknown_receipts_do_not_borrow_a_login() {
    let mut changed = runtime();
    changed["model"] = json!("different");
    let mut missing = runtime();
    missing["model"] = Value::Null;
    let mut wrong = selected(PRIVATE);
    wrong["provider"] = json!("local");
    for (idle, reply) in [
        (true, json!({"event":runtime(), "provider":"openai"})),
        (true, json!({"event":changed, "provider":"anthropic"})),
        (true, json!({"event":missing, "provider":"anthropic"})),
        (true, json!({"event":runtime()})),
        (
            true,
            json!({"event":runtime(), "provider":"anthropic", "served_model":"claude"}),
        ),
        (
            true,
            json!({"event":runtime(), "provider":"anthropic", "auth_method":null}),
        ),
        (false, json!({"event":runtime(), "provider":"anthropic"})),
        (false, json!({"event":wrong, "provider":"anthropic"})),
        (false, json!({"event":selected("oauth")})),
        (false, json!({"event":selected(PRIVATE), "provider":"anthropic"})),
        (
            false,
            json!({"event":selected("api_key"), "provider":"anthropic", "auth_method":PRIVATE}),
        ),
        (
            false,
            json!({"event":selected("api_key"), "provider":"anthropic", "served_model":false}),
        ),
    ] {
        let legacy_provider = reply.get("provider").is_none();
        let (port, server) = fixture(move |s| {
            s.login();
            s.attach(None);
            s.rpc("get_runtime_info").event(selected("oauth"));
            s.rpc(if idle { "runtime_command" } else { "get_runtime_info" })
                .ok(reply);
        });
        let (client, lease) = local(port).connect(&account(), &|_| {}, &|| false).unwrap();
        client.attach_session(SID).unwrap();
        full(&client);
        assert_eq!(take(&lease).selected_auth_method, Some("oauth"));
        if idle {
            passive(&client);
        } else {
            full(&client);
        }
        let cleared = take(&lease);
        assert_eq!((cleared.auth_method, cleared.selected_auth_method), (None, None));
        if legacy_provider {
            assert_eq!(cleared.provider, Some("anthropic"));
        }
        server.join().unwrap();
    }
}
