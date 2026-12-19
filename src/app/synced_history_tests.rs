use super::*;
use crate::app::navigation_coverage::{draw, mount, tap};
use gpui::{TestAppContext, VisualTestContext, point};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

fn live() -> SyncedSession {
    serde_json::from_value(json!({"session_id":"paged", "source":"local", "live":true})).unwrap()
}

fn rows(range: std::ops::Range<u64>) -> Value {
    Value::Array(range.map(|i| json!({
        "seq":i, "role":"assistant", "text":format!("Message {i}: {}", "An answer with variable wrapping. ".repeat(2 + i as usize % 7))
    })).collect())
}

fn page(first: u64, end: u64) -> Value {
    json!({"session":{"session_id":"paged", "source":"local", "live":true, "message_count":22818},
        "messages":rows(first..end), "revision":"a".repeat(64), "more":false, "older":first>0,"unchanged":false})
}

fn tail(first: u64, end: u64) -> Tail {
    TranscriptWindow {
        session: live(),
        messages: Some(serde_json::from_value(rows(first..end)).unwrap()),
        older: first > 0,
        revision: Some("a".repeat(64)),
        prior_prompt: None,
    }
    .into()
}

fn requests(
    replies: Vec<(String, Value)>,
) -> (String, Arc<AtomicUsize>, std::thread::JoinHandle<()>) {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let base = format!("http://{}/v1", server.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let thread = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(20);
        for (query, reply) in replies {
            let mut stream = loop {
                assert!(
                    Instant::now() < deadline,
                    "missing fixture request for {query}"
                );
                match server.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(1))
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut lines = BufReader::new(&stream).lines().map(Result::unwrap);
            assert_eq!(
                lines.next().unwrap(),
                format!("GET /v1/mobile/sessions/paged?{query} HTTP/1.1")
            );
            let headers: Vec<_> = lines.take_while(|s| !s.is_empty()).collect();
            assert!(
                headers
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case("Authorization: Bearer navigation-fixture"))
            );
            seen.fetch_add(1, Ordering::SeqCst);
            let status = if reply.get("error").is_some() {
                503
            } else {
                200
            };
            let body = reply.to_string();
            write!(stream,"HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    (base, count, thread)
}

fn pump(cx: &mut VisualTestContext, mut done: impl FnMut(&mut VisualTestContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.dispatcher.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "expected network completion");
        std::thread::sleep(Duration::from_millis(1));
    }
}

const TAIL: &str = "after_seq=-1&tail=1&prompt_hint=1";

#[gpui::test]
fn pinned_number_survives_a_sliding_tail_and_restored_prompt(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let mut messages = rows(0..64);
    for seq in [0, 7, 16] {
        messages[seq] = json!({"seq":seq,"role":"user","text":"Why does the test fail?"});
    }
    messages[5] = json!({"seq":5,"role":"user","text":"<system-reminder>hidden"});
    let tab = view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        let mut first = tail(0, 64);
        first.snapshot =
            Some(SyncedPages::default().prepend(serde_json::from_value(messages).unwrap(), false));
        app.apply_local_tail(tab, Ok(first), None);
        cx.notify();
        tab
    });
    draw(cx);
    assert!(cx.debug_bounds("pinned-prompt-16-3").is_some());
    for first in [20, 22] {
        view.update(cx, |app, cx| {
            let mut current = tail(first, first + 64);
            current.snapshot.as_mut().unwrap().pages.prior_prompt =
                Some(mobile_sync::PriorPrompt {
                    seq: 16,
                    text: "Why does the test fail?".into(),
                });
            app.apply_local_tail(tab, Ok(current), None);
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("pinned-earlier-16").is_some());
        assert!(cx.debug_bounds("prompt-preview-3").is_some());
    }
    view.update(cx, |app, cx| {
        let mut restored = rows(16..80);
        restored[0] = json!({"seq":16,"role":"user","text":"Why does the test fail?"});
        let mut current = tail(16, 80);
        current.snapshot =
            Some(SyncedPages::default().prepend(serde_json::from_value(restored).unwrap(), true));
        app.apply_local_tail(tab, Ok(current), None);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("pinned-prompt-16-3").is_some());
}

#[gpui::test]
fn pinned_prompt_outside_the_window_loads_the_real_user_row(cx: &mut TestAppContext) {
    let mut intermediate = page(20, 25);
    intermediate["prior_prompt"] = json!({"seq": 12, "text": "What changed?"});
    let mut previous = page(0, 20);
    previous["messages"][0] = json!({"seq":0,"role":"user","text":"Run the tests."});
    previous["messages"][3] = json!({"seq":3,"role":"user","text":"<system-reminder>hidden"});
    previous["messages"][7] = json!({"seq":7,"role":"user","text":"Fix the failure."});
    previous["messages"][12] = json!({"seq":12,"role":"user","text":"What changed? Show details."});
    let (base, seen, server) = requests(vec![
        (format!("{TAIL}&before_seq=25"), intermediate),
        (format!("{TAIL}&before_seq=20"), previous),
    ]);
    let (view, cx) = mount(cx);
    let tab = view.update(cx, |app, cx| {
        app.account.as_mut().unwrap().api_base = base;
        app.open_local_chat(live(), Some("keep draft".into()), cx);
        app.offline = false;
        let tab = app.active_tab;
        let mut current = tail(25, 89);
        current.snapshot.as_mut().unwrap().pages.prior_prompt = Some(mobile_sync::PriorPrompt {
            seq: 12,
            text: "What changed?".into(),
        });
        app.apply_local_tail(tab, Ok(current), None);
        cx.notify();
        tab
    });
    draw(cx);
    assert!(cx.debug_bounds("entry-12").is_none());
    tap(cx, "pinned-earlier-12");
    pump(cx, |cx| {
        view.read_with(cx, |app, _| app.session.transcript[0].id == 12)
    });
    draw(cx);
    let inline = cx.debug_bounds("entry-12").unwrap();
    assert!(cx.debug_bounds("notice-12").is_none());
    assert!(cx.debug_bounds("pinned-earlier-12").is_none());
    view.read_with(cx, |app, cx| {
        assert!(app.prior_prompt(tab).is_none());
        assert_eq!(
            app.session.transcript[0].text,
            "What changed? Show details."
        );
        assert_eq!(app.session.transcript.len(), 89 - 12);
        assert_eq!(app.composer.read(cx).text(), "keep draft");
        assert!((inline.top() - app.transcript_scroll.bounds().top() - px(12.)).abs() <= px(1.));
    });
    tap(cx, "jump");
    draw(cx);
    // Jumping past other prompts in the same fetched page must still count
    // them, without counting the hidden reminder or changing the scroll anchor.
    assert!(cx.debug_bounds("pinned-prompt-12-3").is_some());
    server.join().unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 2);
}

