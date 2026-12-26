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

#[test]
fn outage_age_is_elapsed_not_a_last_seen_date_or_a_countdown() {
    const START: u64 = 1_735_689_600_123;
    let at = |ms| SystemTime::UNIX_EPOCH + Duration::from_millis(ms);
    let phone = Notice::new(Kind::Phone, Some(at(START)));
    for (ms, age, speech, next) in [
        (0, "0s", "0 seconds", 1_000),
        (1_999, "1s", "1 second", 2_000),
        (17_000, "17s", "17 seconds", 18_000),
        (59_999, "59s", "59 seconds", 60_000),
        (60_000, "1m", "1 minute", 120_000),
        (3_599_999, "59m", "59 minutes", 3_600_000),
        (3_600_000, "1h", "1 hour", 7_200_000),
        (86_400_123, "1d", "1 day", 172_800_000),
        (29 * 86_400_000, "4w", "4 weeks", 30 * 86_400_000),
        (30 * 86_400_000, "1mo", "1 month", 60 * 86_400_000),
    ] {
        let now = at(START + ms);
        assert_eq!(phone.title_at(now, 40), format!("Phone offline · {age}"));
        assert_eq!(phone.spoken_title_at(now), format!("Phone offline for {speech}"));
        assert_eq!(phone.age(now).unwrap().next_ms, START + next);
    }
    let rewind = at(START - 5_000);
    assert_eq!(phone.title_at(rewind, 40), "Phone offline · 0s");
    assert_eq!(phone.age(rewind).unwrap().next_ms, START - 4_000);
    assert!(Notice::new(Kind::Connecting, None).age(at(START)).is_none());
}

#[test]
fn compact_diagnoses_keep_the_cause_and_never_blame_the_phone_for_a_read() {
    use ReadFailure::*;
    let since = SystemTime::UNIX_EPOCH;
    let now = since + Duration::from_secs(17);
    for (failure, name) in [
        (Unreachable, "Sync relay unreachable"), (Timeout, "Sync timed out"),
        (Unauthorized, "Sync needs sign-in"), (Forbidden, "Sync access denied"),
        (Missing, "Synced chat not found"), (Unsupported, "Sync not supported"),
        (RateLimited, "Sync rate limited"), (Server, "Sync service error"),
        (Invalid, "Invalid sync response"),
    ] {
        let issue: Notice = ReadOutage { failure, since }.into();
        assert_eq!(issue.title_at(now, 40), format!("{name} · 17s"));
        let small = issue.title_at(now, 15);
        assert!(small.ends_with("17s"), "{small}");
        assert!(!small.contains("Phone") && !small.contains("Sync error"), "{small}");
    }
    for (kind, expected) in [
        (Kind::Retrying(2), "Reconnecting to Cloud (2)"),
        (Kind::Interrupted, "Cloud stream interrupted"),
        (Kind::Disconnected, "Cloud disconnected"),
        (Kind::Paused, "Workspace paused"),
        (Kind::History, "Cloud history unavailable"),
        (Kind::Computer, "Computer chat inactive"),
        (Kind::Hosted, "Serverless sync failed"),
    ] {
        let issue = Notice::new(kind, Some(since));
        assert_eq!(issue.title_at(now, 40), format!("{expected} · 17s"));
        assert!(issue.title_at(now, 15).ends_with("17s"));
    }
}

#[gpui::test]
fn sign_in_status_fits_without_moving_the_form_or_clipping_the_heading(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| app.sign_out(cx));
    for (w, h, scale, top, bottom) in [
        (360., 640., 1., 24., 24.),
        (320., 568., 1.6, 20., 0.),
        (390., 844., 1., 47., 34.),
    ] {
        let _settings = crate::system::settings_fixture(scale, true, true);
        cx.simulate_resize(gpui::size(px(w), px(h)));
        view.update(cx, |app, cx| {
            app.device = Some((w, h));
            app.safe = SafeArea { top, bottom };
            cx.notify();
        });
        let mut resting = None;
        for unavailable in [false, true, false] {
            view.update(cx, |app, cx| app.on_push(PushEvent::NetworkUnavailable(unavailable), cx));
            draw(cx);
            let hero = cx.debug_bounds("interactive-hero-donut").unwrap();
            let title = cx.debug_bounds("sign-in-heading").unwrap();
            let apple = cx.debug_bounds("sign-in-with-apple").unwrap();
            let email = cx.debug_bounds("email-input").unwrap();
            let submit = cx.debug_bounds("submit-sign-in").unwrap();
            assert!(hero.top() >= px(top) && hero.bottom() <= title.top(), "{w}pt: {hero:?} {title:?}");
            assert!(title.bottom() <= apple.top(), "{w}pt: {title:?} {apple:?}");
            assert!(submit.bottom() <= px(h - bottom));
            let controls = (apple, email, submit);
            assert_eq!(*resting.get_or_insert(controls), controls, "{w}pt: moving targets");
            let status = cx.debug_bounds("sign-in-status");
            assert_eq!(status.is_some(), unavailable);
            if let Some(status) = status {
                assert!(status.top() >= submit.bottom() && status.bottom() <= px(h - bottom), "{w}pt: {status:?}");
            }
        }
    }
}

