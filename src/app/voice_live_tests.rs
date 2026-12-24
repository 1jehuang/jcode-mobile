//! Seeded callbacks only: these tests never start recording or upload audio.
use super::*;
use gpui::TestAppContext;

fn seed(app: &mut MobileApp, text: &str, cx: &mut Context<MobileApp>) {
    assert!(app.offline);
    assert!(app.voice.recording.is_none());
    app.composer
        .update(cx, |input, cx| input.set_text(text.to_string(), cx));
    app.voice.busy = false;
    app.voice.starting = false;
    app.voice.live = LiveDictation {
        original: Some(app.composer.read(cx).save_draft()),
        base: text.to_string(),
        shown: Some(text.to_string()),
        ..LiveDictation::default()
    };
}

fn revision(app: &mut MobileApp, text: &str, cx: &mut Context<MobileApp>) {
    app.apply_voice_revision(app.voice.generation, app.active_tab, text.into(), cx);
}

#[gpui::test]
fn microphone_and_connection_status_stay_above_the_input(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    for width in [320., 390.] {
        cx.simulate_resize(gpui::size(px(width), px(844.)));
        for phase in ["preparing", "transcribing", "error"] {
            view.update(cx, |app, cx| {
                seed(app, "Keep my typed draft", cx);
                app.session.phase = ConnectionPhase::Disconnected;
                app.feel.voice_gesture.reset();
                app.voice.auto_send = false;
                app.finish_dictation(
                    app.voice.generation,
                    app.active_tab,
                    Err(
                        "Microphone could not start. Check microphone access and try again.".into(),
                    ),
                    cx,
                );
                app.voice.starting = phase == "preparing";
                app.voice.busy = phase == "transcribing";
                cx.notify();
            });
            for _ in 0..3 {
                cx.update(|window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                });
            }
            let input = cx.debug_bounds("composer-input").unwrap();
            let voice = cx.debug_bounds("voice-status").expect("microphone status");
            let connection = cx
                .debug_bounds("composer-connection-status")
                .expect("connection status");
            assert!(
                voice.bottom() <= input.origin.y,
                "{width} {phase}: mic status above input"
            );
            assert!(
                connection.bottom() <= input.origin.y,
                "{width} {phase}: connection status above input"
            );
            let metadata = cx.debug_bounds("chat-metadata").unwrap();
            assert!(
                metadata.origin.y >= input.bottom(),
                "metadata stays below input"
            );
            view.read_with(cx, |app, cx| {
                assert!(app.offline && app.voice.recording.is_none());
                assert_eq!(app.composer.read(cx).text(), "Keep my typed draft");
            });
        }
    }
}

#[gpui::test]
fn voice_ready_polls_now_and_again_on_the_first_frame(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        seed(app, "Draft", cx);
        app.voice.busy = true;
        app.voice.starting = true;
        let recording = Recording::test_delayed(Duration::ZERO, Ok("final".into()));
        recording.test_publish("ready");
        app.voice_started(app.voice.generation, app.active_tab, Ok(recording), cx);
    });
    cx.run_until_parked(); // No simulated time has elapsed.
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "Draft ready");
        app.voice.recording.as_ref().unwrap().test_publish("updated");
    });
    cx.executor().advance_clock(Duration::from_millis(16));
    cx.run_until_parked();
    view.update(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "Draft updated");
        app.cancel_voice(cx);
        assert_eq!(app.composer.read(cx).text(), "Draft");
    });
}

#[gpui::test]
fn revisions_wake_a_parked_editor_without_a_meter_tick(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        seed(app, "Draft", cx);
        let recording = Recording::test_delayed(Duration::ZERO, Ok("final".into()));
        app.voice_started(app.voice.generation, app.active_tab, Ok(recording), cx);
    });
    cx.run_until_parked();
    // Let the faster startup polls finish. No time advances after publication.
    for _ in 0..4 {
        cx.executor().advance_clock(Duration::from_millis(16));
        cx.run_until_parked();
    }
    for (revision, expected) in [("first", "Draft first"), ("fixed", "Draft fixed"), ("", "Draft")] {
        view.read_with(cx, |app, _| {
            let recording = app.voice.recording.as_ref().unwrap();
            recording.test_publish("superseded");
            recording.test_publish(revision);
        });
        cx.run_until_parked();
        view.read_with(cx, |app, cx| assert_eq!(app.composer.read(cx).text(), expected));
    }
    view.update(cx, |app, cx| {
        app.voice.recording.as_ref().unwrap().test_publish("late");
        app.cancel_voice(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |app, cx| assert_eq!(app.composer.read(cx).text(), "Draft"));
}

#[gpui::test]
fn voice_cancel_reaches_pending_start_before_the_ready_callback(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        seed(app, "Original draft", cx);
        app.account.as_mut().unwrap().api_key.clear(); // Never open a real mic or relay.
        app.voice.preparation = Some(crate::voice_capture::Preparation::default());
        app.begin_voice(true, cx);
        let token = app.voice.cancel.clone().expect("startup is cancellable");
        assert!(app.voice.starting && app.voice.preparation.is_none());
        app.cancel_voice(cx);
        assert!(token.load(std::sync::atomic::Ordering::Acquire));
    });
    cx.run_until_parked();
    view.read_with(cx, |app, cx| {
        assert!(app.voice.status().is_none() && app.voice.recording.is_none());
        assert_eq!(app.composer.read(cx).text(), "Original draft");
    });
}

