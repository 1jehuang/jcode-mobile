//! Offline, hit-tested review gestures. Distances are finger travel, not wheel deltas.
use crate::app::{
    MobileApp,
    navigation_coverage::{draw, mount, swipe_chat, tap, touch_at},
};
use gpui::{
    Entity, TestAppContext, TouchPhase,
    TouchPhase::{Cancelled, Ended, Moved, Started},
    VisualTestContext, point, px,
};
use jcode_mobile_core::{ApiEvent, ConnectionOutput, Role, SessionState, TranscriptEntry};
use std::time::Duration;

#[path = "review_stack_tests.rs"]
mod stacks;

fn answer(id: u64, paragraphs: usize) -> TranscriptEntry {
    TranscriptEntry {
        id,
        role: Role::Assistant,
        text: format!("Answer {id}\n\n").repeat(paragraphs),
        reasoning: String::new(),
        tool_calls: vec![],
        is_streaming: false,
        is_queued: false,
    }
}

fn vertical(cx: &mut VisualTestContext, phase: TouchPhase, dy: f32) {
    touch_at(cx, 7, phase, point(px(195.), px(360. + dy)));
}

fn page(cx: &mut VisualTestContext, dy: f32) {
    vertical(cx, Started, 0.);
    vertical(cx, Moved, dy);
    vertical(cx, Ended, dy);
}

fn finish(session: &mut SessionState) {
    let session_id = session.session_id.clone().unwrap();
    session.apply(ConnectionOutput::Event(ApiEvent::TextDelta {
        session_id: session_id.clone(),
        text: "New reply".into(),
        message_id: None,
    }));
    session.apply(ConnectionOutput::Event(ApiEvent::TurnDone {
        session_id,
        pending_soft_interrupts: None,
    }));
    assert!(session.turn_finished_at_ms.is_some());
}

fn finger_tap(cx: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>) {
    touch_at(cx, 7, Started, at);
    touch_at(cx, 7, Ended, at);
}

#[gpui::test]
fn double_tap_toggles_review_on_text_and_transcript_space(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.transcript.push(answer(1, 1));
        app.composer
            .update(cx, |input, cx| input.set_text("Draft", cx));
        cx.notify();
    });
    draw(cx);
    let row = cx.debug_bounds("entry-1").unwrap();
    let text = row.origin + point(px(24.), px(12.));
    let space = point(px(195.), px(420.));
    assert!(!row.contains(&space));
    for (at, enabled) in [(text, true), (space, false), (space, true), (space, false)] {
        finger_tap(cx, at);
        assert_eq!(cx.debug_bounds("review-notice").is_some(), !enabled);
        finger_tap(cx, at + point(px(4.), px(1.)));
        assert_eq!(cx.debug_bounds("review-notice").is_some(), enabled);
        view.read_with(cx, |app, cx| {
            assert_eq!(app.doom_scrolling(), enabled);
            assert_eq!(app.composer.read(cx).text(), "Draft");
            assert!(app.feel.menu.is_none());
        });
    }
}

#[gpui::test]
fn review_taps_do_not_cross_a_control_overlay_or_scroll(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.transcript.push(answer(1, 3));
        app.session.error_banner = Some("Dismiss me".into());
        cx.notify();
    });
    draw(cx);
    // The error disappears under the first tap. The tap on the newly exposed
    // transcript must not complete a double tap with the dismissed control.
    let banner = cx.debug_bounds("err").unwrap().center();
    finger_tap(cx, banner);
    assert!(cx.debug_bounds("err").is_none());
    finger_tap(cx, banner);
    assert!(cx.debug_bounds("review-notice").is_none());
    let at = point(px(170.), px(420.));
    finger_tap(cx, at);
    wheel(cx, Started, 420., -32.);
    wheel(cx, Ended, 420., 0.);
    finger_tap(cx, at);
    assert!(cx.debug_bounds("review-notice").is_none());
    view.update(cx, |app, cx| {
        app.model_picker = true;
        cx.notify();
    });
    draw(cx);
    finger_tap(cx, at);
    view.read_with(cx, |app, _| assert!(!app.doom_scrolling()));
}