#[gpui::test]
fn synced_history_is_not_a_disconnect_and_only_live_sessions_accept_commands(
    cx: &mut TestAppContext,
) {
    let mut saved = page(0, 3);
    saved["session"]["live"] = json!(false);
    let hit = format!("{TAIL}&if_window={}", "a".repeat(64));
    let (base, seen, server) = requests(vec![
        (TAIL.into(), saved),
        (hit.clone(), json!({"error":{"message":"test outage"}})),
        (
            hit,
            json!({
                "session":{"session_id":"paged","source":"local","live":true},
                "revision":"a".repeat(64),"older":false,"unchanged":true,"more":false,"messages":[]
            }),
        ),
    ]);
    cx.executor().allow_parking();
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.account.as_mut().unwrap().api_base = base;
        app.offline = false;
        let mut row = live();
        row.live = false;
        app.open_local_chat(row, Some("keep draft".into()), cx);
        assert!(!app.local_chat_ready(&app.session));
        assert!(!app.local_chat_cloud_failover(&app.session));
    });
    pump(cx, |cx| {
        view.read_with(cx, |app, _| app.session.transcript.len() == 3)
    });
    draw(cx);
    let buffer = view.read_with(cx, |app, _| {
        assert_eq!(app.session.phase, ConnectionPhase::Connected);
        assert!(app.session.error_banner.is_none());
        assert!(!app.computer_session(app.active_tab).unwrap().can_message());
        assert!(app.local_chat_cloud_failover(&app.session));
        app.session.transcript.as_ptr()
    });
    assert!(cx.debug_bounds("connection-status").is_none());
    assert!(cx.debug_bounds("err").is_none());
    assert!(cx.debug_bounds("composer-sends-to-cloud").is_some());

    // A previous transfer may still be in flight or awaiting confirmation.
    // Neither case should advertise a destination that can't accept a send.
    for submitting in [true, false] {
        view.update(cx, |app, cx| {
            app.synced.submitting = submitting;
            app.synced.uncertain_submission = !submitting;
            assert!(!app.local_chat_ready(&app.session));
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("composer-sends-to-cloud").is_none());
    }
    view.update(cx, |app, cx| {
        app.synced.uncertain_submission = false;
        app.reconnect_local_chat(cx);
        assert!(!app.local_chat_cloud_failover(&app.session));
        assert!(!app.local_chat_ready(&app.session));
    });
    pump(cx, |cx| {
        view.read_with(cx, |app, _| {
            app.session.phase == ConnectionPhase::Disconnected
        })
    });
    draw(cx);
    assert!(cx.debug_bounds("connection-status").is_some());
    assert!(cx.debug_bounds("composer-sends-to-cloud").is_none());
    view.update(cx, |app, cx| {
        assert!(app.session.error_banner.is_some());
        assert!(!app.local_chat_cloud_failover(&app.session));
        assert!(!app.local_chat_ready(&app.session));
        app.send_draft(cx);
        assert!(!app.synced.submitting);
    });

    cx.executor().advance_clock(Duration::from_secs(2));
    pump(cx, |cx| {
        view.read_with(cx, |app, _| app.session.phase == ConnectionPhase::Connected)
    });
    draw(cx);
    assert!(cx.debug_bounds("connection-status").is_none());
    assert!(cx.debug_bounds("composer-sends-to-cloud").is_none());
    view.update(cx, |app, cx| {
        assert!(app.computer_session(app.active_tab).unwrap().can_message());
        assert!(!app.local_chat_cloud_failover(&app.session));
        assert!(app.local_chat_ready(&app.session));
        assert!(app.session.error_banner.is_none());
        assert_eq!(app.session.transcript.as_ptr(), buffer);
        assert_eq!(app.composer.read(cx).text(), "keep draft");
        app.auth_generation += 1;
        app.offline = true;
    });
    server.join().unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 3);
}