#[gpui::test]
fn discarded_voice_pull_invalidates_startup_and_restores_only_owned_preview(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        let photo = SessionImage::new("image/jpeg", vec![1]);
        app.attach.pending.push(photo.clone());
        for edited in [false, true] {
            seed(app, "Original draft", cx);
            app.prepare_voice_draft(true, cx);
            let (generation, tab) = (app.voice.generation, app.active_tab);
            let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            app.voice.cancel = Some(cancel.clone());
            revision(app, "preview", cx);
            assert!(app.composer.read(cx).text().ends_with("preview"));
            if edited {
                app.composer.update(cx, |input, cx| input.set_text("manual edit", cx));
            }
            app.discard_voice_capture(cx);
            assert!(cancel.load(std::sync::atomic::Ordering::Acquire));
            app.voice_started(generation, tab, Err("stale start".into()), cx);
            app.finish_dictation(generation, tab, Ok("stale final".into()), cx);
            assert_eq!(app.composer.read(cx).text(), if edited { "manual edit" } else { "Original draft" });
            assert_eq!(app.unreserved_attachments(), [photo.clone()]);
            assert!(app.voice.status().is_none() && app.session.transcript.is_empty());
        }
    });
}

#[gpui::test]
fn cancelling_pending_finalization_signals_the_network_worker(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        seed(app, "Original draft", cx);
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        app.voice.cancel = Some(cancel.clone());
        app.voice.busy = true;
        app.cancel_voice(cx);
        assert!(cancel.load(std::sync::atomic::Ordering::SeqCst));
        assert!(app.voice.cancel.is_none());
        assert!(!app.voice.busy);
        assert_eq!(app.composer.read(cx).text(), "Original draft");
    });
}

#[gpui::test]
fn aggregate_revisions_replace_correct_and_retract_speech(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        seed(app, "Typed draft", cx);
        revision(app, "hello world", cx);
        assert_eq!(app.composer.read(cx).text(), "Typed draft hello world");
        revision(app, "hello corrected world", cx);
        assert_eq!(
            app.composer.read(cx).text(),
            "Typed draft hello corrected world"
        );
        assert_eq!(app.voice.live.transcript, "hello corrected world");
        revision(app, "hello", cx);
        assert_eq!(app.composer.read(cx).text(), "Typed draft hello");
        revision(app, "", cx);
        assert_eq!(app.composer.read(cx).text(), "Typed draft");
        assert!(app.voice.live.transcript.is_empty());
        assert!(app.session.transcript.is_empty());
    });
}

#[gpui::test]
fn revisions_ignore_wrong_generation_tab_and_final_processing(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        seed(app, "Untouched", cx);
        let generation = app.voice.generation;
        let tab = app.active_tab;
        app.apply_voice_revision(generation.wrapping_add(1), tab, "stale".into(), cx);
        app.apply_voice_revision(generation, tab.wrapping_add(1), "wrong tab".into(), cx);
        app.voice.busy = true;
        app.apply_voice_revision(generation, tab, "during final".into(), cx);
        app.voice.busy = false;
        app.voice.starting = true;
        app.apply_voice_revision(generation, tab, "during startup".into(), cx);
        app.voice.starting = false;
        assert_eq!(app.composer.read(cx).text(), "Untouched");
        assert!(app.voice.live.transcript.is_empty());
        app.voice.live.original = None;
        app.apply_voice_revision(generation, tab, "unsolicited".into(), cx);
        assert_eq!(app.composer.read(cx).text(), "Untouched");
    });
}

#[gpui::test]
fn cancellation_restores_saved_text_and_selection_and_rejects_late_preview(
    cx: &mut TestAppContext,
) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        seed(app, "Original 日本語 draft", cx);
        app.composer
            .update(cx, |input, cx| input.select_all_text(cx));
        let original = app.composer.read(cx).save_draft();
        app.voice.live.original = Some(original.clone());
        let generation = app.voice.generation;
        revision(app, "temporary speech", cx);
        assert_eq!(app.composer.read(cx).selected_text(), "");
        app.cancel_voice(cx);
        assert_eq!(app.composer.read(cx).text(), "Original 日本語 draft");
        assert_eq!(
            app.composer.read(cx).selected_text(),
            "Original 日本語 draft"
        );
        let restored_text = app.composer.read(cx).text().to_string();
        app.composer
            .update(cx, |input, cx| input.restore_draft(original, cx));
        assert_eq!(app.composer.read(cx).text(), restored_text);
        app.apply_voice_revision(generation, app.active_tab, "late".into(), cx);
        assert_eq!(app.composer.read(cx).text(), restored_text);
        assert!(app.voice.live.original.is_none());
        assert!(app.voice.live.levels.is_empty());
    });
}

