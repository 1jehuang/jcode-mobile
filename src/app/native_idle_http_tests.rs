#![cfg(all(debug_assertions, target_os = "linux"))]

use super::*;
use std::io::{BufRead, BufReader, Read as _, Write};
use std::{env, thread};

const TOKEN: &str = "idle-review-fixture";
const CHILD: &str = "JCODE_IDLE_REVIEW_CHILD";

enum Scenario<'a> {
    Paused,
    Handoff,
    PagedHandoff,
    Computer(&'a [&'a str]),
    Voice,
}

fn wait_for_poll(view: &gpui::Entity<MobileApp>, tab: u64, cx: &mut gpui::VisualTestContext) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        cx.dispatcher.run_until_parked();
        if view.read_with(cx, |app, _| {
            let native = &app.synced.chats[&tab].native;
            app.session.phase == ConnectionPhase::Connected && native.verified.is_some() && !native.refreshing
        }) {
            break;
        }
        assert!(Instant::now() < deadline, "loopback poll did not settle");
        thread::sleep(Duration::from_millis(1));
    }
}

// justrust test --remote --lib benchmark_matching_handoff -- --ignored --nocapture
#[gpui::test]
#[ignore = "wall-clock loopback benchmark"]
fn benchmark_matching_handoff(cx: &mut gpui::TestAppContext) {
    if env::var(CHILD).as_deref() != Ok("1") {
        return serve_fixture("benchmark_matching_handoff", Scenario::Handoff);
    }
    run_matching_handoff(cx);
}

#[gpui::test]
fn handoff_after_a_full_page_of_tools(cx: &mut gpui::TestAppContext) {
    if env::var(CHILD).as_deref() != Ok("1") {
        return serve_fixture("handoff_after_a_full_page_of_tools", Scenario::PagedHandoff);
    }
    run_matching_handoff(cx);
}

fn run_matching_handoff(cx: &mut gpui::TestAppContext) {
    let account = continuity::install_test_loopback().unwrap();
    cx.executor().allow_parking();
    let (view, cx) = mount(cx);
    let start = view.update(cx, |app, cx| {
        assert!(app.offline);
        app.account = Some(account.clone());
        app.open_local_chat(idle_computer(), Some(DRAFT.into()), cx);
        let tab = app.active_tab;
        app.offline = false;
        relay(app, tab, idle_computer(), "prior");
        let read = app.begin_native_read(tab, &account).unwrap();
        app.finish_native_read(tab, read.fetch(&account), cx);
        assert!(app.hosted_turn_projected(tab));
        assert_eq!(app.native_status_for(&app.session), Some(Status::Working));
        assert!(!app.local_chat_ready(&app.session));
        let start = Instant::now();
        app.reconnect_local_chat(cx);
        start
    });
    // GPUI timers are virtual. Pace them with real elapsed time, including HTTP.
    let mut advanced = Duration::ZERO;
    loop {
        cx.dispatcher.run_until_parked();
        if view.read_with(cx, |app, _| app.local_chat_ready(&app.session)) {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(7), "send stayed disabled");
        thread::sleep(Duration::from_millis(1));
        let elapsed = start.elapsed();
        cx.executor().advance_clock(elapsed - advanced);
        advanced = elapsed;
    }
    println!("handoff send_ready_us={}", start.elapsed().as_micros());
    view.update(cx, |app, cx| {
        assert!(!app.hosted_turn_projected(app.active_tab));
        assert_eq!(app.session.transcript.last().unwrap().text, "checking");
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        app.offline = true;
        app.auth_generation += 1;
    });
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.dispatcher.run_until_parked();
    cx.executor().forbid_parking();
}

