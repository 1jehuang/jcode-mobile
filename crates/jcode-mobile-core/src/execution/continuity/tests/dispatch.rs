use super::*;
use std::sync::mpsc;

fn receipt(id: &str) -> Value {
    json!({"session_id":SID,"tenant_id":TENANT,"turn_id":id})
}

fn committed(id: &str) -> Value {
    let mut response = ready();
    response["revision"] = id.into();
    response["cursor"] = "b".repeat(64).into();
    response["history"]["messages"][0]["content"] = "from phone".into();
    response
}

#[test]
fn github_requires_fresh_native_preflight_support_and_a_login_at_dispatch() {
    use crate::execution::tests::synthetic_github;
    use std::sync::atomic::{AtomicUsize, Ordering};

    for (supported, linked) in [(true, true), (true, false), (false, true)] {
        let (mut view, task) = serve(move |s| {
            let health = |github| {
                let optional = if github { "sandbox.github.v1" } else { "sandbox.github.v10" };
                s.health().ok(json!({"ok":true,"capabilities":[CAPABILITY,optional]}));
            };
            // Support can change between the initial view and send preflight.
            s.relay().ok(json!({"session":presence()}));
            health(!supported);
            s.auth("anthropic").ok(exchange("anthropic", VIEW));
            s.get(VIEW, None).ok(ready());
            s.discovery().ok(json!({"enabled":true}));
            health(supported);
            s.auth("openai").ok(exchange("openai", WRITE));
            s.get(WRITE, Some(CURSOR)).ok(unchanged());
            s.relay().ok(json!({"session":presence()}));
            let (req, id) = s.turn("from phone", supported && linked);
            req.reply(202, receipt(&id));
            s.get(VIEW, Some(CURSOR)).ok(committed(&id));
        });
        let reads = Arc::new(AtomicUsize::new(0));
        let lookups = reads.clone();
        Arc::get_mut(&mut view).unwrap().gateway.test_github = Some(Box::new(move |key| {
            assert_eq!(key, TOKEN);
            lookups.fetch_add(1, Ordering::SeqCst);
            linked.then(synthetic_github)
        }));
        let snapshot = view.refresh(None).unwrap();
        let ticket = prepare_send(&account(), &snapshot, " from phone\n").unwrap();
        assert_eq!(reads.load(Ordering::SeqCst), 0);
        let id = ticket.turn_id().to_owned();
        assert_eq!(ticket.submit(&account()), SendOutcome::Accepted);
        assert!(refresh(&account(), SID, Some(&snapshot)).unwrap().confirms(&id));
        assert_eq!(reads.load(Ordering::SeqCst), usize::from(supported));
        task.join().unwrap();
    }
}

#[test]
fn exact_accepted_post_is_one_shot_then_polled_even_on_laptop_reconnect() {
    let (started, waiting) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let (view, task) = serve(move |s| {
        s.open(ready());
        s.prepare();
        s.prepare();
        let (req, id) = s.post("from phone");
        started.send(id.clone()).unwrap();
        held.recv_timeout(Duration::from_secs(5)).unwrap();
        req.reply(202, receipt(&id));
        s.get(VIEW, Some(CURSOR)).ok(unchanged());
        let mut running = active();
        running["active_turn_id"] = id.as_str().into();
        s.get(VIEW, Some(CURSOR)).ok(running);
        s.get(VIEW, Some(&"c".repeat(64))).ok(committed(&id));
    });
    let snapshot = view.refresh(None).unwrap();
    let prepared = prepare_send(&account(), &snapshot, " from phone\n").unwrap();
    let other = prepare_send(&account(), &snapshot, "second draft").unwrap();
    let id = prepared.turn_id().to_owned();
    assert_ne!(id, other.turn_id());
    let posting = thread::spawn(move || prepared.submit(&account()));
    assert_eq!(waiting.recv_timeout(Duration::from_secs(5)).unwrap(), id);
    assert!(refresh(&account(), SID, Some(&snapshot)).is_err());
    assert!(matches!(other.submit(&account()), SendOutcome::Rejected(_)));
    release.send(()).unwrap();
    assert_eq!(posting.join().unwrap(), SendOutcome::Accepted);
    let late = refresh(&account(), SID, Some(&snapshot)).unwrap();
    assert!(late.ready() && !late.confirms(&id));
    assert!(prepare_send(&account(), &late, "no replay").is_err());
    let active = refresh(&account(), SID, Some(&late)).unwrap();
    assert!(active.confirms(&id) && !active.ready());
    let committed = refresh(&account(), SID, Some(&active)).unwrap();
    assert!(committed.ready() && committed.confirms(&id));
    assert!(view.fence.lock().unwrap().unconfirmed.is_none());
    task.join().unwrap();
}

