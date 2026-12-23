//! Real GPUI draws with a controlled clock. The phone path and Cloud events
//! enter through the same handlers as production, without a logged-in device.
use super::*;
use crate::app::navigation_coverage::{draw, mount, tap};
use crate::notify::PushEvent;
use gpui::{TestAppContext, VisualTestContext};
use jcode_mobile_core::ApiEvent;
use std::{cell::Cell, rc::Rc, time::Instant};

fn opening(app: &mut MobileApp, cx: &mut Context<MobileApp>) {
    app.session.session_id = Some("known".into());
    app.session.phase = ConnectionPhase::Connecting;
    app.open_started = Some(Instant::now());
    app.open_resumes = true;
    cx.notify();
}

fn advance(cx: &mut VisualTestContext, delay: Duration) {
    cx.dispatcher.run_until_parked();
    cx.executor().advance_clock(delay);
    cx.dispatcher.run_until_parked();
    draw(cx);
}

fn history(messages: serde_json::Value) -> ConnectionOutput {
    ConnectionOutput::Event(ApiEvent::History {
        session_id: "known".into(),
        messages: serde_json::from_value(messages).unwrap(),
        images: vec![],
    })
}

#[gpui::test]
fn a_slow_open_replaces_the_spinner_once_even_with_reduce_motion(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1.6, true, false);
    let (view, cx) = mount(cx);
    cx.simulate_resize(gpui::size(px(320.), px(568.)));
    let (tx, rx) = unbounded();
    view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        opening(app, cx);
        app.pump(app.active_tab, rx, cx);
    });
    draw(cx);
    assert!(cx.debug_bounds("loading-screen").is_some());
    assert!(cx.debug_bounds("connection-status").is_none());
    advance(cx, Duration::from_secs(3));
    // An attach by itself does not mean the transcript arrived. Connection
    // progress and repeated draws must neither reset nor multiply the timer.
    tx.unbounded_send(ConnectionOutput::Phase(ConnectionPhase::Connected))
        .unwrap();
    advance(cx, Duration::from_millis(1999));
    draw(cx);
    assert!(cx.debug_bounds("loading-screen").is_some());
    let wakes = Rc::new(Cell::new(0));
    let _observe = cx.update(|_, cx| {
        let wakes = wakes.clone();
        cx.observe(&view, move |_, _| wakes.set(wakes.get() + 1))
    });
    advance(cx, Duration::from_millis(1));
    assert_eq!(wakes.get(), 1, "one wakeup for the whole open");
    assert!(cx.debug_bounds("loading-screen").is_none());
    let status = cx.debug_bounds("connection-status").unwrap();
    let retry = cx.debug_bounds("retry-connection").unwrap();
    let composer = cx.debug_bounds("chat-composer").unwrap();
    assert!(status.left() >= px(0.) && status.right() <= px(320.));
    assert!(status.bottom() <= retry.top() && retry.bottom() <= composer.top());
    assert!(retry.size.height >= px(44.));
    advance(cx, Duration::from_secs(30));
    assert_eq!(wakes.get(), 1, "no polling or repeating announcement");
    tx.unbounded_send(history(
        serde_json::json!([{"role":"metadata","content":"hidden"}]),
    ))
    .unwrap();
    advance(cx, Duration::ZERO);
    assert!(cx.debug_bounds("loading-screen").is_none());
    assert!(cx.debug_bounds("connection-status").is_none());
    assert!(cx.debug_bounds("retry-connection").is_none());
    view.read_with(cx, |app, _| assert!(app.open_started.is_none()));
}