#[gpui::test]
fn offline_sign_in_keeps_the_active_field_and_guidance_above_the_keyboard(cx: &mut TestAppContext) {
    if std::env::var("JCODE_MOBILE_KEYBOARD").as_deref() == Ok("0") {
        return;
    }
    let _settings = crate::system::settings_fixture(1.6, true, false);
    let (view, cx) = mount(cx);
    cx.simulate_resize(gpui::size(px(320.), px(568.)));
    view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        app.sign_out(cx);
    });
    for (selector, code_step, text) in [("email-input", false, "reader@example.test"), ("code-input", true, "123")] {
        view.update(cx, |app, cx| {
            app.login_token = code_step.then(|| "local-token".to_owned());
            cx.notify();
        });
        tap(cx, selector);
        cx.simulate_input(text);
        draw(cx);
        let input = cx.debug_bounds(selector).unwrap();
        let submit = cx.debug_bounds("submit-sign-in").unwrap();
        view.update(cx, |app, cx| {
            assert!(app.keyboard_up);
            app.on_push(PushEvent::NetworkUnavailable(true), cx);
        });
        draw(cx);
        let status = cx.debug_bounds("sign-in-status").unwrap();
        assert_eq!(cx.debug_bounds(selector), Some(input));
        assert_eq!(cx.debug_bounds("submit-sign-in"), Some(submit));
        assert!(input.top() >= px(20.) && input.bottom() <= submit.top());
        assert!(submit.bottom() <= status.top() && status.bottom() <= px(568. - crate::sim_keyboard::HEIGHT), "{status:?}");
        view.update(cx, |app, cx| {
            app.on_push(PushEvent::NetworkUnavailable(false), cx);
            assert!(!app.signing_in);
            let field = if code_step { &app.code } else { &app.email };
            assert_eq!(field.read(cx).text(), text);
        });
        draw(cx);
        assert_eq!(cx.debug_bounds(selector), Some(input));
        cx.update(|window, cx| window.blur(cx));
        draw(cx);
    }
}

#[gpui::test]
fn phone_loss_survives_sign_out_without_erasing_new_login_input(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1.6, true, true);
    let (view, cx) = mount(cx);
    cx.simulate_resize(gpui::size(px(320.), px(568.)));
    let since = view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        app.on_push(PushEvent::NetworkUnavailable(true), cx);
        let since = app.phone_offline_since.unwrap();
        app.sign_out(cx);
        app.email.update(cx, |input, cx| input.set_text("draft@example.invalid", cx));
        since
    });
    draw(cx);
    let status = cx.debug_bounds("sign-in-status").unwrap();
    assert!(status.left() >= px(0.) && status.right() <= px(320.) && status.bottom() <= px(568.), "{status:?}");
    tap(cx, "submit-sign-in");
    view.update(cx, |app, cx| {
        assert_eq!(app.phone_offline_since, Some(since));
        assert!(!app.signing_in);
        app.on_push(PushEvent::NetworkUnavailable(false), cx);
        assert_eq!(app.email.read(cx).text(), "draft@example.invalid");
        assert!(!app.signing_in && app.login_token.is_none());
    });
    draw(cx);
    assert!(cx.debug_bounds("sign-in-status").is_none());
}