#[gpui::test]
fn user_edits_after_partial_are_never_overwritten_by_preview_cancel_or_final(
    cx: &mut TestAppContext,
) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        for (finish, aggregate) in [
            (false, "partial continued"),
            (true, "partial continued"),
            (true, ""),
        ] {
            seed(app, "Typed", cx);
            revision(app, "partial", cx);
            app.composer
                .update(cx, |input, cx| input.set_text("My deliberate edit", cx));
            revision(app, aggregate, cx);
            assert_eq!(app.composer.read(cx).text(), "My deliberate edit");
            if finish {
                app.voice.busy = true;
                app.finish_dictation(
                    app.voice.generation,
                    app.active_tab,
                    Ok("authoritative speech".into()),
                    cx,
                );
                assert!(
                    app.voice
                        .error
                        .as_deref()
                        .unwrap()
                        .contains("edited voice draft was kept")
                );
            } else {
                app.cancel_voice(cx);
            }
            assert_eq!(app.composer.read(cx).text(), "My deliberate edit");
            assert!(app.session.transcript.is_empty());
        }
    });
}

#[gpui::test]
fn authoritative_final_replaces_preview_instead_of_duplicating_it(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        seed(app, "Typed draft", cx);
        let photo = SessionImage::new("image/jpeg", vec![1]);
        app.paste_photo(photo.clone(), cx);
        app.prepare_voice_draft(false, cx);
        revision(app, "provisional words", cx);
        app.voice.busy = true;
        app.finish_dictation(
            app.voice.generation,
            app.active_tab,
            Ok("correct final words".into()),
            cx,
        );
        assert_eq!(
            app.composer.read(cx).text(),
            "Typed draft correct final words"
        );
        assert!(app.voice.live.transcript.is_empty());
        assert!(app.voice.live.shown.is_none());
        assert_eq!(app.attach.pending, [photo]);
        assert!(!app.voice.busy);
        assert!(app.session.transcript.is_empty());
    });
}

#[gpui::test]
fn release_before_mic_start_keeps_original_photos_and_later_edits_separate(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    let originals = [1, 2].map(|n| SessionImage::new("image/jpeg", vec![n]));
    let later = SessionImage::new("image/png", vec![3]);
    view.update(cx, |app, cx| {
        app.session.session_id = Some("voice-permission".into());
        app.session.phase = ConnectionPhase::Connected;
        app.attach.pending = originals.to_vec();
        app.prepare_voice_draft(true, cx);
        app.voice.starting = true;
        app.voice.busy = true;
        app.finish_overscroll_voice(cx);
        app.paste_photo(later.clone(), cx);
        app.composer.update(cx, |input, cx| input.set_text("new draft", cx));
        app.voice_started(
            app.voice.generation,
            app.active_tab,
            Ok(Recording::test_delayed(Duration::ZERO, Ok("compare".into()))),
            cx,
        );
    });
    cx.run_until_parked();
    view.read_with(cx, |app, cx| {
        assert_eq!(app.session.transcript.len(), 1);
        let sent = &app.session.transcript[0];
        assert_eq!(sent.text, "compare");
        assert_eq!(app.session.images_for(sent.id), originals);
        assert_eq!(app.composer.read(cx).text(), "new draft");
        assert_eq!(app.attach.pending, [later]);
    });
}

