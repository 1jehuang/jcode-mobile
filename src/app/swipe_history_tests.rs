use super::*;
use crate::app::navigation_coverage::{draw, mount};
use gpui::{
    Entity, ScrollDelta, ScrollWheelEvent, TestAppContext, TouchPhase::*, VisualTestContext, point,
};
use serde_json::json;
use std::io::{BufRead, BufReader, Write};

fn pan(phase: gpui::TouchPhase, dx: f32, dy: f32) -> ScrollWheelEvent {
    ScrollWheelEvent {
        position: point(px(220.), px(300.)),
        delta: ScrollDelta::Pixels(point(px(dx), px(dy))),
        modifiers: Default::default(),
        touch_phase: phase,
    }
}

// A real tail endpoint. Record every request, not just the one expected to win.
fn with_windows(
    cx: &mut TestAppContext,
    run: impl FnOnce(&Entity<MobileApp>, &mut VisualTestContext),
) -> Vec<String> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        let mut requests = Vec::new();
        while stopped.try_recv() == Err(std::sync::mpsc::TryRecvError::Empty) {
            let (mut socket, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut lines = BufReader::new(&socket).lines().map(Result::unwrap);
            let request = lines.next().unwrap();
            let id = request
                .strip_prefix("GET /v1/mobile/sessions/")
                .unwrap()
                .strip_suffix("?after_seq=-1&tail=1&prompt_hint=1 HTTP/1.1")
                .unwrap();
            assert!(
                lines
                    .take_while(|line| !line.is_empty())
                    .any(|line| line
                        .eq_ignore_ascii_case("Authorization: Bearer navigation-fixture"))
            );
            requests.push(id.to_owned());
            let mut body = json!({
                "session":{"session_id":id,"source":"local","host":"Laptop","live":true,"busy":true},
                "messages":[{"seq":9,"role":"assistant","text":format!("answer from {id}")}],
                "more":id == "far",
            });
            if id != "far" {
                body["older"] = true.into();
                body["unchanged"] = false.into();
                body["revision"] = "a".repeat(64).into();
            }
            let body = body.to_string();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
        requests
    });
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.account.as_mut().unwrap().api_base = base;
        app.session.session_id = Some("active".into());
        app.session.transcript = (0..32)
            .map(|id| jcode_mobile_core::TranscriptEntry {
                id,
                role: jcode_mobile_core::Role::Assistant,
                text: format!("active transcript {id}"),
                reasoning: String::new(),
                tool_calls: vec![],
                is_streaming: false,
                is_queued: false,
            })
            .collect();
        app.composer
            .update(cx, |input, cx| input.set_text("keep writing", cx));
        for id in ["previous", "next", "far"] {
            app.seed_startup_local(
                &serde_json::from_value(json!({
                    "session_id":id, "source":"local", "host":"Laptop", "live":true
                }))
                .unwrap(),
                cx,
            );
        }
        app.tab_order.swap(0, 1);
        assert_eq!(app.tab_order, [1, 0, 2, 3]);
        for p in &app.parked {
            p.scroll.set_offset(point(px(0.), px(-37.)));
        }
        app.follow = false;
        app.offline = false;
        cx.notify();
    });
    draw(cx);
    view.update(cx, |app, cx| {
        app.transcript_scroll.set_offset(point(px(0.), px(-88.)));
        cx.notify();
    });
    draw(cx);
    run(&view, cx);
    cx.run_until_parked();
    drop(stop);
    server.join().unwrap()
}

#[gpui::test]
fn swipe_shows_real_local_rows_before_lift_both_ways(cx: &mut TestAppContext) {
    let requests = with_windows(cx, |view, cx| {
        let active = view.read_with(cx, |app, _| app.session.clone());
        for (dx, tab, selector, answer) in [
            (-8., 2, "panel-preview-2", "answer from next"),
            (8., 1, "panel-preview-1", "answer from previous"),
        ] {
            cx.simulate_event(pan(Started, 0., 0.));
            cx.simulate_event(pan(Moved, dx, 0.));
            cx.run_until_parked();
            draw(cx);
            let panel = cx
                .debug_bounds(selector)
                .expect("visible on the first small drag");
            assert!(panel.right() > px(0.) && panel.left() < px(390.));
            assert!(cx.debug_bounds("preview-transcript").is_some());
            view.read_with(cx, |app, cx| {
                assert!(
                    app.swipe.finger_down() && !app.swipe.active,
                    "before direction lock"
                );
                assert_eq!(app.active_tab, 0);
                assert_eq!(app.session, active);
                assert_eq!(app.composer.read(cx).text(), "keep writing");
                assert!(!app.follow);
                assert_eq!(app.transcript_scroll.offset().y, px(-88.));
                let p = app.parked.iter().find(|p| p.id == tab).unwrap();
                assert!(p.lazy_startup && p.connection.is_none());
                assert_eq!(p.session.transcript[0].text, answer);
                assert!(matches!(
                    p.session.phase,
                    ConnectionPhase::Provisioning { .. }
                ));
                assert!(!p.session.is_processing && p.session.error_banner.is_none());
                assert_eq!(p.scroll.offset().y, px(-37.));
                assert_eq!(app.synced.chats[&tab].poll_generation, 0);
                assert!(!app.has_local_history(3));
            });
            if tab == 2 {
                cx.simulate_event(pan(Cancelled, 0., 0.));
                draw(cx);
            }
        }
        view.update(cx, |app, cx| {
            app.offline = true; // Stop at focus, without starting a normal poll.
            app.panel_wheel(&pan(Moved, 120., 0.), cx);
            app.panel_wheel(&pan(Ended, 0., 0.), cx);
            assert_eq!(app.active_tab, 1);
            assert_eq!(app.session.transcript[0].text, "answer from previous");
        });
    });
    assert_eq!(requests, ["next", "previous"]);
}

