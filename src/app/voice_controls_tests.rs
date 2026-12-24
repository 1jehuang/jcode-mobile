//! Offline wheel ownership regressions. Capture is seeded, never started natively.
use super::*;
use crate::app::{MobileApp, SafeArea, init};
use crate::voice_gesture::{Action as VoiceAction, State as VoiceGestureState};
use gpui::{Modifiers, ScrollDelta, TestAppContext, point};
use std::time::Duration;

fn wheel(dy: f32, touch_phase: TouchPhase) -> ScrollWheelEvent {
    ScrollWheelEvent {
        position: point(px(100.), px(200.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
        touch_phase,
        modifiers: Modifiers::default(),
    }
}

fn seed_startup(app: &mut MobileApp, distance: f32) {
    app.screen = Screen::Chat;
    assert_eq!(app.feel.voice_gesture.feed(-distance, false), vec![VoiceAction::Start]);
    app.feel.voice_pan_ended = false;
    app.feel.voice_wheel_at = Some(Instant::now());
    app.voice.starting = true;
    app.voice.busy = true;
    app.voice.auto_send = true;
}

#[gpui::test]
fn pulling_voice_mic_reveals_below_input_without_reflow(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    cx.simulate_resize(gpui::size(px(390.), px(844.)));
    // Gesture bounds are recorded a frame after layout, including after resize.
    for _ in 0..3 {
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }
    let transcript = view.read_with(cx, |app, _| {
        assert!(app.offline, "this regression must never start native capture");
        assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Idle);
        app.feel.g.transcript.expect("chat transcript must be laid out")
    });
    assert!(cx.debug_bounds("voice-overscroll-semicircle").is_none());
    assert!(cx.debug_bounds("voice-overscroll-mic").is_none());

    let composer = cx.debug_bounds("chat-composer").expect("input line");
    let mut previous_height = px(0.);
    for delta in [-20., -10.] {
        view.update(cx, |app, cx| {
            // Feed the recognizer directly, bypassing offline input eligibility.
            assert!(app.feel.voice_gesture.feed(delta, false).is_empty());
            assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Pulling);
            assert!(app.feel.voice_gesture.pull < crate::voice_gesture::START);
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("voice-overscroll-semicircle").is_none());
        let reveal = cx.debug_bounds("voice-control").expect("overscroll reveal");
        let mic = cx.debug_bounds("voice-overscroll-mic").expect("bare mic");
        let moved_composer = cx.debug_bounds("chat-composer").unwrap();
        assert!(reveal.size.height > previous_height, "pull must uncover more space");
        assert!(reveal.size.height <= px(crate::voice_visual::HEIGHT));
        assert_eq!(mic.size, gpui::size(px(20.), px(26.)));
        assert!(reveal.top() >= moved_composer.bottom() - px(1.),
            "mic reveal belongs below the whole input line, not inside the transcript");
        assert!((f32::from(moved_composer.bottom() - (composer.bottom() - reveal.size.height))).abs() <= 1.);
        assert_eq!(moved_composer.size, composer.size);
        previous_height = reveal.size.height;
        // Let the recorded bounds catch up, so a reflow cannot hide for a frame.
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        view.read_with(cx, |app, _| {
            let moved = app.feel.g.transcript.unwrap();
            assert_eq!(moved.size, transcript.size, "overscroll must not reflow the transcript");
            assert!((f32::from(moved.top() - (transcript.top() - previous_height))).abs() <= 1.,
                "transcript and input line must travel upward together");
            assert!(!app.voice.starting && !app.voice.busy);
            assert!(app.voice.recording.is_none());
        });
    }
    view.update(cx, |app, cx| {
        assert!(app.feel.voice_gesture.release().is_empty());
        app.feel.voice_gesture.snap_to_target();
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("voice-overscroll-mic").is_none());
    assert_eq!(cx.debug_bounds("chat-composer"), Some(composer));
}

#[cfg(any(target_os = "ios", target_os = "android", target_os = "linux"))]
#[gpui::test]
fn voice_pull_hint_tap_focuses_the_editor_without_recording(cx: &mut TestAppContext) {
    use super::super::navigation_coverage::{draw, mount, tap};

    let (view, cx) = mount(cx);
    draw(cx);
    assert!(
        cx.debug_bounds("voice-pull-hint").is_none(),
        "offline fixture"
    );
    let editor = view.update(cx, |app, cx| {
        // Render as eligible without installing a transport or microphone.
        app.offline = false;
        cx.notify();
        app.composer.clone()
    });
    cx.update(|window, cx| assert!(!editor.read(cx).is_focused(window)));
    tap(cx, "voice-pull-hint");
    draw(cx);
    cx.update(|window, cx| {
        let app = view.read(cx);
        assert!(editor.read(cx).is_focused(window));
        assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Idle);
        assert!(app.voice.preparation.is_none() && !app.voice.sending());
        assert!(!app.voice.starting && !app.voice.busy && app.voice.recording.is_none());
        assert!(app.session.transcript.is_empty() && app.connection.is_none());
    });
    cx.simulate_input("draft");
    draw(cx);
    assert!(cx.debug_bounds("voice-pull-hint").is_none());
    editor.read_with(cx, |input, _| assert_eq!(input.text(), "draft"));
}

#[cfg(any(target_os = "ios", target_os = "android", target_os = "linux"))]
#[gpui::test]
fn voice_pull_hint_fits_the_empty_editor_without_moving_controls(cx: &mut TestAppContext) {
    use super::super::navigation_coverage::{draw, mount};

    let (view, cx) = mount(cx);
    let layout = |cx: &mut gpui::VisualTestContext| {
        ["chat-composer", "attach-photo", "composer-input", "send"]
            .map(|id| cx.debug_bounds(id).unwrap())
    };
    for (width, height, scale) in [(390., 844., 1.), (320., 568., 1.6), (320., 568., 2.)] {
        let _settings = crate::system::settings_fixture(scale, false, false);
        cx.simulate_resize(gpui::size(px(width), px(height)));
        view.update(cx, |app, cx| {
            app.device = Some((width, height));
            app.offline = false;
            app.composer.update(cx, |input, cx| input.set_text("", cx));
            cx.notify();
        });
        draw(cx);
        let bounds = layout(cx);
        let [_, attach, input, send] = bounds;
        let hint = cx
            .debug_bounds("voice-pull-hint")
            .expect("empty editor cue");
        assert!(hint.size.width > px(0.) && hint.size.height > px(0.));
        assert!(
            hint.size.width + px(2.) <= input.size.width,
            "keep room for the caret"
        );
        assert!(
            hint.left() >= input.left()
                && hint.right() <= input.right()
                && hint.top() >= input.top()
                && hint.bottom() <= input.bottom(),
            "{width}pt at {scale}x: {hint:?} clipped by {input:?}"
        );
        assert!(attach.right() <= hint.left() && hint.right() <= send.left());

        for draft in [" ", "Draft"] {
            view.update(cx, |app, cx| {
                app.composer
                    .update(cx, |input, cx| input.set_text(draft, cx));
                cx.notify();
            });
            draw(cx);
            assert!(
                cx.debug_bounds("voice-pull-hint").is_none(),
                "overlaps {draft:?}"
            );
            assert_eq!(
                layout(cx),
                bounds,
                "{width}pt at {scale}x: cue must not reserve space"
            );
        }
    }
}

#[cfg(any(target_os = "ios", target_os = "android", target_os = "linux"))]
#[gpui::test]
fn voice_pull_hint_yields_to_blockers_and_a_shallow_pull(cx: &mut TestAppContext) {
    use super::super::navigation_coverage::{draw, mount, touch_at};

    let _settings = crate::system::settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    for phase in ["busy", "starting", "picker", "attachments", "idle"] {
        view.update(cx, |app, cx| {
            app.account.as_mut().unwrap().api_key.clear();
            app.offline = false;
            app.voice.busy = phase == "busy";
            app.voice.starting = phase == "starting";
            app.model_picker = phase == "picker";
            app.attach.menu = phase == "attachments";
            cx.notify();
        });
        draw(cx);
        assert_eq!(
            cx.debug_bounds("voice-pull-hint").is_some(),
            phase == "idle",
            "{phase}"
        );
    }
    // Pull on the actual words without crossing START. Reduce Motion lets us
    // check the return in the release frame without a spring or a clock.
    let hint = cx.debug_bounds("voice-pull-hint").unwrap();
    let moved = hint.center() - point(px(0.), px(24.));
    touch_at(cx, 17, TouchPhase::Started, hint.center());
    touch_at(cx, 17, TouchPhase::Moved, moved);
    assert!(cx.debug_bounds("voice-pull-hint").is_none());
    assert!(cx.debug_bounds("voice-overscroll-mic").is_some());
    view.read_with(cx, |app, _| {
        assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Pulling);
        assert!(!app.voice.starting && app.voice.recording.is_none());
    });
    touch_at(cx, 17, TouchPhase::Ended, moved);
    assert!(cx.debug_bounds("voice-overscroll-mic").is_none());
    assert_eq!(cx.debug_bounds("voice-pull-hint"), Some(hint));
}

