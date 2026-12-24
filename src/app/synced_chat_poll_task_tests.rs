use super::*;
use crate::app::navigation_coverage::{draw, tap};
use jcode_mobile_core::connection::SLOW_AFTER;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};

struct GatedPoll {
    account: jcode_mobile_core::Account,
    started: Arc<AtomicUsize>,
    history: mpsc::Sender<()>,
    status: mpsc::Sender<()>,
    server: std::thread::JoinHandle<()>,
}

fn gated_poll() -> GatedPoll {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let account = jcode_mobile_core::Account {
        api_base: format!("http://{}/v1", listener.local_addr().unwrap()),
        api_key: "gated-production-poll".into(),
        given_name: None,
        name: None,
        email: None,
    };
    let started = Arc::new(AtomicUsize::new(0));
    let observed = started.clone();
    let (history, history_gate) = mpsc::channel();
    let (status, status_gate) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut gates = [Some(history_gate), Some(status_gate)];
        let mut workers = Vec::new();
        while workers.len() < 2 {
            assert!(
                Instant::now() < deadline,
                "poll loops did not issue both GETs"
            );
            let (mut socket, _) = match listener.accept() {
                Ok(value) => value,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                Err(error) => panic!("{error}"),
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            while !bytes.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                assert_eq!(socket.read(&mut byte).unwrap(), 1);
                bytes.extend_from_slice(&byte);
            }
            let request = String::from_utf8(bytes).unwrap();
            assert!(
                request.starts_with("GET "),
                "polling must never resend a POST"
            );
            assert!(request.contains("Bearer gated-production-poll"));
            let command_request = request.contains("/mobile/commands/");
            if !command_request {
                assert!(request.contains("after_seq=-1"));
            }
            let index = usize::from(command_request);
            let gate = gates[index]
                .take()
                .expect("duplicate GET while previous request blocked");
            observed.fetch_or(1 << index, Ordering::SeqCst);
            workers.push(std::thread::spawn(move || {
                gate.recv_timeout(Duration::from_secs(10)).expect("response gate not released");
                let body = if command_request {
                    serde_json::json!({"command":{"command_id":command("done").command_id,"kind":"message","session_id":"local-chat","status":"done"}})
                } else {
                    serde_json::json!({"session":{"session_id":"local-chat","source":"local","live":true},"messages":[{"seq":3,"role":"assistant","text":"Network rewrite"}],"more":false})
                }.to_string();
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }));
        }
        for worker in workers {
            worker.join().unwrap();
        }
    });
    GatedPoll {
        account,
        started,
        history,
        status,
        server,
    }
}