#[gpui::test]
fn removing_then_reattaching_a_photo_revokes_the_original_pull(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::{mount, tap};
    let (view, cx) = mount(cx);
    let photo = SessionImage::new("image/jpeg", vec![1]);
    view.update(cx, |app, cx| {
        app.session.session_id = Some("voice-photo".into());
        app.session.phase = ConnectionPhase::Connected;
        app.paste_photo(photo.clone(), cx);
        app.prepare_voice_draft(true, cx);
        app.voice.recording = Some(Recording::test_delayed(Duration::ZERO, Ok("describe".into())));
    });
    tap(cx, "attachment-0");
    view.update(cx, |app, cx| {
        assert!(app.attach.pending.is_empty());
        app.paste_photo(photo.clone(), cx);
        app.finish_overscroll_voice(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |app, cx| {
        assert_eq!(app.debug_share_probe.submitted_count, 0);
        assert_eq!(app.composer.read(cx).text(), "describe");
        assert_eq!(app.attach.pending, [photo]);
        assert!(app.voice.status().unwrap().contains("Attachments changed"));
    });
}

#[gpui::test]
fn failed_speech_does_not_lend_photos_to_a_following_pull(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    let first = SessionImage::new("image/jpeg", vec![1]);
    let later = SessionImage::new("image/png", vec![2]);
    view.update(cx, |app, cx| {
        app.session.session_id = Some("voice-photo".into());
        app.session.phase = ConnectionPhase::Connected;
        app.paste_photo(first.clone(), cx);
        app.prepare_voice_draft(true, cx);
        revision(app, "partial", cx);
        app.voice.recording = Some(Recording::test_delayed(Duration::ZERO, Err("lost".into())));
        app.finish_overscroll_voice(cx);
        app.prepare_voice_draft(true, cx);
        app.voice.recording = Some(Recording::test_delayed(Duration::ZERO, Ok("second".into())));
        app.paste_photo(later.clone(), cx);
        app.finish_overscroll_voice(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |app, cx| {
        assert_eq!(app.session.transcript.len(), 1);
        let sent = &app.session.transcript[0];
        assert_eq!(sent.text, "second");
        assert!(app.session.images_for(sent.id).is_empty());
        assert_eq!(app.composer.read(cx).text(), "partial");
        assert_eq!(app.unreserved_attachments(), [first, later]);
        assert!(app.voice.has_error());
    });
}

#[gpui::test]
fn pending_voice_photo_parks_with_its_own_tab_and_ignores_late_completion(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    let original = SessionImage::new("image/png", vec![1]);
    let other = SessionImage::new("image/png", vec![2]);
    let tab = view.update(cx, |app, cx| {
        let tab = app.active_tab;
        app.session.session_id = Some("voice-original".into());
        app.session.phase = ConnectionPhase::Connected;
        app.paste_photo(original.clone(), cx);
        app.prepare_voice_draft(true, cx);
        app.voice.recording = Some(Recording::test_delayed(Duration::ZERO, Ok("stale".into())));
        app.finish_overscroll_voice(cx);
        assert!(app.voice.sending() && app.unreserved_attachments().is_empty());
        app.new_tab(cx);
        assert!(app.attach.pending.is_empty());
        app.paste_photo(other.clone(), cx);
        tab
    });
    cx.run_until_parked();
    view.update(cx, |app, cx| {
        assert_eq!(app.attach.pending, [other]);
        assert!(!app.voice.sending());
        app.focus_tab(tab, cx);
        assert_eq!(app.unreserved_attachments(), [original]);
        assert_eq!(app.debug_share_probe.submitted_count, 0);
        assert!(app.session.transcript.is_empty());
    });
}

#[gpui::test]
fn device_preview_is_live_but_never_the_auto_sent_message(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    for accepted in [false, true] {
        view.update(cx, |app, cx| {
            app.session.phase = ConnectionPhase::Connected;
            app.session.session_id = Some("voice-preview-fixture".into());
            seed(app, "Draft", cx);
            app.prepare_voice_draft(true, cx);
            let result = if accepted { Ok("confirmed".into()) } else { Err("offline".into()) };
            let recording = Recording::test_delayed(Duration::ZERO, result);
            app.voice_started(app.voice.generation, app.active_tab, Ok(recording), cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |app, _| {
            let recording = app.voice.recording.as_ref().unwrap();
            recording.test_device("fast words");
            recording.test_publish("older");
        });
        cx.run_until_parked();
        view.update(cx, |app, cx| {
            assert_eq!(app.composer.read(cx).text(), "Draft fast words");
            assert!(app.session.transcript.is_empty());
            let recording = app.voice.recording.take().unwrap();
            app.queue_voice_segment(recording, cx);
            assert_eq!(app.composer.read(cx).text(), "Draft");
        });
        cx.run_until_parked();
        view.read_with(cx, |app, cx| {
            assert!(app.voice.segments.is_empty());
            if accepted {
                assert_eq!(app.composer.read(cx).text(), "Draft");
                assert_eq!(app.session.transcript.len(), 1);
                assert_eq!(app.session.transcript[0].text, "confirmed");
            } else {
                assert_eq!(app.composer.read(cx).text(), "Draft fast words");
                assert!(app.session.transcript.is_empty());
            }
        });
    }
}

#[gpui::test]
fn auto_send_sends_only_authoritative_voice_and_restores_typed_draft(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("offline-live-voice-fixture".into());
        seed(app, "Never send my typed draft", cx);
        app.prepare_voice_draft(true, cx);
        revision(app, "unfinished voice", cx);
        app.voice.busy = true;
        app.finish_dictation(
            app.voice.generation,
            app.active_tab,
            Ok("  final voice only  ".into()),
            cx,
        );
        assert_eq!(app.composer.read(cx).text(), "Never send my typed draft");
        assert_eq!(
            app.session.transcript.last().unwrap().text,
            "final voice only"
        );
        assert_eq!(app.session.transcript.len(), 1);
        assert!(!app.voice.auto_send);
        assert!(app.offline && app.voice.recording.is_none());
    });
}

#[gpui::test]
fn going_offline_during_voice_keeps_caption_and_media_for_review(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("known".into());
        seed(app, "Typed", cx);
        let photo = SessionImage::new("image/png", vec![3]);
        app.paste_photo(photo.clone(), cx);
        app.prepare_voice_draft(true, cx);
        revision(app, "partial", cx);
        app.on_push(crate::notify::PushEvent::NetworkUnavailable(true), cx);
        app.finish_dictation(app.voice.generation, app.active_tab, Ok("voice".into()), cx);
        assert_eq!(app.voice.status().as_deref(), Some("Phone offline. Voice kept in draft."));
        app.on_push(crate::notify::PushEvent::NetworkUnavailable(false), cx);
        assert_eq!(app.composer.read(cx).text(), "Typed voice");
        assert_eq!(app.attach.pending, [photo]);
        assert!(!app.voice.auto_send && app.session.transcript.is_empty());
    });
}

#[gpui::test]
fn brief_path_loss_keeps_released_voice_and_media_for_review(cx: &mut TestAppContext) {
    use crate::notify::PushEvent::NetworkUnavailable;
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("known".into());
        seed(app, "Typed", cx);
        let photo = SessionImage::new("image/png", vec![3]);
        app.paste_photo(photo.clone(), cx);
        app.prepare_voice_draft(true, cx);
        let recording = Recording::test_delayed(Duration::ZERO, Ok("words".into()));
        let (id, _) = app.stage_voice_segment(&recording, cx);
        app.on_push(NetworkUnavailable(true), cx);
        app.on_push(NetworkUnavailable(false), cx);
        app.voice_segment_done(id, Ok("words".into()), None, cx);
        assert!(app.session.transcript.is_empty() && !app.voice.sending());
        assert_eq!(app.composer.read(cx).text(), "Typed words");
        assert_eq!(app.attach.pending, [photo.clone()]);
        assert!(app.voice.status().unwrap().contains("draft"));

        // Starting while offline cannot authorize an automatic send either.
        app.on_push(NetworkUnavailable(true), cx);
        app.prepare_voice_draft(true, cx);
        app.on_push(NetworkUnavailable(false), cx);
        app.finish_dictation(app.voice.generation, app.active_tab, Ok("more".into()), cx);
        assert!(app.session.transcript.is_empty());
        assert_eq!(app.composer.read(cx).text(), "Typed words more");
        assert_eq!(app.attach.pending, [photo]);
        app.send_draft(cx);
        assert_eq!(app.session.transcript.len(), 1);
        assert_eq!(app.session.transcript[0].text, "Typed words more");
    });
}