#[test]
fn lost_or_malformed_receipt_is_never_replayed_or_confirmed_by_content() {
    for case in ["dropped", "server_error", "wrong_status", "session", "tenant", "turn", "malformed", "extra_error"] {
        let (view, task) = serve(move |s| {
            s.open(ready());
            s.prepare();
            let (req, id) = s.post("from phone");
            let mut body = receipt(&id);
            match case {
                "dropped" => drop(req),
                "server_error" => req.reply(500, json!({"error":"private diagnostic"})),
                "wrong_status" => req.reply(200, body),
                "malformed" => req.reply(202, json!({"status":"ok"})),
                _ => {
                    match case {
                        "session" => body["session_id"] = "session_other".into(),
                        "tenant" => body["tenant_id"] = "other".into(),
                        "turn" => body["turn_id"] = ACTIVE.into(),
                        _ => body["error"] = "private diagnostic".into(),
                    }
                    req.reply(202, body);
                }
            }
            // Same content from another turn, followed by a reported failure.
            s.get(VIEW, Some(CURSOR)).ok(committed(ACTIVE));
            let mut failure = blocked();
            failure["failed_turn_id"] = id.as_str().into();
            s.get(VIEW, Some(&"b".repeat(64))).ok(failure);
            s.get(VIEW, None).ok(committed(&id));
        });
        let snapshot = view.refresh(None).unwrap();
        let ticket = prepare_send(&account(), &snapshot, "from phone").unwrap();
        let id = ticket.turn_id().to_owned();
        assert_eq!(ticket.submit(&account()), SendOutcome::Uncertain, "{case}");
        assert!(prepare_send(&account(), &snapshot, "from phone").is_err());
        let other = refresh(&account(), SID, Some(&snapshot)).unwrap();
        assert!(other.ready() && !other.confirms(&id));
        assert!(prepare_send(&account(), &other, "from phone").is_err());
        let blocked = refresh(&account(), SID, Some(&other)).unwrap();
        assert!(blocked.failed(&id) && !blocked.confirms(&id));
        assert_eq!(view.fence.lock().unwrap().unconfirmed.as_ref(), Some(&id));
        let exact = refresh(&account(), SID, Some(&blocked)).unwrap();
        assert!(exact.confirms(&id));
        assert!(view.fence.lock().unwrap().unconfirmed.is_none());
        task.join().unwrap();
    }
}

#[test]
fn conflict_is_a_rejection_never_a_retry_or_a_copy() {
    let (view, task) = serve(|s| {
        s.open(ready());
        s.prepare();
        let (req, _) = s.post("from phone");
        req.reply(409, json!({"error":"private-worker-diagnostic"}));
        s.get(VIEW, Some(CURSOR)).ok(active());
    });
    let snapshot = view.refresh(None).unwrap();
    let ticket = prepare_send(&account(), &snapshot, "from phone").unwrap();
    assert_eq!(ticket.submit(&account()), SendOutcome::Rejected(CHANGED.into()));
    assert!(prepare_send(&account(), &snapshot, "from phone").is_err());
    let current = refresh(&account(), SID, Some(&snapshot)).unwrap();
    assert_eq!(current.state, State::Active);
    task.join().unwrap();
}

#[test]
fn a_newer_poll_fences_an_older_read_and_an_unspent_preflight() {
    let (started, waiting) = mpsc::channel();
    let (view, task) = serve(move |s| {
        s.open(ready());
        s.prepare();
        let slow = s.get(VIEW, Some(CURSOR));
        started.send(()).unwrap();
        s.get(VIEW, Some(CURSOR)).ok(active());
        slow.ok(unchanged());
    });
    let snapshot = view.refresh(None).unwrap();
    let prepared = prepare_send(&account(), &snapshot, "from phone").unwrap();
    let earlier = snapshot.clone();
    let slow = thread::spawn(move || refresh(&account(), SID, Some(&earlier)));
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(matches!(prepared.submit(&account()), SendOutcome::Rejected(_)));
    let latest = refresh(&account(), SID, Some(&snapshot)).unwrap();
    assert_eq!(latest.state, State::Active);
    assert_eq!(slow.join().unwrap().unwrap_err(), CHANGED);
    task.join().unwrap();
}

