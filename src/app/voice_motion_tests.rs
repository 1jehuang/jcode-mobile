//! Seeded, offline render regressions for finger-owned voice displacement.
//! No test starts capture, dispatches audio actions, or contacts a server.
use super::*;
use crate::app::init;
use crate::voice_gesture::{Action as VoiceAction, State as VoiceGestureState};
use crate::voice_visual::PROCESSING_REST;
use gpui::TestAppContext;
use gpui::{Modifiers, ScrollDelta, point};
use crate::app::{Role, TranscriptEntry};
use std::time::Duration;

fn close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.01, "{actual} != {expected}");
}

fn settle(app: &mut MobileApp, expected: f32) {
    let mut moving = true;
    for _ in 0..180 {
        moving = app.step_voice_motion(1. / 60., false);
        if !moving { break; }
    }
    assert!(!moving, "voice motion must stop requesting frames at rest");
    close(app.feel.voice_gesture.pull, expected);
    assert!(!app.step_voice_motion(1. / 60., false));
    assert!(app.offline && app.voice.recording.is_none());
}

#[gpui::test]
fn voice_native_cancel_discards_capture_without_snapping_chat(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        app.feel.voice_gesture.feed(-80., false);
        app.feel.voice_wheel_at = Some(Instant::now());
        app.voice.starting = true;
        app.voice.busy = true;
        app.voice.auto_send = true;
        let before = app.feel.voice_gesture.pull;
        let cancel = ScrollWheelEvent {
            position: point(px(100.), px(200.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(0.))),
            touch_phase: TouchPhase::Cancelled,
            modifiers: Modifiers::default(),
        };
        assert!(app.feel_voice_wheel(&cancel, cx));
        close(app.feel.voice_gesture.pull, before);
        assert!(!app.feel.voice_gesture.held());
        assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Idle);
        assert!(!app.voice.starting && !app.voice.busy && !app.voice.auto_send);
        assert!(app.feel.voice_wheel_at.is_none());
        settle(app, 0.);
    });
}

#[cfg(any(target_os = "ios", target_os = "linux"))]
#[gpui::test]
fn voice_prepares_only_on_upward_input_travel_and_commits_at_start(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        // Even if a background job runs, it must fail before microphone/network access.
        app.account.as_mut().unwrap().api_key.clear();
        app.offline = false;
        let input = gpui::Bounds::new(point(px(0.), px(700.)), gpui::size(px(390.), px(52.)));
        app.feel.rec.borrow_mut().composer = Some(input);
        let pan = |phase, dy: f32| ScrollWheelEvent {
            position: input.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
            touch_phase: phase,
            ..Default::default()
        };
        let mut transcript = pan(TouchPhase::Started, -20.);
        transcript.position.y = px(400.);
        assert!(!app.feel_voice_wheel(&transcript, cx));
        assert!(!app.feel_voice_wheel(&pan(TouchPhase::Started, 20.), cx));
        assert!(app.voice.preparation.is_none());

        for end in [TouchPhase::Ended, TouchPhase::Cancelled] {
            assert!(app.feel_voice_wheel(&pan(TouchPhase::Started, -20.), cx));
            assert!(app.voice.preparation.is_some());
            assert!(!app.voice.starting && !app.voice.busy && app.voice.recording.is_none());
            assert!(app.feel_voice_wheel(&pan(end, 0.), cx));
            assert!(app.voice.preparation.is_none() && app.voice.status().is_none());
            assert!(!app.feel_voice_wheel(&pan(TouchPhase::Moved, -80.), cx));
            assert!(app.voice.preparation.is_none());
            app.feel.voice_gesture.snap_to_target();
        }

        assert!(app.feel_voice_wheel(&pan(TouchPhase::Started, -39.), cx));
        assert!(app.voice.preparation.is_some() && !app.voice.starting);
        assert!(app.feel_voice_wheel(&pan(TouchPhase::Moved, -1.), cx));
        assert!(app.voice.starting && app.voice.busy && app.voice.auto_send);
        assert!(app.voice.preparation.is_none());
        assert!(app.feel_voice_wheel(&pan(TouchPhase::Moved, -40.), cx));
        assert!(app.voice.preparation.is_none());
        assert!(app.feel_voice_wheel(&pan(TouchPhase::Cancelled, 0.), cx));
        assert!(!app.voice.starting && !app.voice.busy && app.voice.status().is_none());
        app.offline = true;
    });
}