#[gpui::test]
fn visible_outage_only_ticks_at_the_next_unit_and_stops_on_recovery(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1.6, true, true);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("known".into());
        app.on_push(PushEvent::NetworkUnavailable(true), cx);
        app.phone_offline_since = Some(SystemTime::now() - Duration::from_secs(150));
        assert_eq!(app.connection_status_text().as_deref(), Some("Phone offline · 2m"));
    });
    draw(cx);
    draw(cx);
    cx.dispatcher.run_until_parked();
    let wakes = Rc::new(Cell::new(0));
    let _observe = cx.update(|_, cx| {
        let wakes = wakes.clone();
        cx.observe(&view, move |_, _| wakes.set(wakes.get() + 1))
    });
    cx.executor().advance_clock(Duration::from_secs(15));
    assert_eq!(wakes.get(), 0, "don't repaint seconds for a minute label");
    cx.executor().advance_clock(Duration::from_secs(16));
    assert_eq!(wakes.get(), 1, "one timer across repeated renders");
    view.update(cx, |app, cx| {
        app.phone_offline_since = Some(SystemTime::now() - Duration::from_secs(17));
        cx.notify();
    });
    draw(cx);
    cx.dispatcher.run_until_parked();
    view.update(cx, |app, cx| app.on_push(PushEvent::NetworkUnavailable(false), cx));
    draw(cx);
    draw(cx);
    assert!(cx.debug_bounds("connection-status").is_none());
    wakes.set(0);
    cx.executor().advance_clock(Duration::from_secs(60));
    assert_eq!(wakes.get(), 0, "no timer after recovery");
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
    assert!(cx.debug_bounds("start-suggestions").is_none());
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
    tap(cx, "connection-status");
    draw(cx);
    let help = cx.debug_bounds("connection-advice").expect("visible recovery advice");
    assert!(help.left() >= px(0.) && help.right() <= px(320.) && help.bottom() < jump.top());
    assert_eq!((scroll.bounds(), scroll.offset()), before);
    assert_eq!(cx.debug_bounds("composer-input"), Some(editor));
    assert_eq!(cx.debug_bounds("connection-status"), Some(pill));
    assert!(cx.debug_bounds("retry-connection").is_none());
    tap(cx, "connection-status");
    draw(cx);
    assert!(cx.debug_bounds("connection-advice").is_none());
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
    tap(cx, "connection-status");
    draw(cx);
    let advice = cx.debug_bounds("connection-advice").unwrap();
    assert!(!advice.intersects(&input) && !advice.intersects(&remove));
    assert!(state.contains(&advice.center()), "advice={advice:?}, pill={state:?}");
    assert_eq!(cx.debug_bounds("composer-input"), Some(input));
    assert_eq!(cx.debug_bounds("attachment-0"), Some(remove));
    view.read_with(cx, |app, _| assert!(app.keyboard_up));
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
fn cached_advice_is_read_only_and_scoped_to_the_visible_outage(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1.6, true, true);
    let (view, cx) = mount(cx);
    cx.simulate_resize(gpui::size(px(320.), px(568.)));
    let (tab, epoch) = view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        app.session.session_id = Some("known".into());
        app.session.phase = ConnectionPhase::Connected;
        app.session.apply(history(serde_json::json!([
            {"role":"assistant","content":"Cached paragraph.\n".repeat(100)}
        ])));
        app.follow = false;
        app.composer.update(cx, |input, cx| input.set_text("Not sent", cx));
        app.session.apply(ConnectionOutput::Phase(ConnectionPhase::Reconnecting { attempt: 1 }));
        cx.notify();
        (app.active_tab, app.session.connection_epoch)
    });
    draw(cx);
    let scroll = view.read_with(cx, |app, _| app.transcript_scroll.clone());
    scroll.set_offset(gpui::point(px(0.), px(-180.)));
    draw(cx);
    let before = (scroll.bounds(), scroll.offset());
    tap(cx, "connection-status");
    draw(cx);
    let advice = cx.debug_bounds("connection-advice").unwrap();
    assert_eq!((scroll.bounds(), scroll.offset()), before);
    // The glass tip must not consume a scroll over the first message.
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: advice.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-40.))),
        touch_phase: gpui::TouchPhase::Moved,
        modifiers: Default::default(),
    });
    draw(cx);
    assert!(scroll.offset().y < before.1.y);
    let before = (scroll.bounds(), scroll.offset());
    view.update(cx, |app, cx| {
        app.session.apply(ConnectionOutput::Phase(ConnectionPhase::Reconnecting { attempt: 2 }));
        cx.notify();
    });
    advance(cx, Duration::from_secs(3));
    assert!(cx.debug_bounds("connection-advice").is_some());
    advance(cx, Duration::from_secs(4));
    assert!(cx.debug_bounds("connection-advice").is_none());
    tap(cx, "connection-status");
    view.update(cx, |app, cx| app.on_push(PushEvent::NetworkUnavailable(true), cx));
    draw(cx);
    assert!(cx.debug_bounds("connection-advice").is_none(), "don't keep Cloud advice over a phone outage");
    tap(cx, "connection-status");
    draw(cx);
    assert!(cx.debug_bounds("connection-advice").is_some());
    assert_eq!((scroll.bounds(), scroll.offset()), before);
    view.update(cx, |app, cx| {
        assert_eq!(app.session.connection_epoch, epoch);
        assert!(!app.follow && app.connection.is_none() && app.auto_send.is_none());
        assert_eq!(app.composer.read(cx).text(), "Not sent");
        assert_eq!(app.session.transcript.len(), 1);
        app.new_tab(cx);
    });
    draw(cx);
    assert!(cx.debug_bounds("connection-advice").is_none());
    view.update(cx, |app, cx| app.focus_tab(tab, cx));
    draw(cx);
    assert!(cx.debug_bounds("connection-advice").is_none());
    tap(cx, "connection-status");
    view.update(cx, |app, cx| {
        app.on_push(PushEvent::NetworkUnavailable(false), cx);
        app.session.apply(ConnectionOutput::Phase(ConnectionPhase::Connected));
    });
    draw(cx);
    assert!(cx.debug_bounds("connection-advice").is_none());
    assert!(cx.debug_bounds("connection-status").is_none());
    assert_eq!((scroll.bounds(), scroll.offset()), before);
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