#[cfg(any(target_os = "ios", target_os = "linux"))]
#[gpui::test]
fn supported_preview_accepts_only_deliberate_bottom_overscroll(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        // Eligibility only. Never start a microphone or contact the fixture account.
        app.offline = false;
        app.feel.g.transcript = Some(gpui::Bounds::new(
            point(px(0.), px(0.)), gpui::size(px(390.), px(600.)),
        ));
        // A swipe that starts on the transcript, not the input line, is ignored.
        app.feel.rec.borrow_mut().composer = Some(gpui::Bounds::new(
            point(px(0.), px(700.)), gpui::size(px(390.), px(52.)),
        ));
        assert!(!app.voice_wheel_eligible(&wheel(-80., TouchPhase::Moved)));
        app.feel.rec.borrow_mut().composer = app.feel.g.transcript;
        assert!(app.voice_wheel_eligible(&wheel(-80., TouchPhase::Moved)));
        assert!(!app.voice_wheel_eligible(&wheel(80., TouchPhase::Moved)));
        assert!(!app.voice_wheel_eligible(&wheel(-80., TouchPhase::Ended)));
        assert!(!app.voice_wheel_eligible(&wheel(-80., TouchPhase::Cancelled)));
        let mut outside = wheel(-80., TouchPhase::Moved);
        outside.position = point(px(500.), px(200.));
        assert!(!app.voice_wheel_eligible(&outside));
        let mut horizontal = wheel(-80., TouchPhase::Moved);
        horizontal.delta = ScrollDelta::Pixels(point(px(200.), px(-80.)));
        assert!(!app.voice_wheel_eligible(&horizontal));
        app.drawer_open = true;
        assert!(!app.voice_wheel_eligible(&wheel(-80., TouchPhase::Moved)));
        app.drawer_open = false;
        app.feel.voice_pan_ended = true;
        assert!(!app.voice_wheel_eligible(&wheel(-80., TouchPhase::Moved)));
        app.offline = true;
        app.cancel_voice(cx);
        cx.notify();
    });
}