#[gpui::test]
fn review_pairs_belong_to_one_transcript_not_the_editor_or_notice(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.transcript.push(answer(1, 1));
        app.new_tab(cx);
        let mut notice = answer(2, 1);
        notice.role = Role::System;
        app.session.transcript.push(notice);
        app.focus_tab(0, cx);
    });
    draw(cx);
    let at = point(px(165.), px(350.));
    finger_tap(cx, at);
    view.update(cx, |app, cx| app.focus_tab(1, cx));
    draw(cx);
    finger_tap(cx, at);
    assert!(cx.debug_bounds("review-notice").is_none());
    for expanded in [true, false] {
        let at = cx.debug_bounds("notice-2").unwrap().center();
        finger_tap(cx, at);
        assert_eq!(cx.debug_bounds("notice-detail-2").is_some(), expanded);
        assert!(cx.debug_bounds("review-notice").is_none());
    }
    let composer = cx.debug_bounds("composer-input").unwrap().center();
    finger_tap(cx, composer);
    finger_tap(cx, composer);
    view.read_with(cx, |app, _| assert!(!app.doom_scrolling()));
}

#[gpui::test]
fn message_hold_toggles_review_and_double_tap_exits_single_chat(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.transcript.push(answer(1, 1));
        app.composer
            .update(cx, |input, cx| input.set_text("Keep me", cx));
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("review-notice").is_none());
    for enabled in [true, false, true] {
        let at = cx.debug_bounds("entry-1").unwrap().center();
        touch_at(cx, 1, Started, at);
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(501));
        cx.run_until_parked();
        draw(cx);
        touch_at(cx, 1, Ended, at);
        tap(cx, "msg-doom-scroll");
        view.read_with(cx, |app, _| {
            assert!(app.feel.menu.is_none(), "must not intercept the next touch");
            assert_eq!(app.doom_scrolling(), enabled);
        });
        draw(cx);
        assert_eq!(cx.debug_bounds("review-notice").is_some(), enabled);
    }

    // Both exceed the normal new-session threshold. Neither should create a tab.
    vertical(cx, Started, 0.);
    vertical(cx, Moved, 280.);
    view.read_with(cx, |app, _| assert!(!app.feel_reconnect_visible()));
    vertical(cx, Ended, 280.);
    swipe_chat(cx, 90., 370.); // Wrong direction cannot restore an Inbox session.
    finger_tap(cx, point(px(195.), px(360.)));
    finger_tap(cx, point(px(195.), px(360.)));
    draw(cx);
    assert!(cx.debug_bounds("review-notice").is_none());
    view.read_with(cx, |app, cx| {
        assert!(!app.doom_scrolling());
        assert_eq!(app.tab_order, [0]);
        assert_eq!(app.composer.read(cx).text(), "Keep me");
    });
}

const READERS: [(&str, f32); 3] = [("First\ndraft", -180.), ("Second", -240.), ("Third", -90.)];

fn readers(cx: &mut TestAppContext) -> (Entity<MobileApp>, &mut VisualTestContext) {
    let (view, cx) = mount(cx);
    for (draft, y) in READERS {
        view.update(cx, |app, cx| {
            app.session.transcript.push(answer(app.active_tab + 1, 60));
            app.composer
                .update(cx, |input, cx| input.set_text(draft, cx));
            app.follow = false;
            cx.notify();
        });
        draw(cx);
        view.update(cx, |app, cx| {
            assert!(app.transcript_scroll.max_offset().y > px(-y));
            app.transcript_scroll.set_offset(point(px(0.), px(y)));
            app.new_tab(cx);
        });
    }
    // Three distinct destinations distinguish up from down. Leave the last tab blank.
    view.update(cx, |app, cx| {
        app.focus_tab(0, cx);
        app.set_doom_scroll(true, cx);
    });
    draw(cx);
    (view, cx)
}

fn assert_reader(view: &Entity<MobileApp>, cx: &mut VisualTestContext, id: u64) {
    let (draft, y) = READERS[id as usize];
    view.read_with(cx, |app, cx| {
        assert_eq!(app.active_tab, id);
        assert_eq!(app.composer.read(cx).text(), draft);
        assert_eq!(app.transcript_scroll.offset().y, px(y));
        assert!(!app.follow);
    });
}