#[cfg(any(target_os = "ios", target_os = "linux"))]
#[gpui::test]
fn voice_native_quick_return_dismisses_before_lift_and_next_pan_can_record(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::touch_at;
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    cx.simulate_resize(gpui::size(px(390.), px(844.)));
    for _ in 0..3 {
        cx.update(|window, cx| { window.refresh(); window.draw(cx).clear(cx); });
    }
    let origin = view.update(cx, |app, _| {
        app.account.as_mut().unwrap().api_key.clear(); // no native audio or relay
        app.offline = false;
        app.feel.rec.borrow().composer.unwrap().center()
    });
    for id in [81, 82, 83] {
        touch_at(cx, id, TouchPhase::Started, origin);
        touch_at(cx, id, TouchPhase::Moved, origin - point(px(0.), px(78.)));
        view.read_with(cx, |app, _| assert!(app.voice.starting && app.voice.auto_send));
        assert!(cx.debug_bounds("stop-dictation").is_some());
        if id != 83 {
            touch_at(cx, id, TouchPhase::Moved, origin);
            assert!(cx.debug_bounds("voice-overscroll-mic").is_none());
        }
        // An extremely quick change of mind may only return on the up event.
        touch_at(cx, id, TouchPhase::Ended, origin);
        assert!(cx.debug_bounds("voice-overscroll-mic").is_none());
        assert!(cx.debug_bounds("stop-dictation").is_none());
        view.read_with(cx, |app, _| {
            assert_eq!(app.feel.voice_gesture.pull, 0.);
            assert!(!app.voice.starting && !app.voice.busy && !app.voice.sending());
            assert!(app.voice.preparation.is_none() && app.voice.status().is_none());
        });
    }
    cx.run_until_parked(); // delayed failures from discarded starts
    view.read_with(cx, |app, _| assert!(app.voice.status().is_none()));

    // Free-pan converts an ordinary lift into a scroll cancellation to stop
    // momentum. Still honor the real lift as a request to send, even quickly.
    let up = origin - point(px(0.), px(78.));
    touch_at(cx, 84, TouchPhase::Started, origin);
    touch_at(cx, 84, TouchPhase::Moved, up);
    touch_at(cx, 84, TouchPhase::Ended, up);
    view.update(cx, |app, cx| {
        assert!(app.voice.starting && app.voice.stop_requested);
        app.cancel_voice(cx);
    });
}

#[cfg(any(target_os = "ios", target_os = "linux"))]
#[gpui::test]
fn voice_composer_pull_works_while_reading_without_jumping_to_latest(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::touch_at;
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    cx.simulate_resize(gpui::size(px(390.), px(844.)));
    view.update(cx, |app, cx| {
        app.follow = false;
        app.composer.update(cx, |i, cx| i.set_text("Keep draft", cx));
        app.session.transcript = (0..40).map(|index| TranscriptEntry {
            id: index, role: Role::Assistant,
            text: format!("Offline transcript message {index}"),
            reasoning: String::new(), tool_calls: Vec::new(),
            is_streaming: false, is_queued: false,
        }).collect();
        cx.notify();
    });
    for _ in 0..3 {
        cx.update(|window, cx| { window.refresh(); window.draw(cx).clear(cx); });
    }
    let (composer, offset) = view.update(cx, |app, _| {
        assert!(app.offline && app.voice.recording.is_none());
        let max = app.transcript_scroll.max_offset().y;
        assert!(max > px(100.), "fixture must really scroll");
        app.follow = false;
        let offset = point(px(0.), -max / 2.);
        app.transcript_scroll.set_offset(offset);
        app.offline = false;
        assert!(!app.voice_wheel_eligible(&ScrollWheelEvent {
            position: app.feel.g.transcript.unwrap().center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(-100.))),
            touch_phase: TouchPhase::Moved,
            ..Default::default()
        }));
        (app.feel.rec.borrow().composer.unwrap().center(), offset)
    });
    touch_at(cx, 84, TouchPhase::Started, composer);
    let moved = composer - point(px(0.), px(24.));
    touch_at(cx, 84, TouchPhase::Moved, moved);
    view.update(cx, |app, _| {
        assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Pulling);
        assert!(app.feel.voice_gesture.pull > 0.);
        assert!(app.voice.preparation.is_some() && !app.voice.starting);
        assert_eq!(app.transcript_scroll.offset(), offset);
        assert!(!app.follow);
        // Seed startup only after the real recognizer owns the gesture.
        app.offline = true;
        app.feel.voice_gesture.feed(-80., false);
        app.voice.starting = true;
        app.voice.busy = true;
        app.voice.auto_send = true;
    });
    let deep = moved - point(px(0.), px(60.));
    touch_at(cx, 84, TouchPhase::Moved, deep);
    assert!(cx.debug_bounds("voice-overscroll-mic").is_some());
    touch_at(cx, 84, TouchPhase::Cancelled, deep);
    view.read_with(cx, |app, cx| {
        assert!(!app.follow && !app.voice.starting && !app.voice.busy);
        assert!(app.voice.preparation.is_none());
        assert_eq!(app.transcript_scroll.offset(), offset);
        assert_eq!(app.composer.read(cx).text(), "Keep draft");
        assert!(app.voice.recording.is_none());
    });
}