#[gpui::test]
fn earlier_history_prefetch_retries_preserves_position_and_jumps_to_new_tail(
    cx: &mut TestAppContext,
) {
    let older = format!("{TAIL}&before_seq=25");
    let (base, seen, server) = requests(vec![
        (older.clone(), json!({"error":{"message":"test outage"}})),
        (older, page(0, 25)),
    ]);
    let (view, cx) = mount(cx);
    let tab = view.update(cx, |app, cx| {
        app.account.as_mut().unwrap().api_base = base;
        app.open_local_chat(live(), Some("keep draft".into()), cx);
        app.offline = false;
        let tab = app.active_tab;
        app.apply_local_tail(tab, Ok(tail(25, 89)), None);
        cx.notify();
        tab
    });
    draw(cx);
    assert!(cx.debug_bounds("entry-88").is_some());
    view.update(cx, |app, cx| {
        app.follow = false;
        app.stream_motion.release(&app.transcript_scroll);
        app.transcript_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    });
    draw(cx);
    let anchor = cx.debug_bounds("entry-25").unwrap();
    assert_eq!(
        cx.debug_bounds("earlier-history").unwrap().size.height,
        px(44.)
    );
    pump(cx, |cx| {
        view.read_with(cx, |app, _| app.synced.chats[&tab].history.retry)
    });
    draw(cx);
    assert_eq!(seen.load(Ordering::SeqCst), 1, "no automatic retry loop");
    view.read_with(cx, |app, _| {
        assert_eq!(app.session.phase, ConnectionPhase::Connected);
        assert_eq!(app.session.transcript.len(), 64);
        assert!(app.session.error_banner.is_none());
    });
    tap(cx, "earlier-history");
    pump(cx, |cx| {
        view.read_with(cx, |app, _| app.session.transcript.len() == 89)
    });
    draw(cx);
    assert_eq!(cx.debug_bounds("entry-25"), Some(anchor));
    assert!(cx.debug_bounds("earlier-history").is_none());
    view.update(cx, |app, cx| {
        assert!(!app.follow);
        assert_eq!(app.session.transcript[0].id, 0);
        app.apply_local_tail(tab, Ok(tail(125, 189)), None);
        assert!(app.local_tail_waiting());
        assert_eq!(app.session.transcript[0].id, 0);
        cx.notify();
    });
    draw(cx);
    assert_eq!(cx.debug_bounds("entry-25"), Some(anchor));
    tap(cx, "jump");
    draw(cx);
    view.read_with(cx, |app, cx| {
        assert!(app.follow && !app.local_tail_waiting());
        assert_eq!(app.composer.read(cx).text(), "keep draft");
        assert_eq!(app.session.transcript.len(), 64);
        assert_eq!(app.session.transcript.last().unwrap().id, 188);
        assert_eq!(
            -app.transcript_scroll.offset().y,
            app.transcript_scroll.max_offset().y
        );
    });
    server.join().unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 2);
}