#[test]
fn grant_renewal_rechecks_exact_relay_and_preserves_tenant_despite_clock_rollback() {
    let (view, task) = serve(|s| {
        s.open(ready());
        let mut online = presence();
        online["live"] = true.into();
        online["pending_delivery"] = true.into();
        for tenant in ["other", TENANT] {
            s.relay().ok(json!({"session":online}));
            s.health().ok(json!({"ok":true,"capabilities":[CAPABILITY]}));
            let mut grant = exchange("anthropic", VIEW);
            grant["tenant_id"] = tenant.into();
            s.auth("anthropic").ok(grant);
        }
        s.get(VIEW, Some(CURSOR)).ok(unchanged());
    });
    let mut snapshot = view.refresh(None).unwrap();
    let proof = Arc::get_mut(snapshot.proof.as_mut().unwrap()).unwrap();
    Arc::get_mut(&mut proof.auth).unwrap().started = SystemTime::now() + Duration::from_secs(300);
    assert_eq!(refresh(&account(), SID, Some(&snapshot)).unwrap_err(), INVALID);
    assert!(refresh(&account(), SID, Some(&snapshot)).unwrap().ready());
    task.join().unwrap();
}

#[test]
fn none_of_the_authenticated_origins_follow_redirects() {
    let trap = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    trap.set_nonblocking(true).unwrap();
    let port = trap.local_addr().unwrap().port();
    let (view, task) = serve(move |s| {
        s.relay().redirect(port);
        s.relay().ok(json!({"session":presence()}));
        s.health().ok(json!({"ok":true,"capabilities":[CAPABILITY]}));
        s.auth("anthropic").redirect(port);
        s.open(ready());
        s.get(VIEW, Some(CURSOR)).redirect(port);
        s.get(VIEW, Some(CURSOR)).ok(unchanged());
        s.discovery().redirect(port);
        s.prepare();
        let (req, _) = s.post("from phone");
        req.redirect(port);
    });
    assert!(view.refresh(None).is_err());
    assert!(view.refresh(None).is_err());
    let snapshot = view.refresh(None).unwrap();
    assert!(refresh(&account(), SID, Some(&snapshot)).is_err());
    let current = refresh(&account(), SID, Some(&snapshot)).unwrap();
    assert!(prepare_send(&account(), &current, "from phone").is_err());
    let ticket = prepare_send(&account(), &current, "from phone").unwrap();
    assert_eq!(ticket.submit(&account()), SendOutcome::Uncertain);
    task.join().unwrap();
    assert_eq!(trap.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
}

#[cfg(all(feature = "continuity-loopback-test", debug_assertions, target_os = "linux"))]
#[test]
fn dev_bridge_binds_only_an_explicit_synthetic_login() {
    use std::env::{current_exe, var};
    if var("JCODE_CONTINUITY_FIXTURE_CHILD").as_deref() == Ok("yes") {
        let port: u16 = var("JCODE_CONTINUITY_RELAY_PORT").unwrap().parse().unwrap();
        let local = Account { api_base: format!("http://127.0.0.1:{port}/v1"), ..account() };
        assert!(!eligible(&local), "environment alone must never enable an endpoint");
        let login = install_test_loopback().unwrap();
        assert!(eligible(&login));
        assert!(!eligible(&Account { api_key: "different".into(), ..login.clone() }));
        assert!(!eligible(&Account { api_base: "http://localhost/v1".into(), ..login.clone() }));
        assert!(test_ports(&account()).is_none());
        let production = Gateway::for_connection(&crate::Config::cloud(account()));
        assert!(!production.account_origin(&login));
        assert!(production.loopback.is_none());
        let snapshot = refresh(&login, SID, None).unwrap();
        let ticket = prepare_send(&login, &snapshot, "from phone").unwrap();
        let id = ticket.turn_id().to_owned();
        assert_eq!(ticket.submit(&login), SendOutcome::Accepted);
        assert!(refresh(&login, SID, Some(&snapshot)).unwrap().confirms(&id));
        return;
    }
    // Never mutate process-wide environment variables in a parallel test run.
    let (view, task) = serve(|s| {
        s.open(ready());
        s.prepare();
        let (req, id) = s.post("from phone");
        req.reply(202, receipt(&id));
        s.get(VIEW, Some(CURSOR)).ok(committed(&id));
    });
    let (runtime, relay) = view.gateway.loopback.unwrap();
    let child = std::process::Command::new(current_exe().unwrap())
        .arg("dev_bridge_binds_only_an_explicit_synthetic_login")
        .env("JCODE_CONTINUITY_FIXTURE_CHILD", "yes")
        .env("JCODE_TEST_SESSION", "1")
        .env("JCODE_CONTINUITY_TOKEN", TOKEN)
        .env("JCODE_CONTINUITY_GATEWAY_PORT", runtime.to_string())
        .env("JCODE_CONTINUITY_RELAY_PORT", relay.to_string())
        .output()
        .unwrap();
    assert!(child.status.success(), "{}", String::from_utf8_lossy(&child.stdout));
    task.join().unwrap();
}
