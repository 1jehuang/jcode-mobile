use super::super::Stack;
use super::*;
use crate::app::{ConnectionPhase, LocalIntent};
use jcode_mobile_core::{SessionImage, startup_sessions::ReviewSession};

fn sideways(cx: &mut VisualTestContext, phase: TouchPhase, dx: f32) {
    touch_at(cx, 9, phase, point(px(195. + dx), px(345.)));
}

fn move_chat(cx: &mut VisualTestContext, dx: f32) {
    sideways(cx, Started, 0.);
    sideways(cx, Moved, dx / 3.);
    sideways(cx, Moved, dx);
    assert!(cx.debug_bounds("review-destination").is_some());
    sideways(cx, Ended, dx);
    assert!(cx.debug_bounds("review-destination").is_none());
}

fn toggle(cx: &mut VisualTestContext) {
    let at = point(px(160.), px(260.));
    finger_tap(cx, at);
    finger_tap(cx, at);
}

fn hold(cx: &mut VisualTestContext, entry: &'static str) {
    let at = cx.debug_bounds(entry).unwrap().center();
    touch_at(cx, 2, Started, at);
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(510));
    cx.run_until_parked();
    draw(cx);
    touch_at(cx, 2, Ended, at);
}

fn one(cx: &mut TestAppContext) -> (Entity<MobileApp>, &mut VisualTestContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("original".into());
        app.session.transcript.push(answer(10, 2));
        cx.notify();
    });
    draw(cx);
    (view, cx)
}

fn current(view: &Entity<MobileApp>, cx: &mut VisualTestContext, id: u64, stack: Stack) {
    view.read_with(cx, |app, _| {
        let review = app.feel.doom_scroll.as_ref().expect("still reviewing");
        assert_eq!(review.stack, stack);
        assert_eq!(app.active_tab, id);
        assert!(review.tabs.contains(&id));
        for &tab in &review.tabs {
            assert_eq!(app.review_stack(tab, app.tab_session(tab).unwrap()), stack);
        }
        assert!(!app.swipe_engaged());
    });
}

#[gpui::test]
fn glass_notice_fades_without_shifting_or_blocking_the_reader(cx: &mut TestAppContext) {
    let (view, cx) = one(cx);
    let scroll = view.read_with(cx, |app, _| app.transcript_scroll.clone());
    let before = scroll.bounds();
    let row = cx.debug_bounds("entry-10").unwrap();
    let composer = cx.debug_bounds("chat-composer").unwrap();
    toggle(cx);
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(300));
    view.update(cx, |_, cx| cx.notify());
    draw(cx);
    let pill = cx.debug_bounds("review-notice").expect("entry cue");
    assert!(cx.debug_bounds("doom-scroll-done").is_none());
    assert_eq!(before, scroll.bounds());
    assert_eq!(Some(row), cx.debug_bounds("entry-10"));
    assert_eq!(Some(composer), cx.debug_bounds("chat-composer"));
    assert!((pill.center().x - before.center().x).abs() < px(1.));
    assert!(pill.top() > before.top() && pill.size.width < before.size.width);
    cx.update(|window, cx| {
        let bg = crate::session_scene::glass::pill(crate::theme::Theme::get(cx).surface);
        let face = pill.scale(window.scale_factor());
        assert_eq!(
            window
                .painted_quads()
                .iter()
                .filter(|q| q.bounds == face && q.background == bg)
                .count(),
            1
        );
    });
    cx.executor().advance_clock(Duration::from_millis(1150));
    view.update(cx, |_, cx| cx.notify());
    draw(cx);
    assert_eq!(cx.debug_bounds("review-notice"), Some(pill));
    cx.executor().advance_clock(Duration::from_millis(160));
    view.update(cx, |_, cx| cx.notify());
    draw(cx);
    assert!(cx.debug_bounds("review-notice").is_none());
    current(&view, cx, 0, Stack::Inbox);
    assert_eq!(before, scroll.bounds());
    toggle(cx);
    toggle(cx);
    assert!(cx.debug_bounds("review-notice").is_some());
    finger_tap(cx, pill.center());
    finger_tap(cx, pill.center());
    view.read_with(cx, |app, _| assert!(!app.doom_scrolling()));
    assert!(cx.debug_bounds("review-notice").is_none());
}