#[gpui::test]
fn synced_latest_age_tracks_deferred_replies_while_reading_back(cx: &mut TestAppContext) {
    const NOW: u64 = 1_735_689_720_000; // 2025-01-01T00:02:00Z
    let mut messages = rows(0..66);
    messages[63]["role"] = json!("user");
    messages[64]["created_at"] = json!("2025-01-01T00:00:00Z");
    messages[65]["created_at"] = json!("2025-01-01T00:01:00Z");
    let messages: Vec<mobile_sync::SyncedMessage> = serde_json::from_value(messages).unwrap();
    let window = |first: usize, unchanged: bool| TranscriptWindow {
        session: live(),
        messages: (!unchanged).then(|| messages[first..first + 64].to_vec()),
        older: first > 0,
        revision: Some(format!("{first:064x}")),
        prior_prompt: None,
    };

    let (view, cx) = mount(cx);
    let tab = view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let mut initial = window(0, false);
        initial.session.busy = true;
        app.apply_local_tail(app.active_tab, Ok(initial.into()), None);
        cx.notify();
        app.active_tab
    });
    draw(cx);
    view.update(cx, |app, cx| {
        app.follow = false;
        app.stream_motion.release(&app.transcript_scroll);
        app.transcript_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    });
    draw(cx);
    let anchor = cx.debug_bounds("entry-0").unwrap();
    view.read_with(cx, |app, _| {
        assert_eq!(
            MobileApp::jump_status_at(&app.session, NOW),
            ("Working".into(), None)
        );
    });

    for (first, unchanged, label) in [
        (1, false, "Latest · 2m ago"),
        (2, false, "Latest · 1m ago"),
        (2, true, "Latest · 1m ago"),
    ] {
        view.update(cx, |app, cx| {
            let changed = app.apply_local_tail(tab, Ok(window(first, unchanged).into()), None);
            assert_eq!(changed, !unchanged);
            assert!(!app.follow && app.local_tail_waiting());
            assert_eq!(app.session.transcript.last().unwrap().id, 63);
            assert_eq!(
                MobileApp::jump_status_at(&app.session, NOW),
                (label.into(), Some(NOW + 60_000))
            );
            if changed {
                cx.notify();
            }
        });
        draw(cx);
        assert!(cx.debug_bounds("jump").is_some());
        assert_eq!(cx.debug_bounds("entry-0"), Some(anchor));
    }
}