#[gpui::test]
fn voice_phases_reuse_controls_without_resizing_chat(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    cx.simulate_resize(gpui::size(px(390.), px(844.)));
    view.update(cx, |app, cx| {
        assert!(app.offline, "seed state only, never capture or network");
        app.composer.update(cx, |input, cx| input.set_text("Keep this draft", cx));
        cx.notify();
    });
    for _ in 0..3 {
        cx.update(|window, cx| { window.refresh(); window.draw(cx).clear(cx); });
    }
    let composer = cx.debug_bounds("chat-composer").unwrap();
    let input = cx.debug_bounds("composer-input").unwrap();
    let metadata = cx.debug_bounds("chat-metadata").unwrap();
    let send = cx.debug_bounds("send").expect("existing composer send button");
    let transcript = view.read_with(cx, |app, _| app.feel.g.transcript.unwrap());

    for phase in ["pulling", "preparing", "released preparing", "transcribing", "cancelled"] {
        view.update(cx, |app, cx| {
            match phase {
                "pulling" => {
                    assert!(app.feel.voice_gesture.feed(-20., false).is_empty());
                    assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Pulling);
                }
                "preparing" => {
                    app.feel.voice_gesture.reset();
                    seed_startup(app, 400.);
                    app.feel.voice_phased = true;
                }
                "released preparing" => {
                    assert!(app.feel_voice_wheel(&wheel(0., TouchPhase::Ended), cx));
                    assert!(app.voice.stop_requested);
                }
                "transcribing" => {
                    app.voice.starting = false;
                    app.voice.busy = true;
                    app.voice.auto_send = true;
                    app.voice.stop_requested = false;
                }
                "cancelled" => {} // Click the rendered replacement send control below.
                _ => unreachable!(),
            }
            cx.notify();
        });
        if phase == "cancelled" {
            let cancel = cx.debug_bounds("cancel-dictation").expect("transcription cancel button");
            cx.simulate_click(cancel.center(), Modifiers::default());
        }
        // Recorded transcript bounds lag layout by a frame. Check settled sizes,
        // not absolute y: the pull and processing reveal intentionally move the chat.
        for _ in 0..3 {
            cx.update(|window, cx| { window.refresh(); window.draw(cx).clear(cx); });
        }
        let current = cx.debug_bounds("chat-composer").unwrap();
        assert_eq!(current.size, composer.size, "{phase}: no status rows or cards may grow composer");
        assert_eq!(cx.debug_bounds("composer-input").unwrap().size, input.size, "{phase}");
        assert_eq!(cx.debug_bounds("chat-metadata").unwrap().size, metadata.size, "{phase}");
        view.read_with(cx, |app, cx| {
            assert!(app.offline);
            assert!(app.voice.recording.is_none(), "no real capture in {phase}");
            assert_eq!(app.feel.g.transcript.unwrap().size, transcript.size, "{phase}: no transcript reflow or status card");
            assert!(app.session.transcript.is_empty());
            assert_eq!(app.composer.read(cx).text(), "Keep this draft");
            if phase == "cancelled" {
                assert!(!app.voice.starting && !app.voice.busy && !app.voice.auto_send && !app.voice.stop_requested);
                assert!(app.voice.status().is_none());
                assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Idle);
                assert!(app.feel.voice_wheel_at.is_none());
            }
        });
        if matches!(phase, "preparing" | "released preparing" | "transcribing") {
            let cancel = cx.debug_bounds("cancel-dictation").expect("reuse send button for cancellation");
            assert_eq!(cancel.size, send.size, "{phase}: cancel replaces existing round send control");
            assert!(cancel.left() >= current.left() && cancel.right() <= current.right());
            assert!(cancel.top() >= current.top() && cancel.bottom() <= current.bottom());
            assert!(cx.debug_bounds("send").is_none(), "cancel must replace, not supplement, send");
        } else {
            assert!(cx.debug_bounds("cancel-dictation").is_none());
            assert_eq!(cx.debug_bounds("send").unwrap().size, send.size);
        }
        if phase == "preparing" {
            let stop = cx.debug_bounds("stop-dictation").expect("active mic offers manual stop");
            assert!(stop.top() >= current.bottom() - px(1.), "stop belongs below composer, not in a new composer row");
            assert!(cx.debug_bounds("voice-overscroll-mic").is_some());
        } else {
            assert!(cx.debug_bounds("stop-dictation").is_none(), "{phase}: no redundant stop");
        }
    }
}