#[gpui::test]
fn defer_pages_only_the_inbox_then_restore_in_backlog(cx: &mut TestAppContext) {
    let (view, cx) = readers(cx);
    move_chat(cx, -155.);
    current(&view, cx, 1, Stack::Inbox);
    assert_reader(&view, cx, 1);
    view.read_with(cx, |app, _| {
        assert_eq!(app.swipe_neighbors(), (Some(2), Some(2)))
    });
    for id in [2, 1] {
        vertical(cx, Started, 0.);
        vertical(cx, Moved, 176.);
        vertical(cx, Ended, 176.);
        assert_reader(&view, cx, id);
    }
    move_chat(cx, -160.);
    current(&view, cx, 2, Stack::Inbox);
    view.update(cx, |app, cx| app.switch_review_stack(cx));
    draw(cx);
    current(&view, cx, 0, Stack::Backlog);
    assert_reader(&view, cx, 0);
    swipe_chat(cx, 20., 180.);
    view.update(cx, |app, cx| {
        assert!(app.drawer_open, "the left edge belongs to the drawer");
        app.drawer_open = false;
        app.drawer_t = 0.;
        cx.notify();
    });
    draw(cx);
    move_chat(cx, 160.);
    current(&view, cx, 1, Stack::Backlog);
    assert_reader(&view, cx, 1);
    move_chat(cx, 165.);
    current(&view, cx, 1, Stack::Inbox);
    view.read_with(cx, |app, _| {
        assert_eq!(app.tab_order, [0, 1, 2, 3]);
        assert_eq!(app.feel.doom_scroll.as_ref().unwrap().tabs, [1, 2, 0]);
    });
    assert_reader(&view, cx, 1);
}

#[gpui::test]
fn last_inbox_session_offers_backlog_without_reopening_it(cx: &mut TestAppContext) {
    let (view, cx) = one(cx);
    toggle(cx);
    let input = cx.debug_bounds("composer-input").unwrap().center();
    move_chat(cx, -155.);
    assert!(cx.debug_bounds("review-empty").is_some());
    assert!(cx.debug_bounds("entry-10").is_none());
    assert!(cx.debug_bounds("chat-composer").is_none());
    view.read_with(cx, |app, _| {
        assert!(app.feel.rec.borrow().composer.is_none());
        assert!(!app.pan_opens_camera(input));
    });
    for delta in [point(px(0.), px(-150.)), point(px(120.), px(0.))] {
        touch_at(cx, 7, Started, input);
        touch_at(cx, 7, Moved, input + delta);
        touch_at(cx, 7, Ended, input + delta);
        view.read_with(cx, |app, _| {
            assert!(!app.attach.camera && !app.feel.voice_gesture.active() && !app.voice.starting);
        });
    }
    tap(cx, "review-exit");
    draw(cx);
    view.read_with(cx, |app, _| assert!(!app.doom_scrolling()));
    assert!(cx.debug_bounds("entry-10").is_some());
    toggle(cx);
    assert!(cx.debug_bounds("review-empty").is_some());
    tap(cx, "review-show-backlog");
    draw(cx);
    current(&view, cx, 0, Stack::Backlog);
    move_chat(cx, 154.);
    current(&view, cx, 0, Stack::Inbox);
    assert!(cx.debug_bounds("entry-10").is_some());
    view.read_with(cx, |app, _| assert_eq!(app.tab_order, [0]));
}