#[gpui::test]
fn earlier_history_starts_before_the_edge_and_keeps_the_visible_row(cx: &mut TestAppContext) {
    let (base, seen, server) = requests(vec![(format!("{TAIL}&before_seq=32"), page(0, 32))]);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.account.as_mut().unwrap().api_base = base;
        app.open_local_chat(live(), None, cx);
        app.offline = false;
        app.apply_local_tail(app.active_tab, Ok(tail(32, 96)), None);
        cx.notify();
    });
    draw(cx);
    assert_eq!(seen.load(Ordering::SeqCst), 0);
    let viewport = view.update(cx, |app, cx| {
        app.follow = false;
        let scroll = &app.transcript_scroll;
        let viewport = scroll.bounds();
        scroll.set_offset(point(px(0.), px(-86.)));
        cx.notify();
        viewport
    });
    draw(cx);
    let anchor = cx.debug_bounds("entry-32").unwrap();
    assert!(anchor.top() < viewport.top() && anchor.bottom() > viewport.top());
    pump(cx, |cx| {
        view.read_with(cx, |app, _| app.session.transcript.len() == 96)
    });
    draw(cx);
    assert_eq!(cx.debug_bounds("entry-32"), Some(anchor));
    assert_eq!(seen.load(Ordering::SeqCst), 1);
    server.join().unwrap();
}

#[gpui::test]
fn short_history_fills_automatically_without_releasing_follow(cx: &mut TestAppContext) {
    let (base, seen, server) = requests(vec![
        (format!("{TAIL}&before_seq=26"), page(25, 26)),
        (format!("{TAIL}&before_seq=25"), page(0, 25)),
    ]);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.account.as_mut().unwrap().api_base = base;
        app.open_local_chat(live(), Some("Draft".into()), cx);
        app.offline = false;
        app.apply_local_tail(app.active_tab, Ok(tail(26, 27)), None);
        cx.notify();
    });
    pump(cx, |cx| {
        draw(cx);
        view.read_with(cx, |app, _| app.session.transcript.len() == 27)
    });
    draw(cx);
    view.read_with(cx, |app, cx| {
        assert!(app.follow);
        assert_eq!(app.composer.read(cx).text(), "Draft");
        assert_eq!(
            -app.transcript_scroll.offset().y,
            app.transcript_scroll.max_offset().y
        );
        assert!(app.transcript_scroll.max_offset().y > px(0.));
    });
    assert!(cx.debug_bounds("earlier-history").is_none());
    assert_eq!(seen.load(Ordering::SeqCst), 2);
    server.join().unwrap();
}

#[gpui::test]
fn one_window_to_first_draw_parked_idle_stops_and_focus_revalidates(cx: &mut TestAppContext) {
    let (base, seen, server) = requests(vec![
        (TAIL.into(), page(22754, 22818)),
        (
            format!("{TAIL}&if_window={}", "a".repeat(64)),
            json!({
                "session":{"session_id":"paged","source":"local","live":true,"busy":true},
                "revision":"a".repeat(64),"older":true,"unchanged":true,"more":false,"messages":[]
            }),
        ),
    ]);
    cx.executor().allow_parking();
    let (view, cx) = mount(cx);
    let started = Instant::now();
    let (origin, tab) = view.update(cx, |app, cx| {
        app.account.as_mut().unwrap().api_base = base;
        let origin = app.active_tab;
        app.offline = false;
        app.open_local_chat(live(), None, cx);
        assert!(app.opening_local_history());
        (origin, app.active_tab)
    });
    pump(cx, |cx| {
        view.read_with(cx, |app, _| app.session.transcript.len() == 64)
    });
    draw(cx);
    assert!(cx.debug_bounds("entry-22817").is_some());
    eprintln!(
        "computer history fixture: one GET, 64 of 22818 rows, GPUI through draw {:?}",
        started.elapsed()
    );
    assert_eq!(seen.load(Ordering::SeqCst), 1);
    let buffer = view.update(cx, |app, cx| {
        let h = &app.synced.chats[&tab].history;
        assert!(h.opened.is_none() && h.render_started.is_none());
        let ptr = app.session.transcript.as_ptr();
        app.focus_tab(origin, cx);
        ptr
    });
    cx.executor().advance_clock(Duration::from_secs(8));
    cx.dispatcher.run_until_parked();
    assert_eq!(seen.load(Ordering::SeqCst), 1);
    view.update(cx, |app, cx| app.focus_tab(tab, cx));
    pump(cx, |cx| {
        view.read_with(cx, |app, _| app.session.is_processing)
    });
    view.update(cx, |app, _| {
        assert_eq!(app.session.transcript.as_ptr(), buffer);
        assert_eq!(app.session.transcript.len(), 64);
        assert_eq!(app.synced.chats[&tab].poll_generation, 2);
        app.auth_generation += 1;
        app.offline = true;
    });
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.dispatcher.run_until_parked();
    server.join().unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 2);
}