#[gpui::test]
fn small_keyboard_keeps_retry_and_editing_separate(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1.6, true, true);
    let (view, cx) = mount(cx);
    cx.simulate_resize(gpui::size(px(320.), px(568.)));
    view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        opening(app, cx);
    });
    tap(cx, "composer-input");
    draw(cx);
    let early = cx.debug_bounds("loading-screen").unwrap();
    let input = cx.debug_bounds("composer-input").unwrap();
    assert!(early.size.height >= px(44.), "{early:?}");
    assert!(early.top() >= cx.debug_bounds("session-tab-viewport").unwrap().bottom());
    assert!(early.bottom() <= cx.debug_bounds("chat-composer").unwrap().top());
    advance(cx, SLOW_AFTER);
    assert_eq!(cx.debug_bounds("composer-input"), Some(input));
    view.read_with(cx, |app, _| assert!(app.keyboard_up));
    let header = cx.debug_bounds("session-tab-viewport").unwrap();
    let status = cx.debug_bounds("connection-status").unwrap();
    let retry = cx.debug_bounds("retry-connection").unwrap();
    let composer = cx.debug_bounds("chat-composer").unwrap();
    assert!(header.bottom() <= status.top().min(retry.top()), "{header:?} {status:?} {retry:?}");
    assert!(status.right() <= retry.left(), "{status:?} {retry:?}");
    assert!(retry.bottom().max(status.bottom()) <= composer.top(), "{retry:?} {composer:?}");
    assert!(retry.size.height >= px(44.) && retry.size.width >= px(90.));
    assert!(composer.bottom() <= px(568. - crate::sim_keyboard::HEIGHT));
}