#[gpui::test]
fn double_tap_after_paging_returns_to_normal_scrolling(cx: &mut TestAppContext) {
    let (view, cx) = readers(cx);
    vertical(cx, Started, 0.);
    vertical(cx, Moved, -180.);
    vertical(cx, Ended, -180.);
    assert_reader(&view, cx, 1);
    for _ in 0..2 {
        finger_tap(cx, point(px(195.), px(360.)));
    }
    view.read_with(cx, |app, _| assert!(!app.doom_scrolling()));
    assert!(cx.debug_bounds("review-notice").is_none());
    assert_reader(&view, cx, 1);
    vertical(cx, Started, 0.);
    vertical(cx, Moved, -150.);
    vertical(cx, Ended, -150.);
    view.read_with(cx, |app, _| {
        assert_eq!(app.active_tab, 1);
        assert!(app.transcript_scroll.offset().y < px(READERS[1].1));
    });
}

#[gpui::test]
fn raw_down_and_up_preview_then_restore_each_reader(cx: &mut TestAppContext) {
    let (view, cx) = readers(cx);
    let top = view.read_with(cx, |app, _| app.transcript_scroll.bounds().top());
    for (from, dy, to, panel, row) in [
        (0, -195., 1, "panel-preview-1", "preview-entry-2"),
        (1, 195., 0, "panel-preview-0", "preview-entry-1"),
        (0, 195., 2, "panel-preview-2", "preview-entry-3"),
        (2, -195., 0, "panel-preview-0", "preview-entry-1"),
    ] {
        vertical(cx, Started, 0.);
        vertical(cx, Moved, dy);
        let preview = cx.debug_bounds(panel).expect("neighbor before lift");
        let exposed = if dy > 0. { top + px(60.) } else { px(780.) };
        assert!(
            preview.contains(&point(px(195.), exposed)),
            "{panel}: {preview:?}"
        );
        assert!(cx.debug_bounds(row).is_some());
        assert!(cx.debug_bounds("preview-composer").is_some());
        assert_reader(&view, cx, from);
        vertical(cx, Ended, dy);
        assert_reader(&view, cx, to);
        assert!(
            cx.debug_bounds("review-notice").is_none(),
            "paging must not replay entry"
        );
        view.read_with(cx, |app, _| assert!(app.doom_scrolling()));
    }
    view.read_with(cx, |app, _| assert_eq!(app.tab_order, [0, 1, 2, 3]));
}

#[gpui::test]
fn cancel_and_reversal_keep_the_reader_until_double_tap_restores_navigation(
    cx: &mut TestAppContext,
) {
    let (view, cx) = readers(cx);
    for (phase, dy) in [(Cancelled, -190.), (Ended, -25.)] {
        vertical(cx, Started, 0.);
        vertical(cx, Moved, -190.);
        assert!(cx.debug_bounds("panel-preview-1").is_some());
        if phase == Ended {
            vertical(cx, Moved, dy);
        }
        vertical(cx, phase, dy);
        assert_reader(&view, cx, 0);
    }
    swipe_chat(cx, 320., 265.);
    assert_reader(&view, cx, 0);
    finger_tap(cx, point(px(195.), px(360.)));
    finger_tap(cx, point(px(195.), px(360.)));
    draw(cx);
    vertical(cx, Started, 0.);
    vertical(cx, Moved, -160.);
    vertical(cx, Ended, -160.);
    view.read_with(cx, |app, _| {
        assert_eq!(app.active_tab, 0);
        assert!(app.transcript_scroll.offset().y < px(READERS[0].1 - 60.));
    });
    swipe_chat(cx, 320., 100.);
    assert_reader(&view, cx, 1);
}

#[gpui::test]
fn review_reserves_edge_drawer_and_input_camera(cx: &mut TestAppContext) {
    let (view, cx) = readers(cx);
    let input = cx.debug_bounds("composer-input").unwrap().center();
    let right = input + point(px(100.), px(0.));
    touch_at(cx, 8, Started, input);
    touch_at(cx, 8, Moved, right);
    touch_at(cx, 8, Ended, right);
    assert!(cx.debug_bounds("camera-pane").is_some());
    swipe_chat(cx, 20., 180.);
    view.read_with(cx, |app, _| {
        assert!(app.drawer_open && app.doom_scrolling())
    });
    assert_reader(&view, cx, 0);
}

#[gpui::test]
fn visiting_a_blank_editor_does_not_add_it_to_review(cx: &mut TestAppContext) {
    let (view, cx) = readers(cx);
    tap(cx, "tab-mark-3");
    draw(cx);
    view.read_with(cx, |app, _| assert_eq!(app.active_tab, 3));
    for (dy, to) in [(-180., 0), (180., 2), (-180., 0)] {
        vertical(cx, Started, 0.);
        vertical(cx, Moved, dy);
        vertical(cx, Ended, dy);
        assert_reader(&view, cx, to);
    }
}