#[gpui::test]
fn active_voice_has_a_rendered_stop_and_send_control(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    cx.simulate_resize(gpui::size(px(390.), px(844.)));
    view.update(cx, |app, cx| {
        seed_startup(app, 400.);
        app.feel.voice_phased = true;
        app.composer.update(cx, |input, cx| input.set_text("Keep this draft", cx));
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let stop = cx.debug_bounds("stop-dictation").expect("active capture offers manual stop");
    cx.simulate_click(stop.center(), Modifiers::default());
    view.update(cx, |app, cx| {
        assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Idle);
        assert!(app.feel.voice_pan_ended && app.feel.voice_wheel_at.is_none());
        assert!(!app.feel_voice_wheel(&wheel(0., TouchPhase::Ended), cx));
        assert!(app.voice.stop_requested);
        assert!(app.voice.starting && app.voice.auto_send);
        assert!(app.voice.status().unwrap().contains("Finishing microphone startup"));
        assert_eq!(app.composer.read(cx).text(), "Keep this draft");
        assert!(app.session.transcript.is_empty());
    });
}

#[cfg(any(target_os = "ios", target_os = "linux"))]
#[gpui::test]
fn native_touch_pan_enters_voice_and_release_finishes_mocked_capture(cx: &mut TestAppContext) {
    cx.update(init);
    for terminal in [TouchPhase::Ended, TouchPhase::Cancelled] {
        native_voice_pan(cx, terminal);
    }
}

#[cfg(any(target_os = "ios", target_os = "linux"))]
fn native_voice_pan(cx: &mut TestAppContext, terminal: TouchPhase) {
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    cx.simulate_resize(gpui::size(px(390.), px(844.)));
    // Recorded gesture bounds lag layout by one frame after resizing.
    for _ in 0..3 {
        cx.update(|window, cx| { window.refresh(); window.draw(cx).clear(cx); });
    }
    let at = view.read_with(cx, |app, _| app.feel.rec.borrow().composer.unwrap().center());
    view.update(cx, |app, _| app.offline = false);
    let dispatch = |cx: &mut gpui::VisualTestContext, phase, position| {
        cx.update(|window, cx| {
            window.dispatch_event(gpui::PlatformInput::Touch(gpui::TouchEvent {
                id: gpui::TouchId(701), phase, position,
                predicted_position: None, force: None,
            }), cx);
            window.draw(cx).clear(cx);
        });
    };
    dispatch(cx, TouchPhase::Started, at);
    let moved = at - point(px(0.), px(20.));
    dispatch(cx, TouchPhase::Moved, moved);
    view.update(cx, |app, _| {
        assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Pulling,
            "at={at:?}, transcript={:?}, ended={}, phased={}, tracked={}, eligible={}, offset={:?}, max={:?}, offline={}, screen={:?}, drawer={}, git={}",
            app.feel.g.transcript, app.feel.voice_pan_ended, app.feel.voice_phased,
            app.feel.voice_wheel_at.is_some(), app.scene_allows_voice(),
            app.transcript_scroll.offset(), app.transcript_scroll.max_offset(),
            app.offline, app.screen == Screen::Chat, app.drawer_open, app.git_info.open);
        assert!(app.feel.voice_phased && app.feel.voice_wheel_at.is_some());
        // The real touchscreen pan has acquired voice routing below the start
        // threshold. Seed capture now, so tests never access real audio/network.
        app.offline = true;
        seed_startup(app, 80.);
    });
    let deep = at - point(px(0.), px(400.));
    dispatch(cx, TouchPhase::Moved, deep);
    view.read_with(cx, |app, _| {
        assert!(app.feel.voice_gesture.pull > 100.);
        assert!(!app.voice.stop_requested);
    });
    dispatch(cx, terminal, deep);
    view.read_with(cx, |app, _| {
        assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Idle);
        assert!(app.feel.voice_pan_ended && app.feel.voice_wheel_at.is_none());
        if terminal == TouchPhase::Ended {
            assert!(app.voice.stop_requested && app.voice.starting && app.voice.auto_send);
        } else {
            assert!(!app.voice.stop_requested && !app.voice.starting && !app.voice.auto_send);
            assert!(app.voice.status().is_none());
        }
        assert!(app.session.transcript.is_empty());
    });
    assert!(cx.debug_bounds("stop-dictation").is_none());
}