#[gpui::test]
fn running_entry_skips_to_newest_and_all_busy_waits_for_a_real_reply(cx: &mut TestAppContext) {
    let (view, cx) = one(cx);
    view.update(cx, |app, cx| {
        app.composer
            .update(cx, |input, cx| input.set_text("Keep this draft", cx));
        app.session
            .apply_intent(LocalIntent::UserSentMessage("Start".into()));
        for (id, end) in [(1, 100), (2, 200)] {
            app.new_tab(cx);
            app.session.session_id = Some(format!("reply-{id}"));
            app.session.transcript.push(answer(10 + id, 1));
            app.session.turn_finished_at_ms = Some(end);
        }
        app.focus_tab(0, cx);
    });
    draw(cx);
    toggle(cx);
    current(&view, cx, 2, Stack::Inbox);
    assert!(cx.debug_bounds("entry-12").is_some());
    for (dy, id) in [(-175., 1), (175., 2)] {
        page(cx, dy);
        current(&view, cx, id, Stack::Inbox);
    }
    // The displayed session starts working from another device. Advance once,
    // then replace the last reader with a waiting state, never a busy tab.
    for id in [2, 1] {
        view.update(cx, |app, cx| {
            assert_eq!(app.active_tab, id);
            app.session
                .apply_intent(LocalIntent::UserSentMessage("Continue".into()));
            cx.notify();
        });
        draw(cx);
    }
    for dy in [-180., 180.] {
        page(cx, dy);
        assert!(cx.debug_bounds("review-empty").is_some());
        assert!(cx.debug_bounds("review-exit").is_some());
        assert!(cx.debug_bounds("review-show-backlog").is_none());
        assert!(cx.debug_bounds("chat-composer").is_none());
        assert!(cx.debug_bounds("transcript-activity").is_none());
        view.read_with(cx, |app, _| {
            assert!(app.feel.doom_scroll.as_ref().unwrap().tabs.is_empty());
            assert_eq!(app.swipe_neighbors(), (None, None));
        });
    }
    view.update(cx, |app, cx| {
        let s = &mut app.parked.iter_mut().find(|p| p.id == 0).unwrap().session;
        s.apply(ConnectionOutput::Event(ApiEvent::TextDelta {
            session_id: "original".into(),
            text: "Not final".into(),
            message_id: None,
        }));
        s.apply(ConnectionOutput::Event(ApiEvent::TextDone {
            session_id: "original".into(),
            message_id: None,
        }));
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("review-empty").is_some());
    view.update(cx, |app, cx| {
        finish(&mut app.parked.iter_mut().find(|p| p.id == 0).unwrap().session);
        cx.notify();
    });
    draw(cx);
    current(&view, cx, 0, Stack::Inbox);
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "Keep this draft");
        assert_eq!(app.swipe_neighbors(), (None, None));
    });
    tap(cx, "tab-mark-1");
    view.read_with(cx, |app, _| {
        assert_eq!(app.active_tab, 1);
        assert!(app.session.is_processing && !app.doom_scrolling());
    });
}

#[gpui::test]
fn running_backlog_is_hidden_without_changing_membership(cx: &mut TestAppContext) {
    let (view, cx) = one(cx);
    toggle(cx);
    move_chat(cx, -156.);
    tap(cx, "review-show-backlog");
    draw(cx);
    current(&view, cx, 0, Stack::Backlog);
    sideways(cx, Started, 0.);
    sideways(cx, Moved, 150.);
    view.update(cx, |app, cx| {
        app.session.is_processing = true;
        cx.notify();
    });
    draw(cx);
    sideways(cx, Ended, 150.);
    assert!(cx.debug_bounds("review-empty").is_some());
    assert!(cx.debug_bounds("entry-10").is_none());
    tap(cx, "review-show-inbox");
    draw(cx);
    assert!(cx.debug_bounds("review-show-backlog").is_none());
    view.update(cx, |app, cx| {
        assert_eq!(app.review_stack(0, &app.session), Stack::Backlog);
        finish(&mut app.session);
        cx.notify();
    });
    draw(cx);
    assert!(
        cx.debug_bounds("review-empty").is_some(),
        "finishing must not restore a deferred chat"
    );
    tap(cx, "review-show-backlog");
    draw(cx);
    current(&view, cx, 0, Stack::Backlog);
    assert!(cx.debug_bounds("entry-10").is_some());
}

#[gpui::test]
fn same_id_reply_behind_busy_inbox_never_targets_a_newly_ready_neighbor(cx: &mut TestAppContext) {
    let (view, cx) = one(cx);
    view.update(cx, |app, cx| {
        app.session
            .apply_intent(LocalIntent::UserSentMessage("Start".into()));
        app.new_tab(cx);
        app.session.session_id = Some("neighbor".into());
        app.session.is_processing = true;
        app.focus_tab(0, cx);
        app.set_doom_scroll(true, cx);
        assert!(app.review_is_empty());
    });
    draw(cx);
    view.update(cx, |app, cx| {
        // No redraw before the notification. The original is still running.
        finish(&mut app.parked.iter_mut().find(|p| p.id == 1).unwrap().session);
        app.open_session("original".into(), Some("Only here".into()), cx);
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.session.pending_interrupts, ["Only here"]);
        assert!(app.parked[0].session.pending_interrupts.is_empty());
        assert!(!app.doom_scrolling());
    });
}