#[gpui::test]
fn stream_final_errors_keep_reviewable_speech(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        for final_result in [
            Err("fixture transcription failure".into()),
            Ok("   ".into()),
        ] {
            seed(app, "Original draft", cx);
            assert_eq!(app.composer.read(cx).text(), "Original draft");
            revision(app, "temporary", cx);
            app.voice.busy = true;
            app.finish_dictation(app.voice.generation, app.active_tab, final_result, cx);
            assert_eq!(app.composer.read(cx).text(), "Original draft temporary");
            assert!(app.voice.has_error());
            assert!(!app.voice.busy);
            assert!(app.session.transcript.is_empty());
        }
    });
}

#[gpui::test]
fn stream_failure_stops_capture_surface_and_keeps_review_draft(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        for error in [
            "Nari rejected the voice session",
            "Nari credits are exhausted",
        ] {
            seed(app, "Original draft", cx);
            revision(app, "recognized speech", cx);
            app.voice.auto_send = true;
            app.finish_live_voice(app.voice.generation, app.active_tab, Err(error.into()), cx);
            assert_eq!(
                app.composer.read(cx).text(),
                "Original draft recognized speech"
            );
            assert!(app.voice.recording.is_none());
            assert!(!app.voice.auto_send && !app.voice.busy);
            assert!(app.voice.error.as_deref().unwrap().starts_with(error));
            assert!(app.session.transcript.is_empty());
            assert!(!app.poll_live_voice(app.voice.generation, app.active_tab, cx));
        }
    });
}

#[gpui::test]
fn final_error_without_preview_preserves_original_draft(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        seed(app, "Untouched original", cx);
        app.voice.busy = true;
        app.voice.auto_send = true;
        app.finish_dictation(
            app.voice.generation,
            app.active_tab,
            Err("final unavailable".into()),
            cx,
        );
        assert_eq!(app.composer.read(cx).text(), "Untouched original");
        assert_eq!(app.voice.error.as_deref(), Some("final unavailable"));
        assert!(app.session.transcript.is_empty());
        assert!(!app.voice.busy && !app.voice.auto_send);
    });
}