#[gpui::test]
fn quick_voice_reversal_discards_startup_and_recording_even_on_lift(cx: &mut TestAppContext) {
    use crate::voice_stream::Recording;
    use std::sync::atomic::Ordering;
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    cx.simulate_resize(gpui::size(px(390.), px(844.)));
    for starting in [true, false] {
        for phase in [TouchPhase::Moved, TouchPhase::Ended] {
            view.update(cx, |app, cx| {
                app.composer.update(cx, |editor, cx| editor.set_text("Keep this draft", cx));
                seed_startup(app, 80.);
                app.prepare_voice_draft(true, cx);
                let mut cancel = None;
                if !starting {
                    let rec = Recording::test_delayed(Duration::ZERO, Ok("do not send".into()));
                    cancel = Some(rec.cancel_handle());
                    app.voice.recording = Some(rec);
                    app.voice.busy = false;
                    app.voice.starting = false;
                }
                app.feel.voice_retracted = false;
                app.voice.began = Some(Instant::now() - Duration::from_millis(125));
                // The last downward sample can be coalesced into the lift.
                assert!(app.feel_voice_wheel(&wheel(72., phase), cx));
                assert!(!app.voice.starting && !app.voice.busy && !app.voice.auto_send);
                assert!(!app.voice.stop_requested && app.voice.recording.is_none());
                assert!(cancel.is_none_or(|flag| flag.load(Ordering::Acquire)));
                assert!(!app.voice.sending() && app.voice.status().is_none());
                if phase == TouchPhase::Moved {
                    assert!(app.feel_voice_wheel(&wheel(15., TouchPhase::Moved), cx));
                    assert!(app.feel_voice_wheel(&wheel(-100., TouchPhase::Moved), cx));
                    assert!(app.feel_voice_wheel(&wheel(0., TouchPhase::Ended), cx));
                }
                assert!(!app.feel_voice_wheel(&wheel(-120., TouchPhase::Moved), cx));
                assert!(!app.step_voice_motion(1. / 60., false));
                assert_eq!(app.feel.voice_gesture.pull, 0.);
            });
            cx.run_until_parked();
            cx.update(|window, cx| { window.refresh(); window.draw(cx).clear(cx); });
            assert!(cx.debug_bounds("voice-overscroll-mic").is_none());
            assert!(cx.debug_bounds("voice-status").is_none());
            view.read_with(cx, |app, cx| {
                assert!(app.session.transcript.is_empty());
                assert_eq!(app.composer.read(cx).text(), "Keep this draft");
            });
        }
    }
}

#[gpui::test]
fn quick_voice_reversal_keeps_a_previously_finished_message(cx: &mut TestAppContext) {
    use crate::voice_stream::Recording;
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("swipe-test".into());
        app.prepare_voice_draft(true, cx);
        app.voice.recording = Some(Recording::test_delayed(Duration::ZERO, Ok("keep this".into())));
        app.finish_overscroll_voice(cx);
        assert!(app.voice.sending());
        seed_startup(app, 120.);
        app.voice.began = Some(Instant::now());
        assert!(app.feel_voice_wheel(&wheel(120., TouchPhase::Moved), cx));
        assert!(app.feel_voice_wheel(&wheel(0., TouchPhase::Cancelled), cx));
        assert!(!app.voice.busy && !app.voice.auto_send && !app.voice.stop_requested);
        assert!(app.voice.sending());
        app.step_voice_motion(0., true);
        assert_eq!(app.feel.voice_gesture.pull, 0., "old processing must not reopen the mic");
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while view.read_with(cx, |app, _| app.voice.sending()) {
        assert!(Instant::now() < deadline);
        cx.run_until_parked();
        std::thread::yield_now();
    }
    view.read_with(cx, |app, _| {
        assert_eq!(app.session.transcript.len(), 1);
        assert_eq!(app.session.transcript[0].text, "keep this");
    });
}

#[gpui::test]
fn reverse_during_startup_then_pull_again_keeps_the_same_capture(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        MobileApp::new_offline(
            SafeArea {
                top: 20.,
                bottom: 0.,
            },
            window,
            cx,
        )
    });
    view.update(cx, |app, cx| {
        seed_startup(app, 80.);
        app.voice.began = Some(Instant::now() - Duration::from_secs(1));
        app.composer
            .update(cx, |input, cx| input.set_text("Unrelated draft", cx));
        assert!(app.feel_voice_wheel(&wheel(80., TouchPhase::Moved), cx));
        assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Pulling);
        assert!(app.voice.stop_requested);
        assert!(app.voice.status().unwrap().contains("Finishing microphone startup"));
        // Pulling out again before the mic is ready keeps that startup capture
        // instead of finishing it or opening a second microphone.
        assert!(app.feel_voice_wheel(&wheel(-240., TouchPhase::Moved), cx));
        assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Recording);
        assert!(!app.voice.stop_requested && app.voice.starting);
        assert!(app.feel_voice_wheel(&wheel(400., TouchPhase::Moved), cx));
        assert!(app.voice.stop_requested);
        assert!(app.feel_voice_wheel(&wheel(0., TouchPhase::Ended), cx));
        assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Idle);
        assert!(app.feel.voice_wheel_at.is_none() && app.feel.voice_pan_ended);
        assert!(!app.feel_voice_wheel(&wheel(-240., TouchPhase::Moved), cx));
        assert!(app.voice.stop_requested);
        assert!(app.session.transcript.is_empty());
        assert_eq!(app.composer.read(cx).text(), "Unrelated draft");
    });
}