#[gpui::test]
fn live_idle_unknown_outcome_never_posts(cx: &mut gpui::TestAppContext) {
    if env::var(CHILD).as_deref() != Ok("1") {
        return serve_fixture("live_idle_unknown_outcome_never_posts", Scenario::Paused);
    }
    let account = continuity::install_test_loopback().unwrap();
    assert!(account.api_key == TOKEN && continuity::eligible(&account));
    cx.executor().allow_parking();
    let (view, cx) = mount(cx);
    let tab = view.update(cx, |app, cx| {
        assert!(app.offline);
        let mut live = row();
        live.live = true;
        app.account = Some(account);
        // Open offline so the fixture never saves tab history. Reconnect runs the real poll.
        app.open_local_chat(live, Some(DRAFT.into()), cx);
        app.offline = false;
        app.reconnect_local_chat(cx);
        app.send_draft(cx); // No authority yet, even with a live catalog row.
        app.active_tab
    });
    wait_for_poll(&view, tab, cx);
    let photo = SessionImage::new("image/jpeg", vec![1]);
    view.update(cx, |app, cx| {
        app.attach.pending.push(photo.clone());
        app.send_draft(cx);
    });
    cx.dispatcher.run_until_parked();
    view.update(cx, |app, cx| {
        assert_eq!(app.active_tab, tab);
        assert_eq!(app.session.session_id.as_deref(), Some(SID));
        assert_eq!(app.session.transcript.len(), 2);
        assert_paused(app, Status::UnknownOutcome);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        assert_eq!(app.attach.pending, [photo]);
        assert!(!app.pending_computer_delivery(tab) && !app.local_transfer_in_flight(SID));
        assert!(app.synced.chats[&tab].native.posted.is_empty());
        assert_eq!(app.debug_share_probe.submitted_count, 0);
        app.offline = true;
        app.auth_generation += 1;
    });
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.dispatcher.run_until_parked();
    cx.executor().forbid_parking();
}

#[gpui::test]
fn serverless_voice_posts_once_after_active_turn(cx: &mut gpui::TestAppContext) {
    if env::var(CHILD).as_deref() != Ok("1") {
        return serve_fixture("serverless_voice_posts_once_after_active_turn", Scenario::Voice);
    }
    let account = continuity::install_test_loopback().unwrap();
    cx.executor().allow_parking();
    let (view, cx) = mount(cx);
    let tab = view.update(cx, |app, cx| {
        app.account = Some(account.clone());
        app.open_local_chat(row(), Some(DRAFT.into()), cx);
        let tab = app.active_tab;
        app.offline = false;
        relay(app, tab, row(), "prior");
        let read = app.begin_native_read(tab, &account).unwrap();
        app.finish_native_read(tab, read.fetch(&account), cx);
        assert_eq!(app.native_status_for(&app.session), Some(Status::Working));
        assert!(app.send_local_voice("  voice follow-up\n", &[], cx));
        tab
    });
    cx.run_until_parked();
    view.update(cx, |app, cx| {
        let native = &app.synced.chats[&tab].native;
        assert!(native.posted.is_empty() && native.delivery.is_none());
        assert_eq!(native.voice_queue.len(), 1);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        // Only the exact commit of TURN releases the queued transcript.
        let read = app.begin_native_read(tab, &account).unwrap();
        app.finish_native_read(tab, read.fetch(&account), cx);
    });
    wait_for_poll(&view, tab, cx);
    view.update(cx, |app, cx| {
        let native = &app.synced.chats[&tab].native;
        assert_eq!(app.native_status_for(&app.session), Some(Status::Confirming));
        let [turn] = &native.posted[..] else { panic!("expected exactly one native turn") };
        assert!(matches!(&native.delivery, Some(Delivery::Accepted(id)) if id == turn));
        assert!(native.voice_queue.is_empty());
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        assert!(!app.synced.chats[&tab].outbox.retained());
        assert_eq!(app.debug_share_probe.submitted_count, 0);
        app.offline = true;
        app.auth_generation += 1;
    });
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.dispatcher.run_until_parked();
    cx.executor().forbid_parking();
}