#[gpui::test]
fn voice_motion_is_painted_in_same_frame_and_last_frame_disappears(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    cx.simulate_resize(gpui::size(px(390.), px(844.)));
    for _ in 0..3 {
        cx.update(|window, cx| { window.refresh(); window.draw(cx).clear(cx); });
    }
    let baseline = cx.debug_bounds("chat-composer").unwrap();
    let before = view.update(cx, |app, cx| {
        assert!(app.offline && app.voice.recording.is_none());
        app.feel.voice_gesture.feed(-80., false);
        let before = app.feel.voice_gesture.pull;
        app.feel.voice_gesture.release();
        // Do not route Finish: a fake pending capture must not keep the reveal up.
        app.voice.starting = false;
        app.voice.busy = false;
        app.voice.auto_send = false;
        app.feel.voice_frame_at = Some(Instant::now() - Duration::from_millis(16));
        cx.notify();
        before
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let painted = cx.debug_bounds("voice-control");
    let painted_mic = cx.debug_bounds("voice-overscroll-mic");
    view.read_with(cx, |app, _| {
        if crate::system::reduce_motion() {
            close(app.feel.voice_gesture.pull, 0.);
            assert!(painted.is_none(), "released reveal must disappear in this same reduced-motion frame");
            assert!(painted_mic.is_none());
        } else {
            let painted = f32::from(painted.unwrap().size.height);
            assert!(app.feel.voice_gesture.pull < before, "draw must advance the spring");
            assert!((painted - app.feel.voice_gesture.pull).abs() <= 1.,
                "render must use this frame's motion, not the previous displacement");
        }
    });
    assert_eq!(cx.debug_bounds("chat-composer").unwrap().size, baseline.size);
    view.update(cx, |app, cx| { settle(app, 0.); cx.notify(); });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("voice-overscroll-mic").is_none(), "no stale final mic frame");
    assert!(cx.debug_bounds("voice-control").is_none());
    assert_eq!(cx.debug_bounds("chat-composer"), Some(baseline));
}

#[gpui::test]
fn held_voice_startup_and_flag_changes_never_move_finger(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, _| {
        app.feel.voice_gesture.feed(-120., false);
        let held = app.feel.voice_gesture.pull;
        assert!((64.0..70.0).contains(&held));
        app.voice.starting = true;
        app.voice.busy = true;
        app.voice.auto_send = true;
        for (starting, busy) in [(true, true), (false, true), (false, false)] {
            app.voice.starting = starting;
            app.voice.busy = busy;
            assert!(!app.step_voice_motion(1. / 60., false));
            close(app.feel.voice_gesture.pull, held);
            assert!(app.feel.voice_gesture.held());
        }
        assert!(app.offline && app.voice.recording.is_none());
    });
}