#[gpui::test]
fn retry_is_not_an_option_for_an_ambiguous_create_or_pending_send(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        opening(app, cx);
        app.session.session_id = None;
        app.open_resumes = false;
    });
    draw(cx);
    advance(cx, SLOW_AFTER);
    assert!(cx.debug_bounds("connection-status").is_some());
    assert!(cx.debug_bounds("retry-connection").is_none());
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("known".into());
        app.session.apply(ConnectionOutput::HistoryUnavailable);
        app.auto_send = Some("Pending prompt".into());
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("retry-connection").is_none());
    view.update(cx, |app, cx| {
        app.auto_send = None;
        app.session.is_processing = true;
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("retry-connection").is_none());
    view.update(cx, |app, cx| {
        app.session.is_processing = false;
        app.voice.starting = true;
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("retry-connection").is_none());
    view.update(cx, |app, cx| {
        app.voice.starting = false;
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("retry-connection").is_some());
    view.update(cx, |app, _| {
        let issue = app.link_notice(app.active_tab, &app.session).unwrap();
        assert_eq!(issue.kind, Kind::History);
        assert!(app.may_retry_read(issue));
        app.session.apply(history(serde_json::json!([])));
        assert!(!app.may_retry_read(issue), "late touch after recovery");
    });
}

#[gpui::test]
fn a_replacement_open_gets_its_own_deadline_and_rejects_old_failures(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let (old, first) = unbounded();
    view.update(cx, |app, cx| {
        opening(app, cx);
        app.pump(app.active_tab, first, cx);
    });
    draw(cx);
    advance(cx, Duration::from_secs(4));
    let (tx, rx) = unbounded();
    view.update(cx, |app, cx| {
        opening(app, cx);
        app.pump(app.active_tab, rx, cx);
    });
    draw(cx);
    old.unbounded_send(ConnectionOutput::HistoryUnavailable).unwrap();
    old.unbounded_send(ConnectionOutput::Phase(ConnectionPhase::Reconnecting {
        attempt: 1,
    }))
    .unwrap();
    advance(cx, Duration::from_secs(2));
    assert!(cx.debug_bounds("loading-screen").is_some());
    assert!(cx.debug_bounds("connection-status").is_none());
    tx.unbounded_send(ConnectionOutput::Phase(ConnectionPhase::Connected))
        .unwrap();
    tx.unbounded_send(ConnectionOutput::HistoryUnavailable).unwrap();
    advance(cx, Duration::ZERO);
    assert!(cx.debug_bounds("loading-screen").is_none());
    assert!(cx.debug_bounds("retry-connection").is_some());
    view.read_with(cx, |app, _| {
        assert!(app.session.history_failed_at.is_some());
        assert_eq!(app.session.phase, ConnectionPhase::Connected);
        assert!(app.session.error_banner.is_none());
    });
    tx.unbounded_send(history(serde_json::json!([]))).unwrap();
    advance(cx, Duration::ZERO);
    advance(cx, SLOW_AFTER);
    assert!(cx.debug_bounds("connection-status").is_none());
    assert!(cx.debug_bounds("loading-screen").is_none());
}

#[gpui::test]
fn no_path_interrupts_an_open_immediately_but_recovery_is_not_an_attach(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, opening);
    draw(cx);
    view.update(cx, |app, cx| app.on_push(PushEvent::NetworkUnavailable(true), cx));
    draw(cx);
    assert!(cx.debug_bounds("loading-screen").is_none());
    assert!(cx.debug_bounds("connection-status").is_some());
    assert!(cx.debug_bounds("retry-connection").is_none());
    view.update(cx, |app, cx| {
        app.on_push(PushEvent::NetworkUnavailable(false), cx);
        assert_eq!(app.session.phase, ConnectionPhase::Connecting);
        assert!(app.connection.is_none());
    });
    draw(cx);
    assert!(cx.debug_bounds("loading-screen").is_some());
    view.update(cx, |app, cx| {
        app.session
            .apply(ConnectionOutput::Phase(ConnectionPhase::Failed {
                reason: "Sign in again".into(),
            }));
        cx.notify();
    });
    advance(cx, SLOW_AFTER);
    assert!(cx.debug_bounds("loading-screen").is_none());
    assert!(cx.debug_bounds("err-empty").is_some());
    assert!(cx.debug_bounds("connection-status").is_none());
}

#[gpui::test]
fn offline_reader_keeps_its_position_and_draft_until_an_explicit_send(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1.6, true, true);
    let (view, cx) = mount(cx);
    cx.simulate_resize(gpui::size(px(320.), px(568.)));
    view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        app.session.session_id = Some("known".into());
        app.session.phase = ConnectionPhase::Connected;
        app.session.apply(history(
            serde_json::json!([{"role":"assistant","content":"Read back here.\n".repeat(100)}]),
        ));
        app.follow = false;
        app.composer
            .update(cx, |input, cx| input.set_text("Still editing", cx));
        cx.notify();
    });
    draw(cx);
    view.update(cx, |app, cx| {
        app.transcript_scroll.set_offset(gpui::point(px(0.), px(0.)));
        app.follow = false;
        cx.notify();
    });
    draw(cx);
    let editor = cx.debug_bounds("composer-input").unwrap();
    let jump = cx.debug_bounds("jump").unwrap();
    let scroll = view.read_with(cx, |app, _| app.transcript_scroll.clone());
    let before = (scroll.bounds(), scroll.offset());
    view.update(cx, |app, cx| app.on_push(PushEvent::NetworkUnavailable(true), cx));
    draw(cx);
    let pill = cx.debug_bounds("connection-status").unwrap();
    let folder = cx.debug_bounds("location").unwrap();
    assert!(pill.left() >= folder.right() && pill.right() <= px(308.));
    assert!(pill.top() >= before.0.bottom() && pill.top() >= jump.bottom());
    assert!(pill.bottom() <= editor.top());
    assert_eq!((scroll.bounds(), scroll.offset()), before);
    assert_eq!(cx.debug_bounds("jump"), Some(jump));
    assert_eq!(cx.debug_bounds("composer-input"), Some(editor));
    tap(cx, "send");
    view.update(cx, |app, cx| {
        app.send_draft(cx); // Keyboard submit cannot bypass the touch guard.
        assert_eq!(app.composer.read(cx).text(), "Still editing");
        assert_eq!(app.session.transcript.len(), 1);
        assert!(app.auto_send.is_none());
        assert_eq!(app.session.phase, ConnectionPhase::Connected);
    });
    tap(cx, "jump");
    view.update(cx, |app, cx| {
        assert!(app.follow);
        app.on_push(PushEvent::NetworkUnavailable(false), cx);
    });
    draw(cx);
    assert!(cx.debug_bounds("connection-status").is_none());
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "Still editing");
        assert_eq!(app.session.transcript.len(), 1);
    });
    tap(cx, "send");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.session.transcript.last().unwrap().text, "Still editing");
        assert!(app.composer.read(cx).text().is_empty());
    });
}