#[gpui::test]
fn closing_an_overlay_does_not_adopt_its_pan_or_momentum(cx: &mut TestAppContext) {
    let (view, cx) = readers(cx);
    view.update(cx, |app, _| {
        app.drawer_open = true;
        app.drawer_t = 1.;
    });
    draw(cx);
    vertical(cx, Started, 0.);
    vertical(cx, Moved, 32.);
    view.update(cx, |app, _| {
        app.drawer_open = false;
        app.drawer_t = 0.;
    });
    draw(cx);
    vertical(cx, Moved, 190.);
    view.read_with(cx, |app, _| assert!(!app.swipe_engaged()));
    vertical(cx, Ended, 190.);
    wheel(cx, Moved, 360., 190.);
    wheel(cx, Ended, 360., 0.);
    assert_reader(&view, cx, 0);
}

#[gpui::test]
fn preview_cannot_steal_the_camera_or_voice_input_line(cx: &mut TestAppContext) {
    let (view, cx) = readers(cx);
    vertical(cx, Started, 0.);
    // Pull down to expose the previous panel's composer above the reader.
    vertical(cx, Moved, 75.);
    let preview = cx.debug_bounds("preview-composer-input").unwrap().center();
    let active = cx.debug_bounds("composer-input").unwrap().center();
    view.read_with(cx, |app, _| {
        let composer = app.feel.rec.borrow().composer.unwrap();
        assert!(!composer.contains(&preview));
        assert!(composer.contains(&active));
    });
    vertical(cx, Cancelled, 75.);
    assert_reader(&view, cx, 0);
}

#[gpui::test]
fn finished_before_attention_and_idle_without_running_across_workspaces(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.transcript.push(answer(10, 1));
        for name in ["running", "ready", "failed", "waiting"] {
            app.new_tab(cx);
            app.session.transcript.push(answer(10 + app.active_tab, 1));
            app.session.session_id = Some(name.into());
            app.session.is_processing = name == "running";
            if name == "waiting" {
                app.session.transcript.last_mut().unwrap().role = Role::User;
            }
            if name == "failed" {
                app.session.error_banner = Some("Check this run".into());
            }
            app.map.set_row(app.active_tab, 2);
        }
        let mut lazy = jcode_mobile_core::SessionState::default();
        lazy.session_id = Some("unloaded".into());
        assert_eq!(app.seed_startup_tab(lazy, cx), Some(5));
        app.focus_tab(0, cx);
        let now = crate::app::sidebar::now_ms() / 1000;
        app.agents_status = Some(
            serde_json::from_value(serde_json::json!({
                "running": 1, "waiting": 2, "errored": 1, "updatedAt": now,
                "items":[
                    {"id":"running","title":"Other origin","origin":"Laptop","state":"waiting"},
                    {"id":"waiting","title":"Question","origin":"Cloud","state":"waiting"}
                ]
            }))
            .unwrap(),
        );
        app.set_doom_scroll(true, cx);
        assert_eq!(app.feel.doom_scroll.as_ref().unwrap().tabs, [0, 2, 4, 3, 5]);
        assert_ne!(app.tab_neighbors().1, Some(2));
    });
    draw(cx);
    vertical(cx, Started, 0.);
    vertical(cx, Moved, -170.);
    view.update(cx, |app, cx| {
        assert_eq!(app.swipe_target().unwrap().0, 2);
        app.agents_status.as_mut().unwrap().updated_at -= 46;
        finish(&mut app.parked.iter_mut().find(|p| p.id == 1).unwrap().session);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("panel-preview-2").is_some());
    assert!(cx.debug_bounds("panel-preview-1").is_none());
    vertical(cx, Ended, -170.);
    view.read_with(cx, |app, _| {
        assert_eq!(app.active_tab, 2);
        assert_eq!(app.swipe_neighbors(), (Some(0), Some(1)));
        assert_eq!(
            app.feel.doom_scroll.as_ref().unwrap().tabs,
            [0, 2, 1, 3, 4, 5]
        );
        assert!(app.parked.iter().find(|p| p.id == 5).unwrap().lazy_startup);
    });
    for (dy, id) in [
        (-170., 1),
        (170., 2),
        (170., 0),
        (-170., 2),
        (-170., 1),
        (-170., 3),
    ] {
        page(cx, dy);
        view.read_with(cx, |app, _| assert_eq!(app.active_tab, id));
    }
}