#[gpui::test]
fn voice_limit_keeps_only_owned_device_words_and_never_sends(cx: &mut TestAppContext) {
    cx.update(init);
    for auto_send in [true, false] {
        for outcome in ["corrected", "retracted", "edited", "cancelled"] {
            let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
            let photo = SessionImage::new("image/jpeg", vec![1]);
            view.update(cx, |app, cx| {
                seed(app, "Typed", cx);
                app.session.phase = ConnectionPhase::Connected;
                app.session.session_id = Some("voice-limit".into());
                app.paste_photo(photo.clone(), cx);
                app.prepare_voice_draft(auto_send, cx);
                let recording = Recording::test_limited();
                recording.test_device("initial words");
                app.voice.recording = Some(recording);
                assert!(app.poll_live_voice(app.voice.generation, app.active_tab, cx));
                assert!(app.voice.status().unwrap().contains("on-device draft"));
                assert_eq!(app.composer.read(cx).text(), "Typed initial words");
                if outcome == "edited" {
                    app.composer.update(cx, |input, cx| input.set_text("Edited by hand", cx));
                }
                // This correction is still in the mailbox when live polling ends.
                let tail = if outcome == "retracted" { "" } else { "complete thought" };
                app.voice.recording.as_ref().unwrap().test_device(tail);
                app.transcribe_voice(cx);
                assert_eq!(app.voice.status().as_deref(), Some("Finishing on-device draft…"));
                if outcome == "cancelled" {
                    app.cancel_voice(cx);
                }
            });
            cx.run_until_parked();
            view.read_with(cx, |app, cx| {
                assert!(!app.voice.sending() && !app.voice.busy);
                assert!(app.session.transcript.is_empty());
                assert_eq!(app.debug_share_probe.submitted_count, 0);
                assert_eq!(app.unreserved_attachments(), [photo]);
                assert_eq!(app.composer.read(cx).text(), match outcome {
                    "corrected" => "Typed complete thought",
                    "edited" => "Edited by hand",
                    _ => "Typed",
                });
                if outcome == "cancelled" {
                    assert!(app.voice.status().is_none());
                } else {
                    let status = app.voice.status().unwrap();
                    assert!(status.contains("limit reached") && !status.contains("429"));
                    assert_eq!(status.contains("Live voice draft kept"), outcome == "corrected");
                }
            });
        }
    }
}

#[gpui::test]
fn voice_limit_cancel_touch_cannot_send_words_or_photos_on_lift(cx: &mut TestAppContext) {
    use super::super::navigation_coverage::{draw, mount, touch_at};
    use gpui::TouchPhase::{Ended, Started};

    for auto_send in [false, true] {
        for words in ["For review", ""] {
            let (view, cx) = mount(cx);
            let photo = SessionImage::new("image/jpeg", vec![1]);
            view.update(cx, |app, cx| {
                app.session.phase = ConnectionPhase::Connected;
                app.session.session_id = Some("voice-limit".into());
                app.paste_photo(photo.clone(), cx);
                app.prepare_voice_draft(auto_send, cx);
                let recording = Recording::test_limited();
                recording.test_device(words);
                app.voice.recording = Some(recording);
                app.transcribe_voice(cx);
            });
            draw(cx);
            let button = cx.debug_bounds("cancel-dictation").unwrap().center();
            touch_at(cx, 90, Started, button);
            cx.run_until_parked();
            draw(cx);
            let send = cx.debug_bounds("send").unwrap();
            assert!(send.contains(&button), "{button:?} is outside {send:?}");
            touch_at(cx, 90, Ended, button);
            view.read_with(cx, |app, cx| {
                assert_eq!(app.composer.read(cx).text(), words);
                assert_eq!(app.unreserved_attachments(), [photo]);
                assert_eq!(app.debug_share_probe.submitted_count, 0);
            });
            // A fresh tap still sends, with no arbitrary time window.
            touch_at(cx, 91, Started, send.center());
            touch_at(cx, 91, Ended, send.center());
            view.read_with(cx, |app, _| assert_eq!(app.debug_share_probe.submitted_count, 1));
        }
    }
}

#[gpui::test]
fn voice_limit_recovery_stays_before_the_next_preview_even_if_it_is_cancelled(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        seed(app, "Typed", cx);
        app.prepare_voice_draft(true, cx);
        app.voice.recording = Some(Recording::test_limited());
        revision(app, "unfinished", cx);
        app.transcribe_voice(cx);
        // A later pull is already live when the first one's tail arrives.
        app.prepare_voice_draft(true, cx);
        revision(app, "second", cx);
        app.voice_segment_done(0, Err("limit".into()), Some("first".into()), cx);
        assert_eq!(app.composer.read(cx).text(), "Typed first second");
        revision(app, "", cx);
        assert_eq!(app.composer.read(cx).text(), "Typed first");
        revision(app, "corrected", cx);
        assert_eq!(app.composer.read(cx).text(), "Typed first corrected");
        app.discard_voice_capture(cx);
        assert_eq!(app.composer.read(cx).text(), "Typed first");
        assert!(app.session.transcript.is_empty());
    });
    cx.run_until_parked();
    view.read_with(cx, |app, cx| assert_eq!(app.composer.read(cx).text(), "Typed first"));
}