#[gpui::test]
fn offline_with_photo_keeps_keyboard_draft_and_attachment_targets(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1.6, true, true);
    let (view, cx) = mount(cx);
    cx.simulate_resize(gpui::size(px(320.), px(568.)));
    let photo = jcode_mobile_core::SessionImage::new("image/png", vec![1, 2, 3]);
    view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        app.session.session_id = Some("known".into());
        app.session.phase = ConnectionPhase::Connected;
        app.session.apply(history(serde_json::json!([
            {"role":"assistant","content":"Existing answer"}
        ])));
        app.attach.pending.push(photo.clone());
        app.composer.update(cx, |input, cx| input.set_text("Check this", cx));
        cx.notify();
    });
    tap(cx, "composer-input");
    draw(cx);
    let input = cx.debug_bounds("composer-input").unwrap();
    let remove = cx.debug_bounds("attachment-0").unwrap();
    let header = cx.debug_bounds("session-tab-viewport").unwrap();
    view.update(cx, |app, cx| app.on_push(PushEvent::NetworkUnavailable(true), cx));
    draw(cx);
    let state = cx.debug_bounds("connection-status").unwrap();
    assert_eq!(cx.debug_bounds("composer-input"), Some(input));
    assert_eq!(cx.debug_bounds("attachment-0"), Some(remove));
    assert!(remove.top() >= header.bottom(), "{remove:?} {header:?}");
    assert!(!state.intersects(&input) && !state.intersects(&remove));
    assert!(state.top() >= header.bottom() && state.bottom() <= px(568. - crate::sim_keyboard::HEIGHT));
    tap(cx, "send");
    view.update(cx, |app, cx| {
        assert_eq!(app.attach.pending, [photo.clone()]);
        assert_eq!(app.composer.read(cx).text(), "Check this");
        assert_eq!(app.session.transcript.len(), 1);
        // An empty incoming history must not force a full-sized explanation
        // or a clipped retry button under an already-open keyboard.
        app.session.transcript.clear();
        opening(app, cx);
    });
    // Touching a disabled Send can dismiss the keyboard. Refocus as a
    // reader would to continue editing the unsent caption.
    tap(cx, "composer-input");
    draw(cx);
    view.read_with(cx, |app, _| assert!(app.keyboard_up));
    let offline = cx.debug_bounds("connection-status").unwrap();
    assert!(offline.top() >= header.bottom() && !offline.intersects(&remove), "{offline:?} {remove:?}");
    view.update(cx, |app, cx| app.on_push(PushEvent::NetworkUnavailable(false), cx));
    draw(cx);
    advance(cx, SLOW_AFTER);
    let slow = cx.debug_bounds("connection-status").unwrap();
    assert!(slow.top() >= header.bottom() && !slow.intersects(&remove), "{slow:?} {remove:?}");
    assert!(cx.debug_bounds("retry-connection").is_none());
    assert_eq!(cx.debug_bounds("attachment-0"), Some(remove));
    cx.update(|window, cx| window.blur(cx));
    draw(cx);
    let retry = cx.debug_bounds("retry-connection").expect("retry returns with keyboard dismissed");
    assert!(retry.top() >= header.bottom() && retry.bottom() <= cx.debug_bounds("attachment-0").unwrap().top());
    tap(cx, "attachment-0");
    view.read_with(cx, |app, cx| {
        assert!(app.attach.pending.is_empty());
        assert_eq!(app.composer.read(cx).text(), "Check this");
    });
}