#[gpui::test]
fn one_held_finger_sends_each_pulled_message_in_order(cx: &mut TestAppContext) {
    use crate::voice_stream::Recording;
    use jcode_mobile_core::SessionImage;
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    let first = SessionImage::new("image/jpeg", vec![1]);
    let second = SessionImage::new("image/png", vec![2]);
    let next_draft = SessionImage::new("image/jpeg", vec![3]);
    view.update(cx, |app, cx| {
        app.screen = Screen::Chat;
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("voice-loop".into());
        app.composer.update(cx, |input, cx| input.set_text("Keep this draft", cx));
        app.paste_photo(first.clone(), cx);
        app.feel.voice_wheel_at = Some(Instant::now());
        for (i, text) in ["first thought", "second thought", "third"].into_iter().enumerate() {
            // Seed the capture Start would open. Never touches audio or network.
            // The first segment finalizes slowest, so delivery must reorder.
            let delay = Duration::from_millis([60, 20, 0][i]);
            let text = text.to_string();
            app.prepare_voice_draft(true, cx);
            app.voice.recording = Some(Recording::test_delayed(delay, Ok(text)));
            app.voice.began = Some(Instant::now() - Duration::from_secs(1));
            if i == 0 {
                app.paste_photo(second.clone(), cx);
            }
            assert_eq!(app.feel.voice_gesture.feed(-400., false), vec![VoiceAction::Start]);
            assert!(app.feel.voice_gesture.pull > 100.);
            // Reverse for the first two messages, lift directly for the last.
            if i < 2 {
                assert!(app.feel_voice_wheel(&wheel(400., TouchPhase::Moved), cx));
                assert!(app.feel.voice_gesture.held());
                assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Pulling);
            } else {
                assert!(app.feel_voice_wheel(&wheel(0., TouchPhase::Ended), cx));
                assert!(!app.feel.voice_gesture.held());
                assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Idle);
                assert!(app.feel.voice_wheel_at.is_none() && app.feel.voice_pan_ended);
            }
            assert!(app.voice.recording.is_none(), "segment {i} must leave the mic free");
            assert!(!app.voice.busy && !app.voice.auto_send);
            assert!(app.voice.sending());
        }
        app.paste_photo(next_draft.clone(), cx);
        app.send_draft(cx);
        assert!(app.session.transcript.is_empty());
        assert!(app.voice.status().unwrap().contains("sending voice message"));
        assert!(!app.feel_voice_wheel(&wheel(-240., TouchPhase::Moved), cx));
        assert!(!app.feel_voice_wheel(&wheel(-80., TouchPhase::Ended), cx));
        assert!(app.feel.voice_gesture.release().is_empty());
    });
    cx.run_until_parked();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while view.read_with(cx, |app, _| app.voice.sending()) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
    view.read_with(cx, |app, cx| {
        assert!(!app.voice.sending());
        let sent: Vec<_> = app.session.transcript.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(sent, ["first thought", "second thought", "third"]);
        assert_eq!(app.session.images_for(app.session.transcript[0].id), [first]);
        assert_eq!(app.session.images_for(app.session.transcript[1].id), [second]);
        assert!(app.session.images_for(app.session.transcript[2].id).is_empty());
        assert_eq!(app.attach.pending, [next_draft]);
        assert_eq!(app.composer.read(cx).text(), "Keep this draft");
        assert!(!app.voice.has_error());
    });
}

#[gpui::test]
fn deep_release_posts_speech_once_behind_unconfirmed_computer_messages(cx: &mut TestAppContext) {
    use crate::voice_stream::Recording;
    use jcode_mobile_core::SessionImage;
    use std::io::{BufRead, BufReader, Read, Write};

    // No microphone, desktop daemon or cloud: the real HTTP transport stops at
    // this loopback queue. It never sends a desktop delivery acknowledgement.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        for (i, text) in ["first", "follow-up", "spoken only"].into_iter().enumerate() {
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "no POST for {text}");
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut input = BufReader::new(&socket);
            let mut lines = input.by_ref().lines().map(Result::unwrap);
            assert_eq!(lines.next().unwrap(), "POST /v1/mobile/commands HTTP/1.1");
            let mut size = None;
            for line in lines.take_while(|line| !line.is_empty()) {
                if let Some((key, value)) = line.split_once(':')
                    && key.eq_ignore_ascii_case("content-length")
                {
                    size = Some(value.trim().parse::<usize>().unwrap());
                }
            }
            let mut body = vec![0; size.unwrap()];
            input.read_exact(&mut body).unwrap();
            let mut expected = serde_json::json!({"kind":"message", "session_id":"voice-computer", "text":text});
            if i == 2 {
                expected["images"] = serde_json::json!([{"media_type":"image/jpeg", "data":"EQ=="}]);
            }
            assert_eq!(serde_json::from_slice::<serde_json::Value>(&body).unwrap(), expected);
            let reply = serde_json::json!({"command":{
                "command_id":format!("12345678-1234-1234-1234-{i:012}"), "kind":"message",
                "session_id":"voice-computer", "status":"queued"
            }}).to_string();
            write!(socket, "HTTP/1.1 202 Accepted\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).unwrap();
        }
    });

    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    let photo = SessionImage::new("image/jpeg", vec![17]);
    let later = SessionImage::new("image/jpeg", vec![18]);
    view.update(cx, |app, cx| {
        app.account.as_mut().unwrap().api_base = base;
        let session = serde_json::from_value(serde_json::json!({
            "session_id":"voice-computer", "source":"local", "live":true, "busy":false
        })).unwrap();
        app.open_local_chat(session, None, cx); // Open offline, without GET tasks.
        app.offline = false;
        for text in ["first", "follow-up"] {
            app.composer.update(cx, |input, cx| input.set_text(text, cx));
            app.send_draft(cx);
            app.send_draft(cx); // A duplicate keyboard/touch event owns nothing.
            assert_eq!(app.composer.read(cx).text(), "");
            assert!(app.local_chat_ready(&app.session));
        }
        assert_eq!(app.debug_share_probe.submitted_count, 1, "only one POST in flight");
        app.composer.update(cx, |input, cx| input.set_text("photo caption", cx));
        app.attach.pending.push(photo.clone());
        app.feel.voice_wheel_at = Some(Instant::now());
        app.prepare_voice_draft(true, cx);
        app.voice.recording = Some(Recording::test_delayed(Duration::ZERO, Ok(" spoken only ".into())));
        app.paste_photo(later.clone(), cx);
        assert_eq!(app.feel.voice_gesture.feed(-400., false), vec![VoiceAction::Start]);
        assert!(app.feel_voice_wheel(&wheel(0., TouchPhase::Ended), cx));
        assert!(!app.feel_voice_wheel(&wheel(0., TouchPhase::Ended), cx));
        assert!(app.voice.recording.is_none());
    });
    cx.run_until_parked();
    server.join().unwrap();
    view.update(cx, |app, cx| {
        assert_eq!(app.debug_share_probe.submitted_count, 3);
        assert!(!app.voice.sending() && !app.voice.has_error());
        assert!(app.local_chat_ready(&app.session));
        assert_eq!(app.composer.read(cx).text(), "photo caption");
        assert_eq!(app.attach.pending, [later]);
        assert!(app.connection.is_none() && app.session.transcript.is_empty());
        app.offline = true;
    });
}