fn send_first(
    app: &mut MobileApp,
    account: &Account,
    empty: bool,
    cx: &mut Context<MobileApp>,
) -> (u64, SyncedSession) {
    app.account = Some(account.clone());
    let mut live = idle_computer();
    if empty { live.message_count = Some(0); }
    app.open_local_chat(live.clone(), Some("first".into()), cx);
    let tab = app.active_tab;
    app.offline = false;
    if empty {
        app.apply_local_poll(tab, Ok(SyncedTranscript { session: live.clone(), messages: vec![] }), None);
    } else {
        relay(app, tab, live.clone(), "prior");
        receive(app, tab, ready(), cx);
    }
    app.send_draft(cx);
    assert!(app.composer.read(cx).text().is_empty());
    assert_eq!(app.debug_share_probe.submitted_count, 1);
    (tab, live)
}

#[gpui::test]
fn live_computer_sends_q2_after_acceptance(cx: &mut gpui::TestAppContext) {
    let cases = ["pending", "busy", "active", "pickup", "later", "empty"];
    if env::var(CHILD).as_deref() != Ok("1") {
        let replies = [REV, TURN].repeat(cases.len());
        return serve_fixture("live_computer_sends_q2_after_acceptance", Scenario::Computer(&replies));
    }
    let account = continuity::install_test_loopback().unwrap();
    for case in cases {
        let (view, cx) = mount(cx);
        let tab = view.update(cx, |app, cx| {
            let (tab, mut live) = send_first(app, &account, case == "empty", cx);
            if case == "later" {
                // Q1 can reach the busy computer before the second tap.
                live.pending_delivery = Some(true);
                live.busy = true;
                relay(app, tab, live.clone(), "prior");
                receive(app, tab, active(), cx);
            }
            let photo = SessionImage::new("image/jpeg", vec![2]);
            if case == "empty" {
                assert!(app.send_local_voice("second", &[photo], cx), "{case}: refused Q2");
            } else {
                app.attach.pending.push(photo);
                app.composer.update(cx, |t, cx| t.set_text("second", cx));
                app.send_draft(cx);
                assert!(app.composer.read(cx).text().is_empty() && app.attach.pending.is_empty());
            }
            assert_eq!(app.debug_share_probe.submitted_count, 1, "Q2 waits for HTTP acceptance");
            assert_eq!(app.synced.chats[&tab].outbox.outstanding(), 2);
            // The next read can win the race with the first POST response.
            // Activity on the original computer is not a change of route.
            if !matches!(case, "empty" | "later") {
                live.pending_delivery = Some(true);
                live.busy = case != "pending";
                relay(app, tab, live.clone(), "prior");
                if matches!(case, "active" | "pickup") { receive(app, tab, active(), cx); }
                if case == "pickup" {
                    live.pending_delivery = Some(false);
                    relay(app, tab, live, "prior");
                }
            }
            app.composer.update(cx, |t, cx| t.set_text("not sent", cx));
            tab
        });
        cx.run_until_parked();
        view.update(cx, |app, cx| {
            assert_eq!(app.debug_share_probe.submitted_count, 2, "{case}: {:?}", app.session.error_banner);
            assert!(app.synced.chats[&tab].native.posted.is_empty());
            assert_eq!(app.synced.chats[&tab].outbox.receipt_images(), 1);
            for id in [REV, TURN] {
                assert_eq!(app.synced.chats[&tab].outbox.pending(), Some(id));
                let mut receipt = command("message", "done");
                receipt.command_id = id.into();
                app.apply_local_command(tab, Some(Ok(receipt.clone())));
                app.apply_local_command(tab, Some(Ok(receipt))); // late duplicate
            }
            assert!(!app.pending_computer_delivery(tab));
            assert!(app.synced.chats[&tab].outbox.live_batch.is_none());
            assert_eq!(app.composer.read(cx).text(), "not sent");
            assert_eq!(app.debug_share_probe.submitted_count, 2);
            app.offline = true;
        });
    }
}