#[gpui::test]
fn voice_limit_early_failure_waits_for_an_earlier_drain(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    let photos = [1, 2].map(|id| SessionImage::new("image/jpeg", vec![id]));
    view.update(cx, |app, cx| {
        seed(app, "Typed", cx);
        for (photo, words) in photos.iter().zip(["first", "second"]) {
            app.paste_photo(photo.clone(), cx);
            app.prepare_voice_draft(true, cx);
            app.voice.recording = Some(Recording::test_limited());
            revision(app, words, cx);
            if words == "first" {
                app.transcribe_voice(cx);
            } else {
                app.finish_live_voice(app.voice.generation, app.active_tab, Err("limit".into()), cx);
            }
        }
        assert_eq!(app.composer.read(cx).text(), "Typed");
        assert!(app.unreserved_attachments().is_empty());
        assert!(app.voice.recording.is_none() && app.voice.sending());
    });
    cx.run_until_parked();
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "Typed first second");
        assert_eq!(app.unreserved_attachments(), photos);
        assert_eq!(app.debug_share_probe.submitted_count, 0);
    });
}

#[gpui::test]
fn voice_limit_during_next_start_does_not_adopt_user_edits(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        seed(app, "Typed", cx);
        app.prepare_voice_draft(true, cx);
        app.voice.recording = Some(Recording::test_limited());
        revision(app, "first", cx);
        app.transcribe_voice(cx);
        app.prepare_voice_draft(true, cx);
        app.voice.starting = true;
    });
    cx.run_until_parked();
    view.update(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "Typed first");
        app.voice.starting = false;
        revision(app, "second", cx);
        assert_eq!(app.composer.read(cx).text(), "Typed first second");
        app.composer.update(cx, |input, cx| input.set_text("Deliberate edit", cx));
        revision(app, "replacement", cx);
        app.discard_voice_capture(cx);
        assert_eq!(app.composer.read(cx).text(), "Deliberate edit");
        assert_eq!(app.debug_share_probe.submitted_count, 0);
    });
}