#[gpui::test]
fn cancel_discards_every_queued_voice_message(cx: &mut TestAppContext) {
    use crate::voice_stream::Recording;
    use jcode_mobile_core::SessionImage;
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    let photos = [1, 2, 3].map(|n| SessionImage::new("image/jpeg", vec![n]));
    view.update(cx, |app, cx| {
        app.screen = Screen::Chat;
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("voice-loop".into());
        for (i, text) in ["one", "two"].into_iter().enumerate() {
            app.paste_photo(photos[i].clone(), cx);
            app.prepare_voice_draft(true, cx);
            app.voice.recording = Some(Recording::test_delayed(Duration::from_millis(30), Ok(text.into())));
            app.feel.voice_gesture.feed(-240., false);
            let actions = app.feel.voice_gesture.feed(240., false);
            app.apply_voice_gesture(actions, cx);
        }
        assert!(app.voice.sending());
        assert!(app.unreserved_attachments().is_empty());
        // A cancelled deep pull discards both the current recording and the
        // queued segments. A subsequent lift must not revive them.
        app.paste_photo(photos[2].clone(), cx);
        app.prepare_voice_draft(true, cx);
        app.voice.recording = Some(Recording::test_delayed(Duration::ZERO, Ok("three".into())));
        app.feel.voice_wheel_at = Some(Instant::now());
        assert_eq!(app.feel.voice_gesture.feed(-400., false), vec![VoiceAction::Start]);
        assert!(app.feel_voice_wheel(&wheel(0., TouchPhase::Cancelled), cx));
        assert!(app.voice.recording.is_none() && !app.voice.auto_send);
        assert!(!app.feel_voice_wheel(&wheel(0., TouchPhase::Ended), cx));
        assert!(!app.voice.sending());
    });
    std::thread::sleep(Duration::from_millis(80));
    cx.run_until_parked();
    view.read_with(cx, |app, _| {
        assert!(app.session.transcript.is_empty());
        assert!(!app.voice.sending() && !app.voice.has_error());
        assert_eq!(app.unreserved_attachments(), photos);
    });
}

#[gpui::test]
fn failed_queued_segment_keeps_its_live_preview_for_review(cx: &mut TestAppContext) {
    use crate::voice_stream::Recording;
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        app.screen = Screen::Chat;
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("voice-loop".into());
        app.voice.recording = Some(Recording::test_delayed(Duration::ZERO, Err("Network dropped.".into())));
        app.voice.auto_send = true;
        app.voice.seed_live_preview_for_test(app.composer.read(cx).save_draft(), "half a sentence");
        app.feel.voice_gesture.feed(-240., false);
        let actions = app.feel.voice_gesture.feed(240., false);
        app.apply_voice_gesture(actions, cx);
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while view.read_with(cx, |app, _| app.voice.sending()) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "half a sentence");
        assert!(app.session.transcript.is_empty());
        assert!(app.voice.status().unwrap().contains("Live voice draft kept"));
    });
}