#[gpui::test]
fn live_computer_holds_q2_on_handoff_or_uncertainty(cx: &mut gpui::TestAppContext) {
    let cases = ["host", "runtime", "presence", "missing", "expired", "hosted", "tool", "uncertain"];
    if env::var(CHILD).as_deref() != Ok("1") {
        let replies = cases.map(|case| if case == "uncertain" { "invalid" } else { REV });
        return serve_fixture("live_computer_holds_q2_on_handoff_or_uncertainty", Scenario::Computer(&replies));
    }
    let account = continuity::install_test_loopback().unwrap();
    for case in cases {
        let (view, cx) = mount(cx);
        let photo = SessionImage::new("image/jpeg", vec![2]);
        let tab = view.update(cx, |app, cx| {
            let (tab, mut live) = send_first(app, &account, false, cx);
            assert!(app.send_local_voice("second", std::slice::from_ref(&photo), cx));
            assert_eq!(app.synced.chats[&tab].outbox.outstanding(), 2);
            live.pending_delivery = Some(true);
            match case {
                "host" => live.host = Some("other".into()),
                "runtime" => live.runtime = None,
                "presence" => live.live = false,
                "missing" => live.pending_delivery = None,
                "expired" => {
                    let chat = app.synced.chats.get_mut(&tab).unwrap();
                    chat.outbox.live_batch.as_mut().unwrap().checked_at -= FRESH_MS;
                }
                _ => {}
            }
            relay(app, tab, live, "prior");
            if case == "hosted" {
                receive(app, tab, active(), cx); // no busy computer to own this turn
            } else if case == "tool" {
                receive(app, tab, blocked("unknown_outcome"), cx);
            } else if matches!(case, "host" | "runtime" | "presence" | "missing") {
                // Even a fresh verification of the original owner cannot revive Q2.
                relay(app, tab, idle_computer(), "prior");
                receive(app, tab, ready(), cx);
            }
            tab
        });
        cx.run_until_parked();
        view.update(cx, |app, cx| {
            assert_eq!(app.debug_share_probe.submitted_count, 1, "{case}");
            assert!(app.synced.chats[&tab].native.posted.is_empty());
            assert_eq!(app.synced.chats[&tab].uncertain, case == "uncertain");
            if case == "uncertain" {
                app.acknowledge_local_delivery(cx);
            } else {
                assert_eq!(app.synced.chats[&tab].outbox.pending(), Some(REV));
                app.apply_local_command(tab, Some(Ok(command("message", "done"))));
            }
            assert_eq!(app.synced.chats[&tab].outbox.outstanding(), 0);
            app.offline = true;
            cx.notify();
        });
        draw(cx);
        if case == "uncertain" {
            tap(cx, "review-computer-message");
            view.update(cx, |app, cx| {
                assert_eq!(app.composer.read(cx).text(), "first");
                app.composer.update(cx, |t, cx| t.set_text("", cx));
                cx.notify();
            });
            draw(cx);
        }
        tap(cx, "review-computer-message");
        view.read_with(cx, |app, cx| {
            assert_eq!(app.composer.read(cx).text(), "second", "{case}");
            assert_eq!(app.attach.pending, [photo]);
            assert!(!app.pending_computer_delivery(tab));
            assert_eq!(app.debug_share_probe.submitted_count, 1);
        });
    }
}