#[gpui::test]
fn startup_note_waits_for_input_not_words_and_keeps_stop_target_fixed(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    for (width, scale) in [(320., 1.), (320., 1.15), (320., 1.6), (390., 1.)] {
        let _style = crate::system::settings_fixture(scale, scale > 1., width < 390.);
        cx.simulate_resize(gpui::size(px(width), px(844.)));
        view.update(cx, |app, cx| {
            seed(app, "Draft", cx);
            app.prepare_voice_draft(true, cx);
            app.feel.voice_gesture.reset();
            app.feel.voice_gesture.feed(-40., false);
            // Seed a held gesture without arming the desktop wheel-idle timer.
            app.feel.voice_wheel_at = None;
            app.voice.starting = true;
            app.voice.busy = true;
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let meter = cx.debug_bounds("voice-live-waveform").unwrap();
        let stop = cx.debug_bounds("stop-dictation").unwrap();
        let input = cx.debug_bounds("composer-input").unwrap();
        let note = cx.debug_bounds("voice-starting").unwrap();
        assert!(note.left() >= meter.right() && note.right() <= px(width), "{width}: {note:?}");
        assert!(note.top() >= meter.top() && note.bottom() <= meter.bottom(), "{scale}: {note:?} vs {meter:?}");
        for first_input in [false, true] {
            view.update(cx, |app, cx| {
                app.voice.starting = false;
                app.voice.busy = false;
                if first_input {
                    app.voice.live.levels.push(0.); // Silence is real input too.
                } else {
                    app.voice.recording = Some(Recording::test_delayed(Duration::ZERO, Ok(String::new())));
                }
                cx.notify();
            });
            cx.update(|window, cx| window.draw(cx).clear(cx));
            assert_eq!(cx.debug_bounds("voice-starting").is_none(), first_input);
            assert_eq!(cx.debug_bounds("voice-live-waveform"), Some(meter));
            assert_eq!(cx.debug_bounds("stop-dictation"), Some(stop));
            assert_eq!(cx.debug_bounds("composer-input"), Some(input));
        }
        view.update(cx, |app, cx| app.cancel_voice(cx));
    }
}

#[gpui::test]
fn voice_limit_explains_review_beside_the_meter_without_moving_it(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    for (width, scale) in [(320., 1.), (320., 1.15), (320., 1.3), (320., 1.6), (390., 1.)] {
        let _settings = crate::system::settings_fixture(scale, scale > 1., width > 320.);
        cx.simulate_resize(gpui::size(px(width), px(844.)));
        view.update(cx, |app, cx| {
            seed(app, "Draft", cx);
            app.prepare_voice_draft(true, cx);
            app.voice.live.levels = vec![0.1, 0.2];
            app.feel.voice_gesture.feed(-80., false);
            app.feel.voice_wheel_at = Some(std::time::Instant::now());
            app.voice.recording = Some(Recording::test_limited());
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let meter = cx.debug_bounds("voice-live-waveform").unwrap();
        let input = cx.debug_bounds("composer-input").unwrap();
        view.update(cx, |app, cx| {
            assert!(app.poll_live_voice(app.voice.generation, app.active_tab, cx));
            assert_eq!(app.voice.levels(), [0.1, 0.2]);
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let notice = cx.debug_bounds("voice-draft-only").unwrap();
        assert_eq!(cx.debug_bounds("voice-live-waveform"), Some(meter),
            "{width}pt: draft notice {notice:?}, composer {input:?} -> {:?}", cx.debug_bounds("composer-input"));
        assert!(notice.left() >= meter.right() && notice.right() <= px(width),
            "{width}pt: draft notice {notice:?} overlaps waveform {meter:?}");
        assert_eq!(cx.debug_bounds("composer-input"), Some(input));
        view.update(cx, |app, cx| app.cancel_voice(cx));
    }
}

#[gpui::test]
fn mocked_signal_renders_beside_mic_without_resizing_composer(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    cx.simulate_resize(gpui::size(px(390.), px(844.)));
    view.update(cx, |app, cx| {
        seed(app, "Keep draft", cx);
        app.feel.voice_gesture.feed(-80., false);
        app.voice.starting = true;
        app.voice.busy = true;
        app.voice.auto_send = true;
        app.feel.voice_wheel_at = Some(std::time::Instant::now());
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let composer = cx.debug_bounds("chat-composer").unwrap();
    let reveal = cx.debug_bounds("voice-control").unwrap();
    for levels in [vec![0.; 24], vec![0.25, 0.5, 1.]] {
        view.update(cx, |app, cx| {
            app.voice.live.levels = levels.clone();
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let waveform = cx.debug_bounds("voice-live-waveform").unwrap();
        let mic = cx.debug_bounds("voice-overscroll-mic").unwrap();
        assert_eq!(
            waveform.size,
            gpui::size(px(crate::voice_visual::LIVE_WIDTH), reveal.size.height)
        );
        let peak = cx.debug_bounds("voice-bar-23").unwrap();
        if levels.last() == Some(&1.) {
            assert!(peak.size.height > px(40.));
        } else {
            assert_eq!(peak.size.height, px(2.));
        }
        assert!(peak.top() >= reveal.top() && peak.bottom() <= reveal.bottom());
        assert!((peak.center().y - mic.center().y).abs() <= px(0.5));
        assert!(waveform.left() < mic.left() && waveform.right() > mic.right());
        assert!(waveform.left() >= reveal.left() && waveform.right() <= reveal.right());
        assert_eq!(cx.debug_bounds("chat-composer"), Some(composer));
        assert_eq!(cx.debug_bounds("voice-control"), Some(reveal));
    }
    view.read_with(cx, |app, cx| {
        assert!(app.offline && app.voice.recording.is_none());
        assert_eq!(app.composer.read(cx).text(), "Keep draft");
    });
}

#[gpui::test]
fn released_voice_on_synced_history_never_moves_to_cloud(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        let session = serde_json::from_value(serde_json::json!({
            "session_id": "voice-history", "source": "local", "live": false
        }))
        .unwrap();
        app.open_local_chat(session, None, cx);
        assert_eq!(
            app.unsent_voice_status(),
            "Checking session. Voice kept in draft."
        );
        app.apply_local_poll(
            app.active_tab,
            Ok(jcode_mobile_core::mobile_sync::SyncedTranscript {
                session: app.computer_session(app.active_tab).unwrap().clone(),
                messages: vec![],
            }),
            None,
        );
        assert!(app.local_chat_cloud_failover(&app.session));
        seed(app, "Typed", cx);
        let photo = SessionImage::new("image/png", vec![3]);
        app.paste_photo(photo.clone(), cx);
        app.prepare_voice_draft(true, cx);
        revision(app, "partial", cx);
        app.offline = false;
        app.finish_dictation(app.voice.generation, app.active_tab, Ok("voice".into()), cx);
        assert_eq!(app.composer.read(cx).text(), "Typed voice");
        assert_eq!(app.attach.pending, [photo]);
        assert_eq!(
            app.voice.status().as_deref(),
            Some("Voice kept in draft, not sent to Cloud.")
        );
        assert_eq!(app.debug_share_probe.submitted_count, 0);
        assert!(app.connection.is_none() && !app.local_transfer_in_flight("voice-history"));
        app.offline = true;
    });
}

#[gpui::test]
fn a_late_segment_does_not_send_into_a_replaced_session(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("previous".into());
        let photo = SessionImage::new("image/jpeg", vec![11]);
        app.paste_photo(photo.clone(), cx);
        app.prepare_voice_draft(true, cx);
        let prompt = std::mem::take(&mut app.voice.live.prompt);
        app.voice.auto_send = false;
        app.session.session_id = Some("new".into());
        app.deliver_voice_segment(
            Segment {
                id: 1,
                tab: app.active_tab,
                prompt,
                partial: "draft".into(),
                draft_only: false,
                cancel: Default::default(),
                result: Some(Ok("final words".into())),
            },
            cx,
        );
        assert_eq!(app.debug_share_probe.submitted_count, 0);
        assert_eq!(app.composer.read(cx).text(), "final words");
        assert_eq!(app.attach.pending, [photo]);
        assert!(app.voice.status().unwrap().contains("Session changed"));
    });
}