#[gpui::test]
fn voice_release_finishes_at_every_depth(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    // Include a final upward delta, a stationary deep lift and reversals on
    // the terminal event, including a reversal all the way through STOP.
    for (distance, release_delta) in [
        (40., 0.), (80., -420.), (240., 0.), (500., 0.),
        (500., 260.), (500., 470.), (500., 500.),
    ] {
        view.update(cx, |app, cx| {
            app.cancel_voice(cx);
            seed_startup(app, distance);
            // Short recordings still send on lift. Only a full reversal
            // needs a deliberate hold to finish instead of discarding.
            let held_ms = if release_delta == distance { 600 } else { 100 };
            app.voice.began = Some(Instant::now() - Duration::from_millis(held_ms));
            assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Recording);
            assert!(!app.voice.stop_requested);
            assert!(app.feel_voice_wheel(&wheel(release_delta, TouchPhase::Ended), cx));
            assert!(app.voice.stop_requested);
            assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Idle);
            assert!(!app.feel.voice_gesture.held());
            assert!(app.feel.voice_wheel_at.is_none() && app.feel.voice_pan_ended);
            assert!(app.voice.starting && app.voice.busy && app.voice.auto_send);
            assert!(!app.can_stop_overscroll_voice());
            assert!(!app.feel_voice_wheel(&wheel(release_delta, TouchPhase::Ended), cx));
            assert!(app.feel.voice_gesture.release().is_empty());
            assert!(app.offline && app.voice.recording.is_none());
            assert!(app.session.transcript.is_empty());
        });
    }
}

#[gpui::test]
fn cancelled_startup_discards_capture_without_transcript(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        MobileApp::new_offline(
            SafeArea {
                top: 20.,
                bottom: 0.,
            },
            window,
            cx,
        )
    });
    view.update(cx, |app, cx| {
        seed_startup(app, 400.);
        assert!(app.feel_voice_wheel(&wheel(0., TouchPhase::Cancelled), cx));
        assert!(
            !app.voice.busy && !app.voice.starting && !app.voice.auto_send && !app.voice.stop_requested
        );
        assert!(app.voice.recording.is_none());
        assert!(app.voice.status().is_none());
        assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Idle);
        assert!(app.feel.voice_wheel_at.is_none());
        assert!(app.feel.voice_pan_ended);
        assert!(!app.feel_voice_wheel(&wheel(-240., TouchPhase::Moved), cx));
        assert!(!app.feel_voice_wheel(&wheel(-240., TouchPhase::Ended), cx));
        assert!(app.session.transcript.is_empty());
        assert!(app.composer.read(cx).text().is_empty());
    });
}

#[gpui::test]
fn unrelated_voice_wheel_end_does_not_stop_tap_dictation(cx: &mut TestAppContext) {
    use crate::voice_stream::Recording;
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        app.voice.recording = Some(Recording::test_delayed(Duration::ZERO, Ok("draft".into())));
        assert!(!app.voice.auto_send && !app.can_stop_overscroll_voice());
        for phase in [TouchPhase::Ended, TouchPhase::Cancelled] {
            assert!(!app.feel_voice_wheel(&wheel(-400., phase), cx));
            assert!(app.voice.recording.is_some());
            assert!(!app.voice.sending() && !app.voice.stop_requested);
        }
        assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Idle);
        assert!(app.feel.voice_wheel_at.is_none());
        assert!(app.session.transcript.is_empty());
        app.cancel_voice(cx);
    });
}

#[gpui::test]
fn explicitly_phased_held_voice_does_not_idle_timeout(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        MobileApp::new_offline(
            SafeArea {
                top: 20.,
                bottom: 0.,
            },
            window,
            cx,
        )
    });
    view.update(cx, |app, cx| {
        seed_startup(app, 80.);
        assert!(app.feel_voice_wheel(&wheel(0., TouchPhase::Started), cx));
        assert!(app.feel.voice_phased);
        assert!(!app.feel.voice_pan_ended);
        assert!(app.feel_voice_wheel(&wheel(-320., TouchPhase::Moved), cx));
        assert!(app.feel.voice_gesture.pull > 100.);
        assert!(!app.voice.stop_requested);
        app.feel.voice_wheel_at = Some(Instant::now() - Duration::from_secs(2));
    });
    // Render invokes feel_wrap's actual wheel fallback, not a synthetic timer.
    cx.update(|window, cx| window.draw(cx).clear(cx));
    view.read_with(cx, |app, _| {
        assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Recording);
        assert!(app.feel.voice_wheel_at.is_some());
        assert!(app.voice.starting && app.voice.busy);
        assert!(app.voice.status().unwrap().contains("Preparing microphone"));
        assert!(app.session.transcript.is_empty());
        assert!(app.feel.voice_gesture.held());
        assert!(!app.voice.stop_requested, "a stationary deep hold must not finish");
    });
    view.update(cx, |app, cx| {
        // No extra movement is needed after the pause.
        assert!(app.feel_voice_wheel(&wheel(0., TouchPhase::Ended), cx));
        assert!(app.voice.stop_requested);
        assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Idle);
        assert!(app.feel.voice_wheel_at.is_none() && app.feel.voice_pan_ended);
    });
}

#[gpui::test]
fn navigation_discards_pending_quick_transcription_after_release(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        MobileApp::new_offline(SafeArea { top: 20., bottom: 0. }, window, cx)
    });
    view.update(cx, |app, cx| {
        seed_startup(app, 80.);
        assert!(app.feel_voice_wheel(&wheel(0., TouchPhase::Ended), cx));
        assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Idle);
        assert!(app.voice.auto_send && app.voice.busy);
        app.screen = Screen::Settings;
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    view.read_with(cx, |app, _| {
        assert!(!app.voice.auto_send && !app.voice.busy && !app.voice.starting);
        assert!(app.session.transcript.is_empty());
    });
}