#[gpui::test]
fn unopened_cloud_turns_wait_for_live_catalog_evidence(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let (tx, rx) = futures::channel::mpsc::unbounded();
    view.update(cx, |app, cx| {
        app.pump(app.active_tab, rx, cx);
        app.session.session_id = Some("reader".into());
        app.session.transcript.push(answer(1, 1));
    });
    let at = crate::app::sidebar::now_ms();
    let rows = |states: &[(&str, &str)]| {
        states
            .iter()
            .map(|(id, status)| {
                serde_json::from_value(serde_json::json!({
                    "session_id": id, "status": status, "last_active_at_ms": at
                }))
                .unwrap()
            })
            .collect::<Vec<_>>()
    };
    tx.unbounded_send(ConnectionOutput::StartupSessions(rows(&[
        ("a", "running"),
        ("b", "processing"),
    ])))
    .unwrap();
    cx.run_until_parked();
    view.update(cx, |app, cx| {
        assert_eq!(app.tab_order, [0, 1, 2]);
        assert!(
            app.parked
                .iter()
                .all(|p| p.lazy_startup && !p.session.is_processing)
        );
        app.set_doom_scroll(true, cx);
    });
    draw(cx);
    tx.unbounded_send(ConnectionOutput::CachedSessions(rows(&[("a", "idle")])))
        .unwrap();
    let refresh = |states| {
        tx.unbounded_send(ConnectionOutput::Event(ApiEvent::Sessions {
            sessions: rows(states),
        }))
        .unwrap()
    };
    refresh(&[("other", "idle")]);
    cx.run_until_parked();
    draw(cx);
    view.read_with(cx, |app, _| assert_eq!(app.swipe_neighbors(), (None, None)));
    refresh(&[("b", "idle")]);
    cx.run_until_parked();
    draw(cx);
    view.read_with(cx, |app, _| {
        assert_eq!(app.swipe_neighbors(), (Some(2), Some(2)));
        assert!(
            app.parked
                .iter()
                .all(|p| p.lazy_startup && p.connection.is_none())
        );
    });
    vertical(cx, Started, 0.);
    vertical(cx, Moved, -175.);
    assert!(cx.debug_bounds("panel-preview-2").is_some());
    refresh(&[("b", "processing")]);
    cx.run_until_parked();
    draw(cx);
    assert!(cx.debug_bounds("panel-preview-2").is_none());
    vertical(cx, Ended, -175.);
    view.read_with(cx, |app, _| assert_eq!(app.active_tab, 0));
    refresh(&[("a", "idle")]);
    cx.run_until_parked();
    draw(cx);
    page(cx, -175.);
    view.read_with(cx, |app, _| assert_eq!(app.active_tab, 1));
}

#[gpui::test]
fn completion_during_a_back_swipe_never_repaints_the_departing_panel(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., false, false);
    let (view, cx) = readers(cx);
    view.update(cx, |app, cx| {
        let pending = &mut app.parked.iter_mut().find(|p| p.id == 3).unwrap().session;
        pending.session_id = Some("pending".into());
        pending.is_processing = true;
        cx.notify();
    });
    draw(cx);
    page(cx, -170.);
    page(cx, -170.);
    assert_reader(&view, cx, 2);
    vertical(cx, Started, 0.);
    vertical(cx, Moved, 170.);
    view.update(cx, |app, cx| {
        finish(&mut app.parked.iter_mut().find(|p| p.id == 3).unwrap().session);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("panel-preview-1").is_some());
    vertical(cx, Ended, 170.);
    assert_reader(&view, cx, 1);
    assert!(cx.debug_bounds("panel-preview-3").is_none());
    view.read_with(cx, |app, _| {
        assert_eq!(app.swipe_neighbors(), (Some(0), Some(3)))
    });
    page(cx, -170.);
    view.read_with(cx, |app, _| assert_eq!(app.active_tab, 3));
}