// The hook pins ports in a OnceLock. Confine it and all environment changes to one child.
fn serve_fixture(test: &str, scenario: Scenario<'_>) {
    struct Fixture(std::process::Child);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let module = module_path!().split_once("::").unwrap().1;
    let mut child = Fixture(std::process::Command::new(env::current_exe().unwrap())
        .arg("--exact").arg(format!("{module}::{test}"))
        .arg("--include-ignored").arg("--nocapture").env_clear().env("HOME", "/nonexistent")
        .env("LD_LIBRARY_PATH", env::var_os("LD_LIBRARY_PATH").unwrap_or_default())
        .env(CHILD, "1").env("JCODE_TEST_SESSION", "1").env("JCODE_CONTINUITY_TOKEN", TOKEN)
        .env("JCODE_CONTINUITY_RELAY_PORT", &port).env("JCODE_CONTINUITY_GATEWAY_PORT", &port)
        .spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(10);
    let voice = matches!(scenario, Scenario::Voice);
    let grant = if voice { "voice-grant" } else { "view-only" };
    let replies = if let Scenario::Computer(replies) = scenario { replies } else { &[] };
    let handoff = matches!(scenario, Scenario::Handoff | Scenario::PagedHandoff);
    let paged = matches!(scenario, Scenario::PagedHandoff);
    let (mut requests, mut tails, mut reads) = (0, 0, 0);
    let mut checked = false;
    let mut posts = 0;
    while child.0.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "idle loopback child stalled");
        let (mut socket, _) = match listener.accept() {
            Ok(pair) => pair,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(1));
                continue;
            }
            Err(e) => panic!("{e}"),
        };
        socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        socket.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut input = BufReader::new((&socket).take(16_384));
        let lines: Vec<_> = input.by_ref().lines().map(Result::unwrap).take_while(|s| !s.is_empty()).collect();
        let request = lines[0].strip_suffix(" HTTP/1.1").unwrap();
        let header = |name: &str| lines.iter().filter_map(|s| s.split_once(':'))
            .find_map(|(k, v)| k.eq_ignore_ascii_case(name).then(|| v.trim()));
        let payload = || -> serde_json::Value {
            let size = header("content-length").unwrap().parse().unwrap();
            serde_json::from_reader(input.take(size)).unwrap()
        };
        requests += 1;
        let body = if voice && request == "POST /v1/mobile/native-turn" {
            assert_eq!(posts, 0, "duplicate native POST");
            assert_eq!(header("authorization").and_then(|v| v.strip_prefix("Bearer ")), Some(TOKEN));
            assert_eq!(header("x-jcode-tenant-grant"), Some(grant));
            assert_eq!(payload(), json!({"session_id":SID,"revision":TURN,"content":"voice follow-up"}));
            let turn = header("x-jcode-turn-id").unwrap();
            assert_ne!(turn, TURN);
            posts += 1;
            json!({"session_id":SID,"tenant_id":"fixture","turn_id":turn})
        } else if request == "POST /v1/mobile/commands" {
            assert!(!voice, "voice must not fall back to the computer");
            assert_eq!(header("authorization").and_then(|v| v.strip_prefix("Bearer ")), Some(TOKEN));
            let prompt = payload();
            let id = replies[posts];
            if id == TURN {
                assert_eq!(prompt, json!({"kind":"message","session_id":SID,"text":"second",
                    "images":[{"media_type":"image/jpeg","data":"Ag=="}]}));
            } else {
                assert_eq!(prompt, json!({"kind":"message","session_id":SID,"text":"first"}));
            }
            posts += 1;
            json!({"command":{"command_id":id,"kind":"message","session_id":SID,"status":"queued"}})
        } else if request.starts_with(&format!("GET /v1/mobile/sessions/{SID}?")) {
            assert_eq!(header("authorization").and_then(|v| v.strip_prefix("Bearer ")), Some(TOKEN));
            tails += 1;
            let mut page = json!({"session":{"session_id":SID,"source":"local","runtime":"serverless","host":"desk",
                "live":!voice,"busy":false,"pending_delivery":false,"message_count":2}, "more":false,
                "messages":[{"seq":1,"role":"user","text":"prior"},{"seq":2,"role":"assistant","text":"checking"}]});
            if paged && !checked {
                // The initial active read verifies presence before timing begins.
                assert!(request.ends_with("?metadata=1&limit=1&after_seq=-1"), "{request}");
            } else if paged {
                page["session"]["message_count"] = 65.into();
                page["unchanged"] = false.into();
                page["older"] = (tails == 1).into();
                if tails == 1 {
                    assert!(request.ends_with("?after_seq=-1&tail=1&prompt_hint=1"), "{request}");
                    page["revision"] = "a".repeat(64).into();
                    page["prior_prompt"] = json!({"seq":1,"text":"prior"});
                    let mut rows = (4..67).map(|seq| json!({"seq":seq,"role":"tool","text":"result"})).collect::<Vec<_>>();
                    rows.push(json!({"seq":67,"role":"assistant","text":"checking"}));
                    page["messages"] = rows.into();
                } else {
                    assert!(request.ends_with("&before_seq=4"), "{request}");
                    page["revision"] = "b".repeat(64).into();
                    page["messages"] = json!([{"seq":1,"role":"user","text":"prior"}]);
                }
            }
            page
        } else if voice && request == "GET /v1/cloud/execution" {
            json!({"enabled":true})
        } else if request == "GET /health" {
            json!({"ok":true,"capabilities":["native.continuity.v1"]})
        } else if request == "POST /v1/auth/exchange" {
            assert_eq!(payload(), json!({"account_token":TOKEN,"provider":"anthropic","credentials":{}}));
            let stored = if voice { json!(["anthropic"]) } else { json!([]) };
            json!({"tenant_id":"fixture","provider":"anthropic","grant":grant,"expires_in":3600,
                "imported_providers":0,"stored_providers":stored})
        } else if request == format!("GET /v1/sessions/{SID}/continuity") {
            assert_eq!(header("x-jcode-tenant-grant"), Some(grant));
            assert_eq!(header("x-jcode-continuity-view"), Some("mobile"));
            let working = !checked;
            checked = true;
            reads += 1;
            if handoff && working {
                // Exclude the initial authenticated active projection from the timed request counts.
                (requests, tails, reads) = (0, 0, 0);
                json!({"session_id":SID,"tenant_id":"fixture","provider":"anthropic",
                    "state":"active","active_turn_id":TURN,"revision":REV,
                    "history":{"ev":"history","session_id":SID,"messages":[{"role":"user","content":"prior"}]}})
            } else if handoff {
                json!({"session_id":SID,"tenant_id":"fixture","provider":"anthropic",
                    "state":"ready","revision":TURN,"history":{"ev":"history","session_id":SID,
                    "messages":[{"role":"user","content":"prior"},{"role":"assistant","content":"checking"}]}})
            } else if voice {
                // Keep returning the parent after acceptance so the exact receipt must survive polling.
                json!({"session_id":SID,"tenant_id":"fixture","provider":"anthropic",
                    "state":if working { "active" } else { "ready" }, "active_turn_id":working.then_some(TURN),
                    "revision":if working { REV } else { TURN }, "history":{"ev":"history","session_id":SID,
                    "messages":[{"role":"user","content":"prior"}]}})
            } else {
                json!({"session_id":SID,"tenant_id":"fixture","state":"blocked","reason":"unknown_outcome",
                    "revision":REV,"failed_turn_id":TURN})
            }
        } else {
            panic!("unexpected request in {test}: {request}");
        }.to_string();
        let status = if request.starts_with("POST /v1/mobile/") { "202 Accepted" } else { "200 OK" };
        write!(socket, "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    }
    assert!(child.0.wait().unwrap().success());
    if handoff {
        println!("handoff requests={requests} relay_tails={tails} continuity_reads={reads}");
        assert!(tails > 0 && reads > 0);
        if paged {
            assert_eq!((requests, tails, reads), (3, 2, 1));
        }
    }
    assert_eq!(posts, replies.len() + usize::from(voice));
    assert_eq!(checked, replies.is_empty());
}