#[gpui::test]
fn live_advance_never_sends_the_next_draft_on_lift(cx: &mut TestAppContext) {
    let (view, cx) = one(cx);
    view.update(cx, |app, cx| {
        app.composer
            .update(cx, |input, cx| input.set_text("First", cx));
        app.new_tab(cx);
        app.session.session_id = Some("next".into());
        app.session.phase = ConnectionPhase::Connected;
        app.session.transcript.push(answer(20, 1));
        app.composer
            .update(cx, |input, cx| input.set_text("Second", cx));
        app.focus_tab(0, cx);
        app.set_doom_scroll(true, cx);
    });
    draw(cx);
    let at = cx.debug_bounds("send").unwrap().center();
    touch_at(cx, 90, Started, at);
    view.update(cx, |app, cx| {
        app.session.is_processing = true;
        cx.notify();
    });
    draw(cx);
    current(&view, cx, 1, Stack::Inbox);
    assert!(cx.debug_bounds("send").unwrap().contains(&at));
    touch_at(cx, 90, Ended, at);
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "Second");
        assert_eq!(app.session.transcript.len(), 1);
        assert_eq!(app.debug_share_probe.submitted_count, 0);
    });
    finger_tap(cx, at);
    view.read_with(cx, |app, _| {
        assert_eq!(app.session.transcript.last().unwrap().text, "Second");
        assert!(app.review_is_empty());
    });
}

#[gpui::test]
fn live_advance_never_retargets_a_picker_or_notification_lookup(cx: &mut TestAppContext) {
    for (model, dir, lookup) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let (view, cx) = readers(cx);
        view.update(cx, |app, cx| {
            app.model_picker = model;
            app.dir_picker = dir;
            app.synced.external_loading = lookup;
            app.session.is_processing = true;
            cx.notify();
        });
        draw(cx);
        view.read_with(cx, |app, cx| {
            assert!(!app.doom_scrolling());
            assert_eq!(app.active_tab, 0);
            assert_eq!(app.composer.read(cx).text(), READERS[0].0);
            assert_eq!(
                (
                    app.model_picker,
                    app.dir_picker,
                    app.synced.external_loading
                ),
                (model, dir, lookup)
            );
        });
    }
}

#[gpui::test]
fn explicit_busy_computer_open_reveals_its_own_draft(cx: &mut TestAppContext) {
    let (view, cx) = one(cx);
    toggle(cx);
    view.update(cx, |app, cx| {
        let computer = serde_json::from_value(serde_json::json!({
            "session_id":"laptop", "source":"local", "live":true, "busy":true
        }))
        .unwrap();
        app.open_local_chat(computer, Some("Keep on laptop".into()), cx);
    });
    draw(cx);
    view.read_with(cx, |app, cx| {
        assert!(!app.doom_scrolling());
        assert_eq!(app.session.session_id.as_deref(), Some("laptop"));
        assert_eq!(app.composer.read(cx).text(), "Keep on laptop");
        assert!(app.auto_send.is_none());
    });
}

#[gpui::test]
fn message_menu_switches_stacks_and_moves_without_swiping(cx: &mut TestAppContext) {
    let (view, cx) = one(cx);
    view.update(cx, |app, cx| {
        app.new_tab(cx);
        app.session.session_id = Some("second".into());
        app.session.transcript.push(answer(20, 2));
        app.focus_tab(0, cx);
    });
    draw(cx);
    hold(cx, "entry-10");
    assert!(cx.debug_bounds("msg-review-move").is_none());
    tap(cx, "msg-doom-scroll");
    draw(cx);
    for (row, action, id, stack) in [
        ("entry-10", "msg-review-move", 1, Stack::Inbox),
        ("entry-20", "msg-review-stack", 0, Stack::Backlog),
        ("entry-10", "msg-review-stack", 1, Stack::Inbox),
        ("entry-20", "msg-review-stack", 0, Stack::Backlog),
    ] {
        hold(cx, row);
        tap(cx, action);
        draw(cx);
        current(&view, cx, id, stack);
    }
    toggle(cx);
    toggle(cx);
    current(&view, cx, 1, Stack::Inbox);
    view.read_with(cx, |app, _| assert_eq!(app.swipe_neighbors(), (None, None)));
    hold(cx, "entry-20");
    tap(cx, "msg-review-stack");
    draw(cx);
    hold(cx, "entry-10");
    tap(cx, "msg-review-move");
    draw(cx);
    current(&view, cx, 0, Stack::Inbox);
}