fn pump_until(
    cx: &mut gpui::VisualTestContext,
    mut done: impl FnMut(&mut gpui::VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        // Unlike VisualTestContext::run_until_parked, this does not advance
        // timers and therefore cannot trigger repeated periodic poll GETs.
        cx.dispatcher.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "poll completion did not arrive");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn finish_tasks(cx: &mut gpui::VisualTestContext, tasks: Vec<gpui::Task<()>>) {
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.executor().allow_parking();
    cx.foreground_executor()
        .clone()
        .block_test(futures::future::join_all(tasks));
    cx.executor().forbid_parking();
}

#[gpui::test]
fn production_poll_tasks_acknowledge_before_gated_history(cx: &mut gpui::TestAppContext) {
    cx.update(app::init);
    // These tests intentionally mix deterministic foreground scheduling with
    // real loopback I/O, so permit cross-thread HTTP completion wakeups.
    cx.executor().allow_parking();
    let fixture = gated_poll();
    let (view, cx) = cx.add_window_view(fixture_app);
    let start = Instant::now();
    let (tab, tasks) = view.update(cx, |app, cx| {
        app.account = Some(fixture.account.clone());
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        app.apply_local_poll(tab, snapshot(true, false, "Old snapshot"), None);
        let sent = jcode_mobile_core::SessionImage::new("image/jpeg", vec![1]);
        let newer = jcode_mobile_core::SessionImage::new("image/jpeg", vec![2]);
        app.attach.pending = vec![newer];
        let chat = app.synced.chats.get_mut(&tab).unwrap();
        chat.outbox.seed_post("Photo", vec![sent]);
        app.offline = false;
        // This is the exact task factory used by poll_local_chat. Retain the
        // handles rather than detaching them so termination is also verified.
        (tab, app.local_chat_poll_tasks(tab, None, cx))
    });
    // Leave the receipt task asleep while the history request is blocked.
    // Accepting this POST must wake it without advancing the two-second clock.
    pump_until(cx, |_| fixture.started.load(Ordering::SeqCst) == 1);
    view.update(cx, |app, cx| {
        app.complete_local_submission(tab, &fixture.account, app.auth_generation, Ok(command("queued")), cx);
        app.apply_local_command(tab, Some(Err(ReadFailure::Timeout)));
        assert!(app.receipt_outage(tab).is_some());
        assert_eq!(app.synced.chats[&tab].outbox.receipt_images(), 1);
        assert_eq!(app.attach.pending.len(), 1, "a missing ACK cannot remove the new photo");
    });
    pump_until(cx, |_| fixture.started.load(Ordering::SeqCst) == 3);
    fixture.status.send(()).unwrap();
    pump_until(cx, |cx| {
        view.update(cx, |app, _| app.synced.chats[&tab].outbox.pending().is_none())
    });
    let acknowledged = start.elapsed();
    view.update(cx, |app, _| {
        assert!(app.receipt_outage(tab).is_none());
        assert!(app.local_chat_ready(&app.session));
        assert_eq!(app.session.transcript[1].text, "Old snapshot");
        assert!(!app.synced.chats[&tab].outbox.retained());
        assert_eq!(app.attach.pending.len(), 1);
        assert_eq!(app.attach.pending[0].bytes.as_ref(), &vec![2]);
    });
    // A successful receipt does not make the held transcript GET healthy.
    // Only advance simulated time, while the actual loopback socket is gated.
    cx.executor().advance_clock(SLOW_AFTER - Duration::from_millis(1));
    view.read_with(cx, |app, _| assert_eq!(app.session.link_health, LinkHealth::Healthy));
    cx.executor().advance_clock(Duration::from_millis(1));
    draw(cx);
    view.read_with(cx, |app, _| {
        assert_eq!(app.session.link_health, LinkHealth::Slow);
        assert_eq!(app.session.transcript[1].text, "Old snapshot");
    });
    assert!(cx.debug_bounds("connection-status").is_some());
    assert!(cx.debug_bounds("retry-connection").is_none());
    fixture.history.send(()).unwrap();
    pump_until(cx, |cx| {
        view.update(cx, |app, _| app.session.transcript.len() == 1)
    });
    draw(cx);
    assert!(cx.debug_bounds("connection-status").is_none());
    view.update(cx, |app, _| {
        assert_eq!(app.session.link_health, LinkHealth::Healthy);
        assert_eq!(app.session.transcript[0].text, "Network rewrite");
        app.auth_generation += 1;
        app.offline = true;
    });
    finish_tasks(cx, tasks);
    fixture.server.join().unwrap();
    eprintln!(
        "local_production_poll_ack_ms={:.3} history_gate_released_after_pending_clear=true",
        acknowledged.as_secs_f64() * 1000.
    );
}

#[gpui::test]
fn offline_open_reconnect_restarts_read_only_delivery_polls(cx: &mut gpui::TestAppContext) {
    cx.update(app::init);
    cx.executor().allow_parking();
    let fixture = gated_poll();
    let (view, cx) = cx.add_window_view(fixture_app);
    let tab = view.update(cx, |app, cx| {
        app.account = Some(fixture.account.clone());
        app.open_local_chat(live(), Some("Keep my draft".into()), cx);
        let tab = app.active_tab;
        let chat = app.synced.chats.get_mut(&tab).unwrap();
        chat.outbox.seed_receipt(command("queued").command_id, vec![]);
        assert_eq!(chat.poll_generation, 0, "offline open must not poll");
        app.offline = false;
        cx.notify();
        tab
    });
    draw(cx);
    assert!(cx.debug_bounds("loading-screen").is_none());
    let queued = cx.debug_bounds("computer-queued-0").expect("a retained send must stay visible");
    assert!(cx.debug_bounds("retry-connection").is_none());
    cx.dispatcher.run_until_parked();
    cx.executor().advance_clock(SLOW_AFTER);
    draw(cx);
    assert!(cx.debug_bounds("loading-screen").is_none());
    let retry = cx.debug_bounds("retry-connection").unwrap();
    assert!(cx.debug_bounds("computer-queued-0").unwrap().bottom() <= retry.top());
    assert!(retry.bottom() <= cx.debug_bounds("chat-composer").unwrap().top());
    tap(cx, "retry-connection");
    pump_until(cx, |_| fixture.started.load(Ordering::SeqCst) == 3);
    view.read_with(cx, |app, _| assert_eq!(app.synced.chats[&tab].poll_generation, 1));
    draw(cx);
    assert_eq!(cx.debug_bounds("computer-queued-0"), Some(queued), "retry does not hide the receipt");
    assert!(cx.debug_bounds("retry-connection").is_none());
    fixture.status.send(()).unwrap();
    fixture.history.send(()).unwrap();
    pump_until(cx, |cx| {
        view.update(cx, |app, _| {
            app.synced.chats[&tab].outbox.pending().is_none() && app.session.transcript.len() == 1
        })
    });
    view.update(cx, |app, cx| {
        assert_eq!(app.session.phase, ConnectionPhase::Connected);
        assert_eq!(app.session.transcript[0].text, "Network rewrite");
        assert_eq!(app.composer.read(cx).text(), "Keep my draft");
        assert!(app.connection.is_none(), "local reconnect must not attach SSH");
        app.offline = true;
        app.synced.chats.get_mut(&tab).unwrap().poll_generation += 1;
    });
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.dispatcher.run_until_parked();
    fixture.server.join().unwrap();
}

#[gpui::test]
fn compact_computer_advice_keeps_the_send_destination_visible(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::mount;
    use crate::notify::PushEvent::NetworkUnavailable;
    use gpui::{px, size};

    let _settings = crate::system::settings_fixture(1.6, true, true);
    let (view, cx) = mount(cx);
    cx.simulate_resize(size(px(320.), px(568.)));
    let photo = jcode_mobile_core::SessionImage::new("image/png", vec![1, 2, 3]);
    view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        app.open_local_chat(live(), Some("Unsent".into()), cx);
        app.apply_local_poll(app.active_tab, snapshot(true, false, "Cached answer"), None);
        app.attach.pending.push(photo.clone());
        cx.notify();
    });
    tap(cx, "composer-input");
    draw(cx);
    let input = cx.debug_bounds("composer-input").unwrap();
    let remove = cx.debug_bounds("attachment-0").unwrap();
    view.update(cx, |app, cx| {
        app.apply_local_poll(app.active_tab, snapshot(false, false, "Cached answer"), None);
        assert!(app.local_chat_cloud_failover(&app.session));
        cx.notify();
    });
    // A good read says the computer session is no longer live. Both the
    // elapsed time and the destination for a *new* send must still fit.
    for unavailable in [false, true, false] {
        view.update(cx, |app, cx| app.on_push(NetworkUnavailable(unavailable), cx));
        draw(cx);
        let line = cx.debug_bounds("chat-metadata").unwrap();
        let route = cx.debug_bounds("composer-sends-to-cloud").unwrap();
        let status = cx.debug_bounds("connection-status").unwrap();
        assert!(route.left() >= line.left() && route.right() < status.left());
        assert!(status.right() <= line.right(), "{status:?} clipped in {line:?}");
        assert!(status.bottom() <= px(568. - crate::sim_keyboard::HEIGHT));
        assert!(cx.debug_bounds("connection-advice").is_none());
        tap(cx, "connection-status");
        draw(cx);
        let help = cx.debug_bounds("connection-advice").unwrap();
        assert!(status.contains(&help.center()));
        assert_eq!(cx.debug_bounds("connection-status"), Some(status));
        assert_eq!(cx.debug_bounds("composer-sends-to-cloud"), Some(route));
        assert_eq!(cx.debug_bounds("composer-input"), Some(input));
        assert_eq!(cx.debug_bounds("attachment-0"), Some(remove));
    }
    cx.simulate_input("!");
    view.update(cx, |app, cx| {
        assert!(app.keyboard_up && app.auto_send.is_none() && !app.synced.submitting);
        assert_eq!(app.attach.pending, [photo]);
        let draft = app.composer.read(cx).text();
        assert!(draft.contains('!') && draft.replace('!', "") == "Unsent");
        app.apply_local_poll(app.active_tab, snapshot(true, false, "Cached answer"), None);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("connection-status").is_none());
    assert!(cx.debug_bounds("connection-advice").is_none());
    assert!(cx.debug_bounds("composer-sends-to-cloud").is_none());
}