#[gpui::test]
fn cached_reader_stays_put_across_connect_slow_and_recovery(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1.6, true, true);
    let (view, cx) = mount(cx);
    cx.simulate_resize(gpui::size(px(320.), px(568.)));
    view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        app.session.session_id = Some("known".into());
        app.session.phase = ConnectionPhase::Connected;
        app.session.apply(history(serde_json::json!([
            {"role":"assistant","content":"Cached paragraph.\n".repeat(100)}
        ])));
        app.follow = false;
        cx.notify();
    });
    draw(cx);
    let scroll = view.read_with(cx, |app, _| app.transcript_scroll.clone());
    scroll.set_offset(gpui::point(px(0.), px(-180.)));
    draw(cx);
    let before = (scroll.bounds(), scroll.offset());
    let editor = cx.debug_bounds("composer-input").unwrap();
    for (phase, wait) in [
        (ConnectionPhase::Connecting, Duration::from_secs(2)),
        (ConnectionPhase::Provisioning { message: "Checking workspace".into() }, Duration::from_secs(3)),
        (ConnectionPhase::Reconnecting { attempt: 1 }, Duration::ZERO),
        (ConnectionPhase::Connected, Duration::ZERO),
    ] {
        let ready = phase == ConnectionPhase::Connected;
        view.update(cx, |app, cx| {
            app.session.apply(ConnectionOutput::Phase(phase));
            cx.notify();
        });
        draw(cx);
        advance(cx, wait);
        assert_eq!(cx.debug_bounds("connection-status").is_none(), ready);
        assert!(cx.debug_bounds("retry-connection").is_none());
        assert_eq!((scroll.bounds(), scroll.offset()), before);
        assert_eq!(cx.debug_bounds("composer-input"), Some(editor));
    }
}

#[gpui::test]
fn a_quiet_turn_is_not_a_disconnect_and_interruption_is_not_a_failed_turn(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.session_id = Some("known".into());
        app.session.phase = ConnectionPhase::Connected;
        app.session
            .apply_intent(LocalIntent::UserSentMessage("A long task".into()));
        cx.notify();
    });
    draw(cx);
    advance(cx, Duration::from_secs(90));
    assert!(cx.debug_bounds("connection-status").is_none());
    let row = cx.debug_bounds("transcript-activity").unwrap();
    for health in [LinkHealth::Slow, LinkHealth::Interrupted, LinkHealth::Healthy] {
        view.update(cx, |app, cx| {
            app.session.apply(ConnectionOutput::LinkHealth(health));
            assert!(app.session.is_processing);
            assert!(app.session.error_banner.is_none());
            cx.notify();
        });
        draw(cx);
        assert_eq!(
            cx.debug_bounds("connection-status").is_some(),
            health != LinkHealth::Healthy
        );
        assert!(cx.debug_bounds("retry-connection").is_none());
        assert_eq!(cx.debug_bounds("activity-elapsed").is_some(), health == LinkHealth::Healthy);
        assert_eq!(cx.debug_bounds("transcript-activity"), Some(row));
    }
    view.update(cx, |app, cx| {
        app.session
            .apply(ConnectionOutput::Phase(ConnectionPhase::Reconnecting {
                attempt: 1,
            }));
        app.session.apply(ConnectionOutput::LinkHealth(LinkHealth::Slow));
        assert_eq!(app.session.link_health, LinkHealth::Healthy);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("connection-status").is_some());
    assert!(cx.debug_bounds("transcript-activity").is_none());
    view.update(cx, |app, cx| {
        app.session
            .apply(ConnectionOutput::Phase(ConnectionPhase::Connected));
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("connection-status").is_none());
}