#[gpui::test]
fn cancelled_diagonal_reversed_and_stale_drags_never_defer(cx: &mut TestAppContext) {
    let (view, cx) = readers(cx);
    for (phase, dx) in [(Cancelled, -160.), (Ended, -30.), (Ended, 50.)] {
        sideways(cx, Started, 0.);
        sideways(cx, Moved, -160.);
        assert!(cx.debug_bounds("review-destination").is_some());
        sideways(cx, phase, dx);
        current(&view, cx, 0, Stack::Inbox);
        assert_reader(&view, cx, 0);
    }
    sideways(cx, Started, 0.);
    touch_at(cx, 9, Moved, point(px(60.), px(505.)));
    assert!(cx.debug_bounds("review-destination").is_none());
    sideways(cx, Cancelled, 0.);
    sideways(cx, Started, 0.);
    sideways(cx, Moved, -140.);
    view.update(cx, |app, cx| app.focus_tab(2, cx));
    draw(cx);
    sideways(cx, Ended, -170.);
    current(&view, cx, 2, Stack::Inbox);
    view.read_with(cx, |app, _| {
        assert!(app.feel.temporary_backlog.is_empty());
        assert_eq!(app.feel.doom_scroll.as_ref().unwrap().tabs.len(), 3);
    });
}

#[gpui::test]
fn sending_not_editing_returns_to_inbox_and_waits_for_completion(cx: &mut TestAppContext) {
    let (view, cx) = one(cx);
    toggle(cx);
    move_chat(cx, -157.);
    tap(cx, "review-show-backlog");
    draw(cx);
    let id = ReviewSession::Cloud("original".into());
    view.update(cx, |app, cx| {
        app.composer
            .update(cx, |input, cx| input.set_text("Do the next step", cx));
        app.session.phase = ConnectionPhase::Disconnected;
        app.send_draft(cx);
        assert!(app.synced.layout.history.in_backlog(&id));
        assert_eq!(app.composer.read(cx).text(), "Do the next step");
        app.session.phase = ConnectionPhase::Connected;
        app.send_draft(cx);
        assert!(!app.synced.layout.history.in_backlog(&id));
        assert_eq!(app.composer.read(cx).text(), "");
    });
    draw(cx);
    assert!(cx.debug_bounds("review-empty").is_some());
    assert!(cx.debug_bounds("review-show-backlog").is_none());
    assert!(cx.debug_bounds("chat-composer").is_none());
    view.update(cx, |app, cx| {
        assert!(app.session.is_processing);
        assert_eq!(app.feel.doom_scroll.as_ref().unwrap().stack, Stack::Inbox);
        finish(&mut app.session);
        cx.notify();
    });
    draw(cx);
    current(&view, cx, 0, Stack::Inbox);
    move_chat(cx, -155.);
    tap(cx, "review-exit");
    draw(cx);
    view.update(cx, |app, cx| {
        assert!(!app.doom_scrolling());
        assert!(app.synced.layout.history.in_backlog(&id));
        app.session
            .apply_intent(LocalIntent::UserSentMessage("Next turn".into()));
        app.attach.pending = vec![SessionImage::new("image/jpeg", vec![42])];
        app.send_draft(cx);
        assert!(!app.synced.layout.history.in_backlog(&id));
        assert!(!app.session.pending_interrupts.is_empty());
    });
}

#[gpui::test]
fn queued_prompt_swipe_keeps_priority_over_session_move(cx: &mut TestAppContext) {
    let (view, cx) = one(cx);
    view.update(cx, |app, cx| {
        app.session
            .apply_intent(LocalIntent::UserSentMessage("Start".into()));
        app.composer
            .update(cx, |input, cx| input.set_text("Follow up", cx));
        app.send_draft(cx);
        // The running chat stays out of review. A phone-held follow-up can
        // remain queued between turns and still owns its own sideways pan.
        app.session
            .apply(ConnectionOutput::Event(ApiEvent::TurnDone {
                session_id: "original".into(),
                pending_soft_interrupts: Some(1),
            }));
        assert!(!app.session.is_processing);
        app.set_doom_scroll(true, cx);
    });
    crate::app::queue_swipe::tests::swipe(cx, "queue-body-1");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "Follow up");
        assert_eq!(app.review_stack(0, &app.session), Stack::Inbox);
    });
}