#[gpui::test]
fn cached_computer_reader_stays_put_across_poll_loss_and_recovery(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::mount;
    use crate::notify::PushEvent;
    use gpui::{point, px, size};

    let _settings = crate::system::settings_fixture(1.6, true, true);
    let (view, cx) = mount(cx);
    cx.simulate_resize(size(px(320.), px(568.)));
    let answer = "Cached computer history.\n".repeat(80);
    let scroll = view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        app.open_local_chat(live(), Some("Unsent draft".into()), cx);
        app.apply_local_poll(app.active_tab, snapshot(true, false, &answer), None);
        app.follow = false;
        cx.notify();
        app.transcript_scroll.clone()
    });
    draw(cx);
    scroll.set_offset(point(px(0.), px(-180.)));
    draw(cx);
    let before = (scroll.bounds(), scroll.offset());
    let mut extent = scroll.max_offset();
    let editor = cx.debug_bounds("composer-input").unwrap();
    let jump = cx.debug_bounds("jump").unwrap();
    for step in ["failed GET", "path lost", "path returned", "history restored",
        "queued", "receipt timeout", "path lost", "path returned", "running", "done"] {
        view.update(cx, |app, cx| {
            let tab = app.active_tab;
            match step {
                "failed GET" => app.apply_local_poll(tab, Err("timeout".into()), None),
                "history restored" => app.apply_local_poll(tab, snapshot(true, false, &answer), None),
                "queued" => app.synced.chats.get_mut(&tab).unwrap().outbox.seed_receipt(command(step).command_id, vec![]),
                "receipt timeout" => {
                    app.apply_local_command(tab, Some(Err(mobile_sync::ReadFailure::Timeout)));
                }
                "running" | "done" => {
                    app.apply_local_command(tab, Some(Ok(command(step))));
                    assert!(app.receipt_outage(tab).is_none());
                    assert!(app.local_chat_ready(&app.session), "a healthy FIFO permits a follow-up");
                }
                _ => app.on_push(PushEvent::NetworkUnavailable(step == "path lost"), cx),
            }
            cx.notify();
        });
        draw(cx);
        // Enqueuing a distinct prompt adds a real transcript row. No
        // connection transition may move the reader or add another row.
        if step == "queued" {
            assert!(cx.debug_bounds("computer-queued-0").is_some());
            extent = scroll.max_offset();
        }
        assert_eq!((scroll.bounds(), scroll.offset()), before, "{step}");
        assert_eq!(scroll.max_offset(), extent, "{step}");
        let clear = matches!(step, "history restored" | "done");
        assert_eq!(cx.debug_bounds("connection-status").is_none(), clear, "{step}");
        assert!(cx.debug_bounds("connection-advice").is_none(), "stale help after {step}");
        if !clear {
            let poll = view.read_with(cx, |app, _| app.local_poll_generation());
            tap(cx, "connection-status");
            draw(cx);
            assert!(cx.debug_bounds("connection-advice").is_some());
            view.read_with(cx, |app, _| assert_eq!(poll, app.local_poll_generation()));
        }
        assert!(cx.debug_bounds("err").is_none(), "no duplicate error in the transcript: {step}");
        assert_eq!((scroll.bounds(), scroll.offset()), before, "{step}");
        assert_eq!(scroll.max_offset(), extent, "{step}");
        assert_eq!(cx.debug_bounds("composer-input"), Some(editor), "{step}");
        assert_eq!(cx.debug_bounds("jump"), Some(jump), "{step}");
        view.read_with(cx, |app, cx| {
            assert!(!app.follow && app.connection.is_none());
            assert_eq!(app.composer.read(cx).text(), "Unsent draft");
            if matches!(step, "queued" | "running") {
                let pending = app.link_notice(app.active_tab, &app.session).unwrap();
                assert_eq!(pending.title(), "Delivery pending");
                assert!(pending.since.is_none(), "a working receipt check isn't an outage");
                assert!(app.local_chat_ready(&app.session));
            }
        });
    }
    // A missing receipt is not a rejected delivery. The warning must
    // outlast a good transcript GET without overriding a failed one.
    view.update(cx, |app, cx| {
        use crate::app::connection_feedback::Kind;
        use mobile_sync::ReadFailure::{Missing, Unreachable};
        let tab = app.active_tab;
        app.synced.chats.get_mut(&tab).unwrap().outbox.seed_receipt(command("queued").command_id, vec![]);
        app.apply_local_poll(tab, Err("timeout".into()), None);
        app.apply_local_command(tab, Some(Err(Missing)));
        assert_eq!(app.link_notice(tab, &app.session).unwrap().kind, Kind::Relay(Unreachable));
        let first = app.receipt_outage(tab).unwrap();
        app.apply_local_poll(tab, snapshot(true, false, &answer), None);
        app.apply_local_command(tab, Some(Err(Missing)));
        let issue = app.link_notice(tab, &app.session).unwrap();
        assert_eq!(issue.kind, Kind::Receipt(Missing));
        assert_eq!(issue.since, Some(first.since));
        assert!(issue.title().starts_with("Receipt not found · "));
        assert!(!app.local_chat_ready(&app.session));
        assert!(!app.local_delivery_uncertain(&app.session));
        assert_eq!(app.session.phase, ConnectionPhase::Connected);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("err").is_none());
    assert!(cx.debug_bounds("connection-status").is_some());

    // The receipt and history loops finish independently. A later timeout
    // must not replace an actual rejection with a generic sync warning.
    tap(cx, "connection-status");
    draw(cx);
    assert!(cx.debug_bounds("connection-advice").is_some());
    view.update(cx, |app, cx| {
        let tab = app.active_tab;
        assert!(app.pending_computer_delivery(tab) && app.receipt_outage(tab).is_some());
        app.apply_local_command(tab, Some(Ok(command("failed"))));
        assert!(app.receipt_outage(tab).is_none());
        app.apply_local_tail(tab, Err(mobile_sync::ReadFailure::Timeout), None);
        assert_eq!(app.session.error_banner.as_deref(), Some("Desktop rejected message"));
        assert_eq!(app.composer.read(cx).text(), "Unsent draft");
        assert!(app.synced.chats[&tab].outbox.pending().is_none());
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("err").is_some());
    assert!(cx.debug_bounds("connection-status").is_some());
    assert!(cx.debug_bounds("connection-advice").is_none());
}

#[gpui::test]
fn production_poll_tasks_fence_late_auth_account_tab_and_poll_completions(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(app::init);
    // These tests intentionally mix deterministic foreground scheduling with
    // real loopback I/O, so permit cross-thread HTTP completion wakeups.
    cx.executor().allow_parking();
    let (view, cx) = cx.add_window_view(fixture_app);
    for fence in ["auth", "account", "tab", "poll"] {
        let fixture = gated_poll();
        let (tab, tasks) = view.update(cx, |app, cx| {
            app.offline = true;
            app.account = Some(fixture.account.clone());
            app.open_local_chat(live(), None, cx);
            let tab = app.active_tab;
            if !app.tab_order.contains(&tab) {
                app.tab_order.push(tab);
            }
            app.apply_local_poll(tab, snapshot(true, false, "Unchanged"), None);
            let sent = jcode_mobile_core::SessionImage::new("image/jpeg", vec![7]);
            app.attach.pending = vec![sent.clone()];
            let chat = app.synced.chats.get_mut(&tab).unwrap();
            chat.outbox = Default::default();
            chat.outbox.seed_receipt(command("queued").command_id, vec![sent]);
            app.offline = false;
            (tab, app.local_chat_poll_tasks(tab, None, cx))
        });
        pump_until(cx, |_| fixture.started.load(Ordering::SeqCst) == 3);
        view.update(cx, |app, _| {
            match fence {
                "auth" => app.auth_generation += 1,
                "account" => app.account.as_mut().unwrap().api_key = "different-account".into(),
                "tab" => app.tab_order.retain(|id| *id != tab),
                "poll" => app.synced.chats.get_mut(&tab).unwrap().poll_generation += 1,
                _ => unreachable!(),
            }
            app.offline = true;
        });
        cx.executor().advance_clock(SLOW_AFTER);
        view.read_with(cx, |app, _| assert_eq!(app.session.link_health, LinkHealth::Healthy, "{fence}"));
        fixture.status.send(()).unwrap();
        fixture.history.send(()).unwrap();
        // Await both real production loop tasks. Both HTTP completions have
        // reached the guarded apply point before checking for stale mutation.
        finish_tasks(cx, tasks);
        fixture.server.join().unwrap();
        view.update(cx, |app, _| {
            assert_eq!(
                app.synced.chats[&tab].outbox.pending(),
                Some(command("queued").command_id.as_str()),
                "{fence}"
            );
            assert_eq!(app.synced.chats[&tab].outbox.receipt_images(), 1, "{fence}");
            assert_eq!(app.attach.pending.len(), 1, "{fence}");
            assert_eq!(app.session.transcript[1].text, "Unchanged", "{fence}");
            assert!(app.session.error_banner.is_none(), "{fence}");
            if !app.tab_order.contains(&tab) {
                app.tab_order.push(tab);
            }
        });
    }
}