#[gpui::test]
fn released_voice_processing_completion_and_cancel_are_continuous(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    cx.simulate_resize(gpui::size(px(390.), px(844.)));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let baseline = cx.debug_bounds("chat-composer").unwrap();
    let input_size = cx.debug_bounds("composer-input").unwrap().size;
    for cancel in [false, true] {
        view.update(cx, |app, cx| {
            app.feel.voice_gesture.feed(-120., false);
            let held = app.feel.voice_gesture.pull;
            app.feel.voice_gesture.release();
            close(app.feel.voice_gesture.pull, held);
            app.voice.busy = true;
            app.voice.auto_send = true;
            app.step_voice_motion(1. / 60., false);
            close(app.feel.voice_gesture.pull, held); // Retarget primes, never jumps.
            settle(app, PROCESSING_REST);
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(cx.debug_bounds("chat-composer").unwrap().size, baseline.size);
        assert_eq!(cx.debug_bounds("composer-input").unwrap().size, input_size);
        view.update(cx, |app, cx| {
            let before = app.feel.voice_gesture.pull;
            if cancel {
                app.cancel_voice_animated(cx);
            } else {
                app.voice.busy = false;
                app.voice.auto_send = false;
            }
            close(app.feel.voice_gesture.pull, before);
            app.step_voice_motion(1. / 60., false);
            close(app.feel.voice_gesture.pull, before);
            settle(app, 0.);
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(cx.debug_bounds("chat-composer"), Some(baseline));
        assert!(cx.debug_bounds("voice-overscroll-mic").is_none());
    }
}

#[gpui::test]
fn reduced_motion_tracks_held_finger_then_snaps_released_rest(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, _| {
        for distance in [120., 400.] {
            app.voice.starting = true;
            app.voice.busy = true;
            app.voice.auto_send = true;
            app.feel.voice_gesture.feed(-distance, false);
            let first = app.feel.voice_gesture.pull;
            assert!(!app.step_voice_motion(1. / 60., true));
            close(app.feel.voice_gesture.pull, first);
            app.feel.voice_gesture.feed(-40., false);
            let second = app.feel.voice_gesture.pull;
            assert!(second > first);
            assert!(!app.step_voice_motion(1. / 60., true));
            close(app.feel.voice_gesture.pull, second);
            assert_eq!(app.feel.voice_gesture.release(), vec![VoiceAction::Finish]);
            assert!(!app.step_voice_motion(1. / 60., true));
            close(app.feel.voice_gesture.pull, PROCESSING_REST);
            app.voice.starting = false;
            app.voice.busy = false;
            app.voice.auto_send = false;
            assert!(!app.step_voice_motion(1. / 60., true));
            close(app.feel.voice_gesture.pull, 0.);
            assert!(!app.step_voice_motion(1. / 60., true));
        }
        assert!(app.offline && app.voice.recording.is_none());
    });
}

#[gpui::test]
fn deep_voice_pull_settles_with_mic_inside_processing_reveal(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    cx.simulate_resize(gpui::size(px(390.), px(844.)));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let baseline_size = cx.debug_bounds("chat-composer").unwrap().size;
    view.update(cx, |app, cx| {
        assert_eq!(app.feel.voice_gesture.feed(-400., false), vec![VoiceAction::Start]);
        assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Recording);
        assert!(app.feel.voice_gesture.pull > 100.);
        let first = app.feel.voice_gesture.pull;
        assert!(app.feel.voice_gesture.feed(-80., false).is_empty());
        assert!(app.feel.voice_gesture.pull > first, "deep pull does not freeze finger travel");
        app.voice.starting = true;
        app.voice.busy = true;
        app.voice.auto_send = true;
        assert!(!app.step_voice_motion(1. / 60., false));
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let height = f32::from(cx.debug_bounds("voice-control").unwrap().size.height);
    assert!(height > 100., "held reveal must not retain the old 96px clip");
    view.read_with(cx, |app, _| assert!((height - app.feel.voice_gesture.pull).abs() <= 1.));
    assert_eq!(cx.debug_bounds("chat-composer").unwrap().size, baseline_size);
    view.update(cx, |app, cx| {
        let before = app.feel.voice_gesture.pull;
        assert_eq!(app.feel.voice_gesture.release(), vec![VoiceAction::Finish]);
        app.voice.stop_requested = true;
        assert_eq!(app.feel.voice_gesture.state, VoiceGestureState::Idle);
        close(app.feel.voice_gesture.pull, before);
        settle(app, PROCESSING_REST);
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let reveal = cx.debug_bounds("voice-control").unwrap();
    let mic = cx.debug_bounds("voice-overscroll-mic").unwrap();
    assert!((f32::from(reveal.size.height) - PROCESSING_REST).abs() <= 1.);
    assert!(cx.debug_bounds("stop-dictation").is_none());
    assert!(mic.top() >= reveal.top() && mic.bottom() <= reveal.bottom());
    assert!(mic.left() >= reveal.left() && mic.right() <= reveal.right());
    assert_eq!(cx.debug_bounds("chat-composer").unwrap().size, baseline_size);
    view.update(cx, |app, _| {
        assert!(!app.step_voice_motion(1. / 60., false), "processing rest must not redraw forever");
    });
}

#[cfg(target_os = "linux")]
#[gpui::test]
fn voice_turn_from_small_sideways_drift_uses_full_touch_distance(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount, touch_at};
    use TouchPhase::*;
    for dx in [7., -7.] {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            // Exercise a pending panel peek as well as drift towards the camera.
            let first = app.active_tab;
            app.new_tab(cx);
            app.focus_tab(first, cx);
            app.account.as_mut().unwrap().api_key.clear(); // fail before any mic or relay
            app.offline = false;
            cx.notify();
        });
        draw(cx);
        let origin = cx.debug_bounds("composer-input").unwrap().center();
        let at = |up: f32| origin + point(px(dx), px(-up));
        touch_at(cx, 17, Started, origin);
        // GPUI locks the whole gesture to X on the first move (>8pt slop).
        for up in [6., 20., 39.] {
            touch_at(cx, 17, Moved, at(up));
            view.read_with(cx, |app, _| {
                assert!(!app.voice.starting && app.voice.recording.is_none());
                assert!(app.voice.preparation.is_none());
                assert!(app.feel.voice_turn_since.is_some());
            });
        }
        touch_at(cx, 17, Moved, at(40.));
        view.read_with(cx, |app, _| {
            assert!(app.voice.starting && app.voice.auto_send, "dx={dx}");
            assert!(app.feel.voice_turn_since.is_none());
            close(app.feel.voice_gesture.pull, crate::voice_gesture::START);
            assert!(!app.swipe_engaged() && !app.attach.camera);
        });
        touch_at(cx, 17, Moved, at(90.));
        touch_at(cx, 17, Ended, at(90.));
        view.update(cx, |app, cx| {
            assert!(app.voice.stop_requested && app.feel.voice_pan_ended);
            assert!(app.feel.voice_wheel_at.is_none());
            app.cancel_voice(cx);
        });
    }
}

#[cfg(target_os = "linux")]
#[gpui::test]
fn voice_turn_never_adopts_other_origins_or_committed_pans(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount, touch_at};
    use TouchPhase::*;
    for case in ["outside", "edge", "edge-input", "camera", "panel", "lift", "blocked", "turn-right"] {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.account.as_mut().unwrap().api_key.clear();
            app.offline = case == "blocked";
            cx.notify();
        });
        draw(cx);
        let input = cx.debug_bounds("composer-input").unwrap().center();
        let (origin, dx) = match case {
            "outside" => (input + point(px(0.), px(38.)), 7.),
            "edge" => (point(px(22.), px(320.)), 50.),
            "edge-input" => (point(px(22.), input.y), 7.),
            "camera" => (input, 50.),
            "panel" => (input, -50.),
            _ => (input, 7.),
        };
        touch_at(cx, 18, Started, origin);
        touch_at(cx, 18, Moved, origin + point(px(dx), px(-6.)));
        view.read_with(cx, |app, _| match case {
            "camera" => assert!(app.attach.camera),
            "panel" => assert!(app.swipe.active),
            "edge" => assert!(app.drawer_pull.is_some()),
            _ => {}
        });
        if case == "blocked" { view.update(cx, |app, _| app.offline = false); }
        let up = origin + point(px(if case == "turn-right" { 50. } else { 7. }), px(-90.));
        if case != "lift" {
            touch_at(cx, 18, Moved, up);
            view.read_with(cx, |app, _| {
                assert!(!app.voice.starting && app.voice.preparation.is_none(), "{case}");
                assert!(app.feel.voice_wheel_at.is_none());
                if case == "turn-right" { assert!(app.attach.camera); }
            });
        }
        touch_at(cx, 18, if case == "lift" { Ended } else { Cancelled }, up);
        if case == "lift" {
            // No raw contact accompanies the post-lift fling.
            cx.simulate_event(ScrollWheelEvent {
                position: origin, touch_phase: Moved,
                delta: ScrollDelta::Pixels(point(px(0.), px(-100.))),
                ..Default::default()
            });
        }
        view.read_with(cx, |app, _| {
            assert!(!app.voice.starting && app.voice.preparation.is_none(), "{case}");
            assert!(app.feel.voice_wheel_at.is_none() && app.voice.recording.is_none());
        });
    }
}