#[gpui::test]
fn completion_after_a_forward_wrap_preserves_the_way_back(cx: &mut TestAppContext) {
    let (view, cx) = readers(cx);
    view.update(cx, |app, cx| {
        for id in [2, 3] {
            let s = &mut app.parked.iter_mut().find(|p| p.id == id).unwrap().session;
            s.session_id = Some(format!("pending-{id}"));
            s.is_processing = true;
        }
        cx.notify();
    });
    draw(cx);
    page(cx, -170.);
    assert_reader(&view, cx, 1);
    for id in [2, 3] {
        view.update(cx, |app, cx| {
            finish(&mut app.parked.iter_mut().find(|p| p.id == id).unwrap().session);
            cx.notify();
        });
        draw(cx);
        if id == 2 {
            page(cx, -170.);
            assert_reader(&view, cx, 2);
            page(cx, -170.);
            assert_reader(&view, cx, 0);
        }
    }
    view.read_with(cx, |app, _| {
        assert_eq!(app.swipe_neighbors(), (Some(2), Some(3)))
    });
    page(cx, 170.);
    assert_reader(&view, cx, 2);
    page(cx, 170.);
    assert_reader(&view, cx, 1);
}

#[gpui::test]
fn newest_finished_reply_first_without_running_work(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.transcript.push(answer(1, 1));
        for id in 1..=8 {
            app.new_tab(cx);
            let mut row = answer(10 * id, 1);
            match id {
                1 => {
                    app.session.transcript.push(answer(9, 1));
                    row.role = Role::User; // A newer question supersedes the old answer.
                }
                2 => (), // Cloud history without dates.
                3 => app.session.turn_finished_at_ms = Some(100),
                4 | 5 => app.session.turn_finished_at_ms = Some(200),
                6 => app.session.turn_finished_at_ms = Some(u64::MAX),
                7 => app.session.is_reasoning = true,
                8 => row.is_streaming = true,
                _ => unreachable!(),
            }
            app.session.transcript.push(row);
            if id == 4 {
                let mut notice = answer(41, 1);
                notice.role = Role::System;
                app.session.transcript.push(notice);
            }
        }
        app.focus_tab(0, cx);
        app.set_doom_scroll(true, cx);
        assert_eq!(
            app.feel.doom_scroll.as_ref().unwrap().tabs,
            [0, 4, 5, 3, 2, 6, 1]
        );
    });
    draw(cx);
    for (dy, expected) in [
        (-180., 4),
        (-180., 5),
        (180., 4),
        (180., 0),
        (180., 1),
        (-180., 0),
    ] {
        page(cx, dy);
        view.read_with(cx, |app, _| assert_eq!(app.active_tab, expected));
    }
}

fn wheel(cx: &mut VisualTestContext, phase: TouchPhase, y: f32, dy: f32) {
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: point(px(160.), px(y)),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(dy))),
        touch_phase: phase,
        ..Default::default()
    });
    draw(cx);
}

#[gpui::test]
fn only_one_page_per_contact_and_no_scroll_or_momentum_leaks(cx: &mut TestAppContext) {
    let (view, cx) = readers(cx);
    wheel(cx, Started, 300., 0.);
    wheel(cx, Moved, 300., -50.);
    wheel(cx, Moved, 300., -600.);
    assert_reader(&view, cx, 0);
    wheel(cx, Ended, 2., 0.);
    wheel(cx, Moved, 300., -650.);
    wheel(cx, Ended, 300., 0.);
    assert_reader(&view, cx, 1);
    wheel(cx, Started, 300., 90.);
    wheel(cx, Ended, 840., 60.);
    assert_reader(&view, cx, 0);
    view.read_with(cx, |app, _| assert!(!app.swipe_engaged()));
}

#[gpui::test]
fn stale_review_cannot_switch_another_tab_or_survive_an_account_change(cx: &mut TestAppContext) {
    let (view, cx) = readers(cx);
    vertical(cx, Started, 0.);
    vertical(cx, Moved, 180.);
    view.update(cx, |app, cx| {
        app.focus_tab(2, cx);
        assert!(
            app.swipe_target().is_none(),
            "the old pan cannot request a new preview"
        );
    });
    vertical(cx, Ended, 180.);
    assert_reader(&view, cx, 2);
    cx.update(|window, cx| {
        view.update(cx, |app, cx| {
            app.model_picker = true;
            assert!(app.system_back(window, cx));
            assert!(app.doom_scrolling());
            app.model_picker = false;
            assert!(app.system_back(window, cx));
            assert!(!app.doom_scrolling());
            app.set_doom_scroll(true, cx);
            app.discard_account_workspace(cx);
            assert!(!app.doom_scrolling() && !app.swipe_engaged());
        });
    });
}