#[gpui::test]
fn busy_neighbor_has_a_clock_before_lift_without_starting_a_poll(cx: &mut TestAppContext) {
    let requests = with_windows(cx, |view, cx| {
        view.update(cx, |app, _| {
            // The inert preview contains only assistant text. The matching
            // running agent, not the first swipe frame, supplies its start.
            let now = crate::app::sidebar::now_ms() / 1000;
            app.synced.chats.get_mut(&2).unwrap().session.busy = true;
            app.agents_status = Some(serde_json::from_value(json!({
                "running":1, "waiting":0, "errored":0, "updatedAt":now,
                "items":[{"id":"next", "title":"Test", "origin":"Laptop", "state":"running", "since":now - 135}]
            })).unwrap());
            app.parked
                .iter_mut()
                .find(|p| p.id == 2)
                .unwrap()
                .session
                .is_processing = true;
        });
        assert!(cx.debug_bounds("activity-elapsed").is_none());
        cx.simulate_event(pan(Started, 0., 0.));
        cx.simulate_event(pan(Moved, -90., 0.));
        cx.run_until_parked();
        draw(cx);
        let clock = cx.debug_bounds("activity-elapsed").unwrap();
        let panel = cx.debug_bounds("panel-preview-2").unwrap();
        assert!(panel.contains(&clock.center()) && clock.right() < px(390.));
        view.read_with(cx, |app, _| {
            assert_eq!(app.active_tab, 0);
            assert_eq!(app.synced.chats[&2].poll_generation, 0);
        });
        cx.simulate_event(pan(Cancelled, 0., 0.));
    });
    assert_eq!(requests, ["next"]);
}

#[gpui::test]
fn swipe_cancellation_vertical_lock_and_rapid_reversals_scope_the_read(cx: &mut TestAppContext) {
    let requests = with_windows(cx, |view, cx| {
        let input = cx.debug_bounds("composer-input").unwrap().center();
        view.update(cx, |app, cx| {
            for position in [point(px(20.), px(300.)), input] {
                let mut start = pan(Started, 0., 0.);
                start.position = position;
                app.panel_wheel(&start, cx);
                app.panel_wheel(&pan(Moved, 9., 0.), cx);
                assert!(!app.swipe.dragging() && !app.swipe_reads.pending(1));
                app.panel_wheel(&pan(Cancelled, 0., 0.), cx);
            }
            app.panel_wheel(&pan(Started, 0., 0.), cx);
            app.panel_wheel(&pan(Moved, -9., 0.), cx);
            assert!(app.swipe_reads.pending(2));
            app.panel_wheel(&pan(Moved, 0., 30.), cx);
            app.panel_wheel(&pan(Moved, 180., 0.), cx);
            assert!(
                !app.swipe.dragging(),
                "a peek must not steal vertical scrolling"
            );
            app.panel_wheel(&pan(Ended, 0., 0.), cx);
            app.panel_wheel(&pan(Started, 0., 0.), cx);
            app.panel_wheel(&pan(Moved, 150., 0.), cx);
            app.panel_wheel(&pan(Cancelled, 0., 0.), cx);
            assert!(!app.history_preview_visible(1));
        });
        cx.run_until_parked();
        view.update(cx, |app, cx| {
            assert!(app.parked.iter().all(|p| p.session.transcript.is_empty()));
            app.panel_wheel(&pan(Started, 0., 0.), cx);
            app.panel_wheel(&pan(Moved, -45., 0.), cx);
            for _ in 0..16 {
                app.panel_wheel(&pan(Moved, 90., 0.), cx);
                app.panel_wheel(&pan(Moved, -90., 0.), cx);
            }
            assert!(app.swipe_reads.pending(1) && app.swipe_reads.pending(2));
            assert!(!app.swipe_reads.pending(3));
        });
        cx.run_until_parked();
        view.update(cx, |app, cx| {
            assert!(app.has_local_history(2) && !app.has_local_history(1));
            app.panel_wheel(&pan(Cancelled, 0., 0.), cx);
            assert_eq!(app.active_tab, 0);
            assert_eq!(app.composer.read(cx).text(), "keep writing");
            assert!(
                app.synced
                    .chats
                    .values()
                    .all(|chat| chat.poll_generation == 0)
            );
            app.offline = true;
        });
    });
    assert_eq!(requests, ["next"]);
}

#[gpui::test]
fn swipe_never_walks_legacy_pages_or_retries_each_frame(cx: &mut TestAppContext) {
    let requests = with_windows(cx, |view, cx| {
        view.update(cx, |app, cx| {
            app.tab_order.swap(2, 3);
            app.panel_wheel(&pan(Started, 0., 0.), cx);
        });
        for _ in 0..8 {
            cx.simulate_event(pan(Moved, -10., 0.));
            cx.run_until_parked();
            draw(cx);
        }
        view.update(cx, |app, cx| {
            let far = app.tab_session(3).unwrap();
            assert!(far.transcript.is_empty() && far.error_banner.is_none());
            assert!(matches!(far.phase, ConnectionPhase::Provisioning { .. }));
            app.panel_wheel(&pan(Cancelled, 0., 0.), cx);
            app.offline = true;
        });
    });
    assert_eq!(requests, ["far"]);
}