#[gpui::test]
fn manually_visited_blank_tab_can_exit_review(cx: &mut TestAppContext) {
    let (view, cx) = readers(cx);
    tap(cx, "tab-mark-3");
    view.update(cx, |app, cx| {
        app.session.session_id = Some("fresh".into());
        app.session.phase = ConnectionPhase::Connected;
        cx.notify();
    });
    draw(cx);
    swipe_chat(cx, 325., 100.);
    view.read_with(cx, |app, _| {
        assert_eq!(app.review_stack(3, &app.session), Stack::Inbox);
        assert!(!app.review_is_empty());
    });
    toggle(cx);
    view.read_with(cx, |app, _| {
        assert_eq!(app.active_tab, 3);
        assert!(!app.doom_scrolling());
    });
}

#[gpui::test]
fn explicit_opens_reveal_a_deferred_chat_without_restoring_it(cx: &mut TestAppContext) {
    let (view, cx) = one(cx);
    toggle(cx);
    move_chat(cx, -150.);
    tap(cx, "tab-mark-0");
    draw(cx);
    current(&view, cx, 0, Stack::Backlog);
    toggle(cx);
    toggle(cx);
    view.read_with(cx, |app, _| assert!(app.review_is_empty()));
    view.update(cx, |app, cx| app.open_session("original".into(), None, cx));
    draw(cx);
    current(&view, cx, 0, Stack::Backlog);
    view.update(cx, |app, cx| {
        app.composer
            .update(cx, |input, cx| input.set_text("Preserve", cx));
        app.open_session("original".into(), Some("Notification reply".into()), cx);
        assert_eq!(app.composer.read(cx).text(), "Preserve");
    });
    draw(cx);
    assert!(cx.debug_bounds("review-empty").is_some());
    view.update(cx, |app, cx| {
        assert_eq!(app.review_stack(0, &app.session), Stack::Inbox);
        assert_eq!(
            app.session.transcript.last().unwrap().text,
            "Notification reply"
        );
        assert_eq!(app.composer.read(cx).text(), "Preserve");
        finish(&mut app.session);
        cx.notify();
    });
    draw(cx);
    current(&view, cx, 0, Stack::Inbox);
}

#[gpui::test]
fn same_session_reopens_in_backlog_but_account_reset_forgets_it(cx: &mut TestAppContext) {
    let (view, cx) = one(cx);
    toggle(cx);
    move_chat(cx, -160.);
    view.update(cx, |app, cx| {
        app.set_doom_scroll(false, cx);
        app.new_tab(cx);
        app.close_tab(0, cx);
        app.session.session_id = Some("original".into());
        app.session.transcript.push(answer(20, 1));
        app.set_doom_scroll(true, cx);
        assert!(app.review_is_empty());
        app.discard_account_workspace(cx);
        assert!(!app.doom_scrolling());
        assert!(
            !app.synced
                .layout
                .history
                .in_backlog(&ReviewSession::Cloud("original".into()))
        );
    });
}

#[gpui::test]
fn one_move_on_lift_no_momentum_or_stale_session_transfer(cx: &mut TestAppContext) {
    let (view, cx) = readers(cx);
    let wheel = |cx: &mut VisualTestContext, touch_phase, dx, y| {
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: point(px(185.), px(y)),
            delta: gpui::ScrollDelta::Pixels(point(px(dx), px(0.))),
            touch_phase,
            ..Default::default()
        });
        draw(cx);
    };
    wheel(cx, Started, 0., 350.);
    wheel(cx, Moved, -155., 350.);
    view.read_with(cx, |app, _| {
        assert_eq!(app.active_tab, 0);
        assert!(app.swipe_engaged());
    });
    wheel(cx, Ended, 0., 2.);
    current(&view, cx, 1, Stack::Inbox);
    wheel(cx, Moved, -200., 350.);
    wheel(cx, Ended, 0., 350.);
    current(&view, cx, 1, Stack::Inbox);
    wheel(cx, Started, 0., 350.);
    view.update(cx, |app, _| {
        app.session.session_id = Some("newcomer".into())
    });
    wheel(cx, Moved, -155., 350.);
    wheel(cx, Ended, 0., 350.);
    current(&view, cx, 1, Stack::Inbox);
    sideways(cx, Started, 0.);
    sideways(cx, Moved, -140.);
    view.update(cx, |app, _| {
        app.session.session_id = Some("replacement".into())
    });
    sideways(cx, Ended, -160.);
    current(&view, cx, 1, Stack::Inbox);
    view.read_with(cx, |app, _| {
        assert_eq!(app.feel.temporary_backlog.len(), 1);
        assert_eq!(app.swipe_neighbors(), (Some(2), Some(2)));
    });
}