#[gpui::test]
fn unchanged_messages_refresh_context_and_pinned_board_without_replacing_history(
    cx: &mut TestAppContext,
) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        assert!(app.apply_local_tail(tab, Ok(tail(40, 50)), None));
        let ptr = app.session.transcript.as_ptr();
        let mut row = live();
        row.context = Some(serde_json::from_value(json!({"runtime":"serverless", "execution_machine":"workstation", "repo":"project"})).unwrap());
        row.cwd = Some("/work/project/src".into());
        row.todos = Some(json!([{"id":"1", "content":"Next task", "priority":"high", "status":"in_progress"}]));
        assert!(app.apply_local_tail(tab, Ok(Tail::metadata(row.clone())), None));
        assert_eq!(app.session.todo_state.as_ref().unwrap().todos[0].content, "Next task");
        assert_eq!(app.session.working_dir, row.cwd);
        assert!(!app.apply_local_tail(tab, Ok(Tail::metadata(row.clone())), None));
        row.context.as_mut().unwrap().execution_machine = Some("Jcode Cloud".into());
        assert!(app.apply_local_tail(tab, Ok(Tail::metadata(row.clone())), None));
        assert_eq!(app.computer_session(tab).unwrap().context, row.context);
        row.todos = Some(json!([]));
        assert!(app.apply_local_tail(tab, Ok(Tail::metadata(row)), None));
        assert!(app.session.todo_state.as_ref().unwrap().todos.is_empty());
        assert_eq!(app.session.transcript.as_ptr(), ptr);
    });
}

#[gpui::test]
fn validated_hits_skip_redraw_and_recover_after_outage(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        assert!(app.apply_local_tail(tab, Ok(tail(40, 50)), None));
        let ptr = app.session.transcript.as_ptr();
        assert!(!app.apply_local_tail(tab, Ok(Tail::metadata(live())), None));
        assert!(app.apply_local_tail(tab, Err("network".into()), None));
        assert_eq!(app.session.phase, ConnectionPhase::Disconnected);
        assert!(app.apply_local_tail(tab, Ok(Tail::metadata(live())), None));
        assert_eq!(app.session.phase, ConnectionPhase::Connected);
        assert!(app.session.error_banner.is_none());
        assert_eq!(app.session.transcript.as_ptr(), ptr);
        let mut wrong = tail(51, 60);
        wrong.session.session_id = "other".into();
        app.apply_local_tail(tab, Ok(wrong), None);
        assert_eq!(app.session.transcript.as_ptr(), ptr);
        assert_eq!(app.synced.chats[&tab].history.pages.first_seq(), Some(40));
        app.apply_local_tail(tab, Ok(tail(0, 0)), None);
        assert!(app.session.transcript.is_empty());
    });
}

#[gpui::test]
fn abandoned_earlier_request_cannot_win_a_same_cursor_retry(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        app.apply_local_tail(tab, Ok(tail(30, 60)), None);
        let h = &mut app.synced.chats.get_mut(&tab).unwrap().history;
        assert!(h.begin_earlier(29).is_none());
        let first = h.begin_earlier(30).unwrap();
        assert!(h.begin_earlier(30).is_none());
        assert!(h.owns_earlier(first, 30));
        app.follow = true;
        app.resume_local_tail_if_following();
        let h = &mut app.synced.chats.get_mut(&tab).unwrap().history;
        let second = h.begin_earlier(30).unwrap();
        assert!(!h.owns_earlier(first, 30));
        assert!(h.owns_earlier(second, 30));
        assert!(app.earlier_preview_label(tab).is_some());
        assert!(app.earlier_preview_label(0).is_none());
    });
}