#[gpui::test]
fn raw_termination_or_map_takeover_retires_held_slide_once(cx: &mut TestAppContext) {
    let (view, cx) = readers(cx);
    for phase in [Some(Cancelled), None, Some(Ended)] {
        sideways(cx, Started, 0.);
        sideways(cx, Moved, -145.);
        assert!(cx.debug_bounds("review-destination").is_some());
        if let Some(phase) = phase {
            cx.simulate_event(gpui::TouchDragEvent {
                phase,
                start_position: point(px(195.), px(345.)),
                position: point(px(50.), px(345.)),
            });
        } else {
            view.update(cx, |app, _| app.cancel_panel_swipe());
        }
        cx.executor().advance_clock(crate::swipe::SETTLE);
        draw(cx);
        assert!(cx.debug_bounds("review-destination").is_none());
        let expected = if phase == Some(Ended) { 1 } else { 0 };
        current(&view, cx, expected, Stack::Inbox);
        sideways(cx, Ended, -145.);
        current(&view, cx, expected, Stack::Inbox);
    }
}

#[gpui::test]
fn springback_cannot_move_send_under_a_tap(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., false, false);
    let (view, cx) = one(cx);
    view.update(cx, |app, cx| {
        app.composer
            .update(cx, |input, cx| input.set_text("Untouched", cx));
        app.set_doom_scroll(true, cx);
    });
    draw(cx);
    let resting = cx.debug_bounds("send").unwrap().center();
    sideways(cx, Started, 0.);
    sideways(cx, Moved, -95.);
    sideways(cx, Ended, -95.);
    let moving = cx.debug_bounds("send").unwrap().center();
    assert!(moving.x < resting.x - px(75.));
    finger_tap(cx, moving);
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "Untouched");
        assert_eq!(app.session.transcript.len(), 1);
    });
    assert_eq!(cx.debug_bounds("send").unwrap().center(), resting);
}

#[gpui::test]
fn held_tab_scrub_skips_busy_tabs_and_drops_a_reader_that_starts(cx: &mut TestAppContext) {
    let (view, cx) = readers(cx);
    view.update(cx, |app, cx| {
        app.parked
            .iter_mut()
            .find(|p| p.id == 1)
            .unwrap()
            .session
            .is_processing = true;
        cx.notify();
    });
    draw(cx);
    let at = cx.debug_bounds("tab-0").unwrap().center();
    touch_at(cx, 1, Started, at);
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(510));
    cx.run_until_parked();
    draw(cx);
    for (dx, id) in [(45., 0), (90., 2)] {
        touch_at(cx, 1, Moved, at + point(px(dx), px(0.)));
        assert_reader(&view, cx, id);
        view.read_with(cx, |app, _| assert!(app.feel.g.tab_scrub().is_some()));
    }
    view.update(cx, |app, cx| {
        app.session.is_processing = true;
        cx.notify();
    });
    draw(cx);
    current(&view, cx, 0, Stack::Inbox);
    assert!(cx.debug_bounds("transcript-activity").is_none());
    touch_at(cx, 1, Ended, at + point(px(90.), px(0.)));
    assert_reader(&view, cx, 0);
}

#[gpui::test]
fn held_tab_scrub_keeps_its_origin_across_stacks(cx: &mut TestAppContext) {
    let (view, cx) = readers(cx);
    view.update(cx, |app, cx| {
        app.focus_tab(1, cx);
        app.move_review_session(cx);
        app.focus_tab(0, cx);
    });
    draw(cx);
    let at = cx.debug_bounds("tab-0").unwrap().center();
    touch_at(cx, 1, Started, at);
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(510));
    cx.run_until_parked();
    draw(cx);
    for tab in [1, 2] {
        touch_at(cx, 1, Moved, at + point(px(45. * tab as f32), px(0.)));
        view.read_with(cx, |app, _| {
            assert_eq!(app.active_tab, tab);
            assert!(app.feel.g.tab_scrub().is_some());
        });
    }
    touch_at(cx, 1, Ended, at + point(px(90.), px(0.)));
    current(&view, cx, 2, Stack::Inbox);
    view.read_with(cx, |app, _| assert!(app.tab_menu.is_none()));
}
