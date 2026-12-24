use super::*;
use crate::app::navigation_coverage::{draw, mount, tap, touch_at};
use gpui::TestAppContext;
use gpui::TouchPhase::{Cancelled, Ended, Moved, Started};
use jcode_mobile_core::ConnectionPhase;

fn photo() -> SessionImage {
    SessionImage::new("image/jpeg", vec![1, 2, 3])
}

fn video() -> SessionImage {
    SessionImage::new("video/mp4", b"\0\0\0\x18ftypisom\0\0\0\0isommp42".to_vec())
}

fn picked_video(source: u64, encoding: u8) -> SessionImage {
    let mut bytes = video().bytes.to_vec();
    if encoding != 0 { bytes.push(encoding); }
    SessionImage::from_picker(format!("video/mp4;jcode-source={source:x}"), bytes)
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
#[gpui::test]
fn video_taps_reach_playback_without_sending_or_disturbing_voice(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let selector = Box::leak(format!("video-{}", video().id).into_boxed_str());
    let fallback = media::play_video(&video()).unwrap_err();
    assert!(fallback.contains("iOS or Android"));
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("videos".into());
        app.attach.pending.push(video());
        app.composer.update(cx, |t, cx| t.set_text("Watch", cx));
        cx.notify();
    });
    tap(cx, selector);
    view.update(cx, |app, cx| {
        assert_eq!(app.test_toast(), Some(fallback));
        assert_eq!(app.attach.pending, [video()]);
        assert_eq!(app.composer.read(cx).text(), "Watch");
        assert!(app.session.transcript.is_empty());
        app.send_draft(cx);
        app.voice.starting = true;
        cx.notify();
    });
    tap(cx, selector);
    view.update(cx, |app, cx| {
        assert!(app.test_toast().unwrap().contains("voice message"));
        assert!(app.voice.starting);
        app.voice.starting = false;
        cx.notify();
    });
    tap(cx, selector);
    view.read_with(cx, |app, _| {
        assert_eq!(app.test_toast(), Some(fallback));
        assert_eq!(app.session.transcript.len(), 1);
        assert_eq!(app.session.images_for(app.session.transcript[0].id), [video()]);
        assert!(app.attach.thumbs.0.borrow().is_empty());
    });
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
#[gpui::test]
fn a_synced_tool_video_is_playable_on_the_assistant_row(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let (mime, data) = video().wire();
    view.update(cx, |app, cx| {
        app.session.apply_synced_messages(serde_json::from_value(serde_json::json!([
            {"seq":1,"role":"assistant","text":"","tool_calls":[{"id":"clip","name":"read"}]},
            {"seq":2,"role":"tool","text":"[Video]","display_text":"",
             "tool_results":[{"tool_use_id":"clip","content":"Video attached"}],
             "images":[{"media_type":mime,"data":data}]}
        ])).unwrap());
        assert_eq!(app.session.images_for(1), [video()]);
        cx.notify();
    });
    let selector = Box::leak(format!("video-{}", video().id).into_boxed_str());
    tap(cx, selector);
    view.read_with(cx, |app, _| {
        assert_eq!(app.test_toast(), media::play_video(&video()).err());
        assert!(app.attach.thumbs.0.borrow().is_empty());
        assert!(app.attach.pending.is_empty());
        assert_eq!(app.session.transcript.len(), 1);
    });
}

#[gpui::test]
fn sleeping_send_only_replays_the_unchanged_draft_once(cx: &mut TestAppContext) {
    use jcode_mobile_core::{Config, Connection, jcode_sdk::{Error, ErrorKind}};
    let (view, cx) = mount(cx);
    // Supply the real resume handle, but inject all UI phases offline.
    let config = Config::custom(Arc::new(|| Err(Error::new(ErrorKind::Cancelled, "offline"))));
    view.update(cx, |app, cx| {
        app.connection = Some(Connection::start(config, None, |_| {}));
        app.session.phase = ConnectionPhase::Sleeping;
        app.session.session_id = Some("session_exec-fixture".into());
        app.composer.update(cx, |t, cx| t.set_text("draft", cx));
        app.attach.pending = vec![video()];
        cx.notify();
    });
    for change in ["edit", "remove", "switch", "path lost", "unchanged"] {
        tap(cx, "send");
        view.update(cx, |app, cx| {
            assert_eq!(app.session.phase, ConnectionPhase::Connecting);
            assert!(app.waking_draft.is_some());
            assert!(app.session.transcript.is_empty());
            assert_eq!(app.attach.pending, [video()]);
            match change {
                "edit" => app.composer.update(cx, |t, cx| t.set_text("edited", cx)),
                "remove" => app.attach.pending.clear(),
                "path lost" => {
                    use crate::notify::PushEvent;
                    app.on_push(PushEvent::NetworkUnavailable(true), cx);
                    app.on_push(PushEvent::NetworkUnavailable(false), cx);
                    assert_eq!(app.attach.pending, [video()]);
                }
                "switch" => {
                    let id = app.active_tab;
                    app.new_tab(cx);
                    app.focus_tab(id, cx);
                }
                _ => {}
            }
            app.session.phase = ConnectionPhase::Connected;
            app.flush_pending_send(cx);
            app.flush_pending_send(cx);
            assert!(app.waking_draft.is_none());
            if change == "unchanged" {
                assert_eq!(app.session.transcript.len(), 1);
                let sent = &app.session.transcript[0];
                assert_eq!(sent.text, "edited");
                assert_eq!(app.session.images_for(sent.id), &[video()]);
            } else {
                assert!(app.session.transcript.is_empty());
                assert_eq!(app.composer.read(cx).text(), "edited");
                app.attach.pending = vec![video()];
                app.session.phase = ConnectionPhase::Sleeping;
            }
            cx.notify();
        });
    }
}

#[gpui::test]
fn video_picker_keeps_valid_items_and_sends_without_image_decoding(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let id = video().id;
    let badge = Box::leak(format!("video-{id}").into_boxed_str());
    let viewer = Box::leak(format!("open-photo-{id}").into_boxed_str());
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("videos".into());
        app.session.is_processing = false;
        let request = app.begin_pick(Source::Library).unwrap().request;
        app.on_media(request, media::picker_status(4), cx);
        app.on_media(
            request,
            Event::Attachment(SessionImage::new("video/mp4", vec![0])),
            cx,
        );
        assert!(app.attach.pending.is_empty());
        app.on_media(request, Event::Attachment(picked_video(0x48176208ace2f53b, 0)), cx);
        app.on_media(request, media::picker_status(1), cx);
        assert_eq!(app.attach.pending, vec![video()]);
        assert!(app.attach.target.is_none());
    });
    crate::app::navigation_coverage::draw(cx);
    assert!(cx.debug_bounds(badge).is_some());
    assert!(cx.debug_bounds(viewer).is_none());
    view.read_with(cx, |app, _| {
        assert!(!app.attach.thumbs.0.borrow().contains_key(&id))
    });
    tap(cx, "send");
    view.read_with(cx, |app, _| {
        let prompt = app.session.transcript.last().unwrap();
        assert_eq!(prompt.text, "Video attached.");
        assert_eq!(app.session.images_for(prompt.id), &[video()]);
        assert!(app.attach.pending.is_empty());
        assert!(!app.attach.thumbs.0.borrow().contains_key(&id));
    });
}

#[gpui::test]
fn native_video_reencoding_cannot_duplicate_a_pick_or_reinsert_a_removed_tile(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let batch = app.begin_pick(Source::Library).unwrap();
        let original = picked_video(1, 1);
        app.on_media(batch.request, Event::Attachment(original.clone()), cx);
        app.remove_attachment(batch.tab, original.id, cx);
        app.on_media(batch.request, Event::Attachment(picked_video(1, 2)), cx);
        let sibling = picked_video(2, 3);
        app.on_media(batch.request, Event::Attachment(sibling.clone()), cx);
        app.on_media(batch.request, Event::Done, cx);
        assert_eq!(app.attach.pending, [sibling.clone()]);

        // A new selection can re-add the removed source, not the retained one.
        let next = app.begin_pick(Source::Files).unwrap();
        app.on_media(next.request, Event::Attachment(picked_video(2, 4)), cx);
        app.on_media(next.request, Event::Attachment(picked_video(3, 3)), cx);
        app.on_media(next.request, Event::Attachment(picked_video(1, 5)), cx);
        app.on_media(next.request, Event::Done, cx);
        assert_eq!(app.attach.pending, [sibling, picked_video(1, 5)]);
    });
}

#[gpui::test]
fn video_picker_replays_cannot_reinsert_a_removed_clip_or_add_a_camera_still(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("capture".into());
        app.session.is_processing = true;
        let library = app.begin_pick(Source::Library).unwrap().request;
        app.on_media(library, Event::Attachment(video()), cx);
        app.remove_attachment(app.active_tab, video().id, cx);
        // A delayed item callback can race removing its tile while other
        // selections are still loading. A sibling must still be accepted.
        app.on_media(library, Event::Attachment(video()), cx);
        app.on_media(library, Event::Attachment(photo()), cx);
        app.on_media(library, Event::Done, cx);
        assert_eq!(app.attach.pending, [photo()]);

        // A fresh request can explicitly reselect the clip. A camera request
        // represents exactly one capture, even if a preview arrives too.
        let camera = app.begin_pick(Source::Camera).unwrap().request;
        app.on_media(camera, Event::Attachment(video()), cx);
        app.on_media(camera, Event::Attachment(SessionImage::new("image/jpeg", vec![7])), cx);
        app.send_draft(cx);
        assert!(app.session.transcript.is_empty());
        app.on_media(camera, Event::Done, cx);
        app.send_draft(cx);
        app.on_media(camera, Event::Attachment(video()), cx);
        app.on_media(camera, Event::Done, cx);
        app.send_draft(cx);
        assert_eq!(app.session.pending_interrupts, ["Photos and videos attached."]);
        assert_eq!(app.session.images_for(app.session.transcript[0].id), [photo(), video()]);
        assert!(app.attach.pending.is_empty());
    });
}

#[gpui::test]
fn video_picker_only_charges_accepted_items_to_its_own_draft(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let cloud = app.active_tab;
        app.open_local_chat(serde_json::from_value(serde_json::json!({
            "session_id": "picker", "source": "local", "live": true, "busy": false
        })).unwrap(), None, cx);
        let clip = |kib: usize| {
            let mut bytes = video().bytes.to_vec();
            bytes.resize(kib * 1024, 0);
            SessionImage::new("video/mp4", bytes)
        };
        app.attach.pending.push(clip(500));
        let batch = app.begin_pick(Source::Library).unwrap();
        let room = |slots, kib: usize| Some((slots, VideoBudget::Computer(kib * 1024)));
        app.on_media(batch.request, Event::Attachment(clip(500)), cx);
        assert_eq!(app.pick_room(batch), room(3, 524));
        app.on_media(batch.request, Event::Attachment(SessionImage::new("video/mp4", vec![1])), cx);
        app.on_media(batch.request, media::picker_status(4), cx);
        app.focus_tab(cloud, cx);
        assert_eq!(app.pick_room(batch), room(3, 524));
        app.on_media(batch.request, Event::Attachment(clip(300)), cx);
        assert_eq!(app.pick_room(batch), room(2, 224));
        assert!(app.attach.pending.is_empty());
        app.focus_tab(batch.tab, cx);
        app.remove_attachment(batch.tab, clip(300).id, cx);
        app.on_media(batch.request, Event::Attachment(clip(300)), cx);
        assert_eq!(app.pick_room(batch), room(3, 524));
        app.on_media(batch.request, Event::Done, cx);
        assert!(app.pick_room(batch).is_none());
        assert_eq!(app.attach.pending, [clip(500)]);

        // Android's Files picker can mix documents and videos in one batch.
        let files = app.begin_pick(Source::Files).unwrap();
        let note = SessionImage::file("note.txt", vec![b'a'; 32 * 1024]);
        app.on_media(files.request, Event::Attachment(note.clone()), cx);
        app.on_media(files.request, Event::Attachment(note), cx);
        app.on_media(files.request, media::picker_status(10), cx);
        assert_eq!(app.pick_room(files), room(2, 492));
        app.on_media(files.request, Event::Attachment(clip(492)), cx);
        assert_eq!(app.pick_room(files), room(1, 0));
        app.on_media(files.request, Event::Done, cx);
        assert!(app.pick_room(files).is_none());
    });
}

#[gpui::test]
fn video_voice_hold_does_not_consume_the_next_drafts_slots(cx: &mut TestAppContext) {
    for success in [true, false] {
        let (view, cx) = mount(cx);
        let first = vec![video(), photo(), SessionImage::new("image/png", vec![7]),
            SessionImage::file("first.txt", vec![8; jcode_mobile_core::session::MAX_FILE_BYTES])];
        let later = SessionImage::file("later.txt", vec![9]);
        view.update(cx, |app, cx| {
            app.session.session_id = Some("voice-media".into());
            app.session.phase = ConnectionPhase::Connected;
            app.attach.pending = first.clone();
            app.prepare_voice_draft(true, cx);
            let result = if success { Ok("Send first".into()) } else { Err("lost connection".into()) };
            app.voice.recording = Some(crate::voice_stream::Recording::test_delayed(std::time::Duration::ZERO, result));
            app.finish_overscroll_voice(cx);
            assert!(app.voice.sending() && app.unreserved_attachments().is_empty());
            let pick = app.begin_pick(Source::Files).expect("the editable tray is empty");
            assert_eq!(app.pick_room(pick), Some((4, VideoBudget::PerClip)));
            app.on_media(pick.request, Event::Attachment(later.clone()), cx);
            app.on_media(pick.request, Event::Done, cx);
            assert_eq!(app.unreserved_attachments(), [later.clone()]);
        });
        cx.run_until_parked();
        view.update(cx, |app, _| {
            assert!(!app.voice.sending());
            assert_eq!(app.attach.pending, [later.clone()]);
            if success {
                assert_eq!(app.session.transcript.len(), 1);
                assert_eq!(app.session.images_for(app.session.transcript[0].id), first);
                assert!(!app.session.has_recalled_prompt());
            } else {
                assert!(app.session.transcript.is_empty());
                assert_eq!(app.session.take_recalled_prompt(), Some((String::new(), first)));
            }
        });
    }
}

#[gpui::test]
fn video_voice_hold_keeps_a_refused_caption_apart_from_a_new_clip(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let later = SessionImage::new("video/webm", vec![0x1a, 0x45, 0xdf, 0xa3]);
    view.update(cx, |app, cx| {
        app.session.session_id = Some("voice-review".into());
        app.session.phase = ConnectionPhase::Disconnected;
        app.attach.pending.push(picked_video(1, 0));
        app.prepare_voice_draft(true, cx);
        app.voice.recording = Some(crate::voice_stream::Recording::test_delayed(
            std::time::Duration::ZERO, Ok("inspect this".into()),
        ));
        app.finish_overscroll_voice(cx);
        let pick = app.begin_pick(Source::Library).unwrap();
        app.on_media(pick.request, Event::Attachment(video()), cx);
        app.on_media(pick.request, Event::Attachment(picked_video(1, 2)), cx);
        assert!(app.unreserved_attachments().is_empty(), "a queued clip cannot be picked twice");
        app.on_media(pick.request, Event::Attachment(later.clone()), cx);
        app.on_media(pick.request, Event::Done, cx);
        app.composer.update(cx, |input, cx| input.set_text("later", cx));
    });
    cx.run_until_parked();
    view.update(cx, |app, cx| {
        assert_eq!(app.attach.pending, [later.clone()]);
        assert_eq!(app.composer.read(cx).text(), "later");
        assert!(app.session.has_recalled_prompt());
        app.remove_attachment(app.active_tab, later.id, cx);
        app.composer.update(cx, |input, cx| input.set_text("", cx));
        cx.notify();
    });
    tap(cx, "restore-queued-message");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.attach.pending, [video()]);
        assert_eq!(app.composer.read(cx).text(), "inspect this");
        assert!(!app.session.has_recalled_prompt());
        assert_eq!(app.debug_share_probe.submitted_count, 0);
    });
}

#[gpui::test]
fn video_voice_hold_keeps_the_synced_picker_budget_through_parking(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let cloud = app.active_tab;
        app.open_local_chat(serde_json::from_value(serde_json::json!({
            "session_id": "voice-park", "source": "local", "live": true, "busy": false
        })).unwrap(), None, cx);
        let max = jcode_mobile_core::mobile_sync::MAX_ATTACHMENT_BYTES;
        let mut bytes = video().bytes.to_vec();
        bytes.resize(max, 1);
        let earlier = SessionImage::new("video/mp4", bytes);
        app.attach.pending.push(earlier.clone());
        app.prepare_voice_draft(true, cx);
        app.voice.recording = Some(crate::voice_stream::Recording::test_delayed(
            std::time::Duration::ZERO, Ok("late".into()),
        ));
        app.finish_overscroll_voice(cx);
        let pick = app.begin_pick(Source::Library).unwrap();
        let entire = Some((4, VideoBudget::Computer(max)));
        assert_eq!(app.pick_room(pick), entire);
        // Navigation cancels queued speech, not a native library batch.
        app.focus_tab(cloud, cx);
        assert_eq!(app.pick_room(pick), entire);
        app.on_media(pick.request, Event::Attachment(video()), cx);
        app.on_media(pick.request, Event::Done, cx);
        assert!(app.attach.pending.is_empty() && !app.session.has_recalled_prompt());
        app.focus_tab(pick.tab, cx);
        assert_eq!(app.attach.pending, [video()]);
        app.remove_attachment(pick.tab, video().id, cx);
        app.restore_recalled_prompt(cx);
        assert_eq!(app.attach.pending, [earlier]);
        assert!(!app.session.has_recalled_prompt());
    });
    cx.run_until_parked();
    view.read_with(cx, |app, _| assert_eq!(app.debug_share_probe.submitted_count, 0));
}

#[gpui::test]
fn video_limit_uses_the_picker_route_even_after_a_tab_switch(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let cloud = app.active_tab;
        app.open_local_chat(serde_json::from_value(serde_json::json!({
            "session_id": "limit", "source": "local", "live": true, "busy": false
        })).unwrap(), None, cx);
        let local = app.active_tab;
        app.attach.pending.push(photo());
        let request = app.begin_pick(Source::Library).unwrap().request;
        app.focus_tab(cloud, cx);
        app.focus_tab(local, cx);
        app.on_media(request, media::picker_status(4), cx);
        assert!(app.test_toast().unwrap().contains("1 MiB"));
        app.on_media(request, Event::Done, cx);
        assert_eq!(app.attach.pending, [photo()]);
        app.focus_tab(cloud, cx);
        let request = app.begin_pick(Source::Camera).unwrap().request;
        app.on_media(request, media::picker_status(4), cx);
        assert!(app.test_toast().unwrap().contains("16 MiB"));
        app.on_media(request, Event::Done, cx);
    });
}

#[gpui::test]
fn updated_computer_takes_cloud_sized_videos_and_losing_support_restores_the_shared_limit(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.open_local_chat(serde_json::from_value(serde_json::json!({
            "session_id": "large", "source": "local", "live": true, "busy": false,
            "context": {"attachment_refs": true}
        })).unwrap(), None, cx);
        let tab = app.active_tab;
        let pick = app.begin_pick(Source::Library).unwrap();
        assert_eq!(app.pick_room(pick), Some((4, VideoBudget::PerClip)));
        let clip = |last: u8| {
            let mut bytes = video().bytes.to_vec();
            bytes.resize(jcode_mobile_core::session::MAX_VIDEO_BYTES, last);
            SessionImage::new("video/mp4", bytes)
        };
        for last in [1, 2] {
            app.on_media(pick.request, Event::Attachment(clip(last)), cx);
        }
        assert_eq!(app.pick_room(pick), Some((2, VideoBudget::PerClip)));
        assert_eq!(app.attach.pending.len(), 2);
        app.on_media(pick.request, media::picker_status(4), cx);
        assert!(app.test_toast().unwrap().contains("16 MiB"));
        // The same computer restarted on an older version.
        app.test_clear_computer_context(tab);
        assert_eq!(app.pick_room(pick), Some((2, VideoBudget::Computer(0))));
        app.on_media(pick.request, media::picker_status(4), cx);
        assert!(app.test_toast().unwrap().contains("Update Jcode"));
        app.on_media(pick.request, Event::Done, cx);
    });
}

#[gpui::test]
fn mixed_video_draft_supports_removal_and_busy_send(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.attach.pending = vec![video(), photo()];
        cx.notify();
    });
    tap(cx, "attachment-0");
    view.update(cx, |app, cx| {
        assert_eq!(app.attach.pending, vec![photo()]);
        app.attach.pending.push(video());
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("busy".into());
        app.session.is_processing = true;
        app.send_draft(cx);
        let prompt = app.session.transcript.last().unwrap();
        assert!(prompt.is_queued);
        assert_eq!(prompt.text, "Photos and videos attached.");
        assert_eq!(app.session.images_for(prompt.id), &[photo(), video()]);
        assert!(app.attach.pending.is_empty());
    });
}

fn composer_edit_menu(view: &gpui::Entity<MobileApp>, cx: &mut gpui::VisualTestContext) {
    // First focus reserves space for the preview keyboard and moves the
    // composer. Dispatch the GPUI double-tap result at its settled position.
    // The portable recognizer uses wall time, so drawing this full app twice
    // between raw taps can exceed its interval on a loaded parallel runner.
    tap(cx, "composer-input");
    view.update(cx, |app, cx| {
        app.inset_anim = None;
        cx.notify();
    });
    crate::app::navigation_coverage::draw(cx);
    let position = cx.debug_bounds("composer-input").unwrap().center();
    cx.update(|window, _| window.set_emulate_touch_from_mouse(false));
    cx.simulate_event(gpui::MouseDownEvent {
        button: gpui::MouseButton::Left, position, modifiers: Default::default(),
        click_count: 2, first_mouse: false,
    });
    cx.simulate_event(gpui::MouseUpEvent {
        button: gpui::MouseButton::Left, position, modifiers: Default::default(), click_count: 2,
    });
    cx.update(|window, _| window.set_emulate_touch_from_mouse(true));
    crate::app::navigation_coverage::draw(cx);
    assert!(cx.debug_bounds("composer-edit-menu").is_some(), "double tap opens edit menu");
    // This is the exact item list consumed by the renderer, not a second test
    // menu. Hit-test both real controls as well as asserting no extra items.
    assert_eq!(crate::text_input::COMPOSER_EDIT_ITEMS, [
        ("composer-paste", "Paste"), ("composer-select-all", "Select All"),
    ]);
    for (selector, _) in crate::text_input::COMPOSER_EDIT_ITEMS {
        assert!(cx.debug_bounds(selector).is_some());
    }
}

#[gpui::test]
fn composer_paste_menu_inserts_clipboard_text_at_caret_and_selects_all(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let (view, cx) = mount(cx);
    let composer = view.read_with(cx, |app, _| app.composer.clone());
    composer.update(cx, |input, cx| input.set_text("before after", cx));
    cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("🦀\ntext ".into())));
    composer_edit_menu(&view, cx);
    cx.update(|window, cx| composer.update(cx, |input, cx| {
        input.set_selected_text_range(7..7, window, cx);
    }));
    tap(cx, "composer-paste");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "before 🦀\ntext after");
        assert!(app.attach.pending.is_empty());
    });
    crate::app::navigation_coverage::draw(cx);
    assert!(cx.debug_bounds("composer-edit-menu").is_none());
    composer_edit_menu(&view, cx);
    tap(cx, "composer-select-all");
    composer.read_with(cx, |input, _| assert_eq!(input.selected_text(), input.text()));
}

#[gpui::test]
fn composer_paste_menu_attaches_bounded_clipboard_image_and_enforces_four_photo_cap(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    for index in 0..5 {
        let pixels = image::RgbImage::from_pixel(1600, 16, image::Rgb([index * 40, 45, 90]));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(pixels).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes.into_inner());
        let mut clipboard = gpui::ClipboardItem::new_image(&image);
        // Images take priority over accompanying filenames/URLs.
        clipboard.entries.push("do not paste this filename".to_string().into());
        cx.update(|_, cx| cx.write_to_clipboard(clipboard));
        composer_edit_menu(&view, cx);
        tap(cx, "composer-paste");
        view.read_with(cx, |app, cx| {
            assert_eq!(app.attach.pending.len(), (index as usize + 1).min(MAX_ATTACHMENTS));
            assert!(app.composer.read(cx).text().is_empty());
            for photo in &app.attach.pending {
                assert_eq!(photo.media_type, "image/jpeg");
                assert!(photo.bytes.len() <= crate::composer_clipboard::MAX_PHOTO_BYTES);
                let decoded = image::load_from_memory(&photo.bytes).unwrap();
                assert!(decoded.width() <= 1440 && decoded.height() <= 1440);
            }
        });
    }
}

#[gpui::test]
fn composer_paste_menu_long_press_opens_same_two_items_even_with_empty_clipboard(cx: &mut TestAppContext) {
    let (_, cx) = mount(cx);
    tap(cx, "composer-input");
    crate::app::navigation_coverage::draw(cx);
    let bounds = cx.debug_bounds("composer-input").unwrap();
    // The touch target includes the input's padding, not just painted glyphs.
    let position = gpui::point(bounds.center().x, bounds.origin.y + px(2.));
    cx.simulate_event(gpui::LongPressEvent {
        phase: gpui::TouchPhase::Started, start_position: position, position,
    });
    crate::app::navigation_coverage::draw(cx);
    assert!(cx.debug_bounds("composer-edit-menu").is_some());
    assert!(cx.debug_bounds("composer-paste").is_some());
    assert!(cx.debug_bounds("composer-select-all").is_some());
    tap(cx, "composer-paste");
    crate::app::navigation_coverage::draw(cx);
    assert!(cx.debug_bounds("composer-edit-menu").is_none());
}

#[gpui::test]
fn photo_only_send_attaches_to_prompt_and_clears_draft(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("photos".into());
        app.session.is_processing = false;
        app.attach.pending.push(photo());
        cx.notify();
    });
    tap(cx, "send");
    view.read_with(cx, |app, _| {
        let prompt = app.session.transcript.last().unwrap();
        assert_eq!(prompt.text, "Photo attached.");
        assert_eq!(app.session.images_for(prompt.id), &[photo()]);
        assert!(app.attach.pending.is_empty());
    });
}

#[gpui::test]
fn plus_shows_three_nonoverlapping_attachment_controls(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::draw;
    let (view, cx) = mount(cx);
    let choices = ["attach-camera", "attach-library", "attach-file"];
    for ((width, height), choice) in [(320., 568.), (390., 844.), (430., 932.)].into_iter().zip(choices) {
        view.update(cx, |app, cx| {
            app.device = Some((width, height));
            cx.notify();
        });
        cx.simulate_resize(size(px(width), px(height)));
        tap(cx, "attach-photo");
        draw(cx);
        let buttons = choices.map(|id| cx.debug_bounds(id).unwrap());
        let repo = cx.debug_bounds("location").unwrap();
        let mut right = repo.right();
        for button in buttons {
            assert_eq!(button.size, size(px(44.), px(44.)));
            assert_eq!(button.center().y, repo.center().y);
            assert!(button.left() >= right && button.right() <= px(width), "{width}: {buttons:?}");
            right = button.right();
        }
        let preview = cx.debug_bounds("attach-preview").expect("+ opens the viewfinder");
        assert_eq!(preview.left(), repo.left());
        assert_eq!(preview.right(), right);
        assert!(preview.size.width >= px(width - 28.), "{preview:?}");
        assert!(preview.size.height >= px(160.) && preview.size.height <= px(height * 0.35));
        assert!(preview.top() >= px(height * 0.4));
        assert!(preview.bottom() <= buttons[0].top());
        assert!(buttons[0].bottom() <= cx.debug_bounds("composer-input").unwrap().top());
        assert!(cx.debug_bounds("camera-pane").is_none());
        assert!(cx.debug_bounds("attaching-photo-indicator").is_none());
        view.read_with(cx, |app, _| assert!(!app.attaching_media() && !app.media_owns_tab(app.active_tab)));
        assert!(cx.debug_bounds("attach-video-file").is_none());
        tap(cx, choice);
        draw(cx);
        assert!(choices.iter().all(|id| cx.debug_bounds(id).is_none()));
        assert!(cx.debug_bounds("attach-preview").is_none());
        assert_eq!(cx.debug_bounds("location").unwrap().right(), right, "return the full row to the repo");
        view.read_with(cx, |app, _| assert!(!app.attach.menu && app.attach.tray_camera.is_none()));
    }
}

#[gpui::test]
fn tray_camera_is_passive_until_a_live_tile_tap_and_never_sends(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::draw;
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("camera-preview".into());
        app.composer.update(cx, |t, cx| t.set_text("Keep my caption", cx));
        app.attach.pending.push(video());
    });
    tap(cx, "attach-photo");
    let first = view.update(cx, |app, cx| {
        let request = app.attach.tray_camera.unwrap();
        app.on_media(request, Event::Attachment(photo()), cx);
        assert_eq!(app.attach.pending, [video()], "unsolicited photo");
        request
    });
    tap(cx, "attach-photo");
    view.read_with(cx, |app, _| assert!(app.attach.tray_camera.is_none()));
    tap(cx, "attach-photo");
    let current = view.update(cx, |app, cx| {
        let current = app.attach.tray_camera.unwrap();
        assert_ne!(current, first);
        app.begin_tray_capture(first, false, cx);
        app.begin_tray_capture(first, true, cx);
        app.on_media(first, Event::Unavailable, cx);
        assert!(!app.attaching_media());
        assert_eq!(app.attach.tray_camera, Some(current));
        current
    });
    tap(cx, "attach-preview");
    draw(cx);
    assert!(cx.debug_bounds("attachment-menu").is_none());
    assert!(cx.debug_bounds("camera-pane").is_none());
    tap(cx, "send");
    view.update(cx, |app, cx| {
        let pick = app.attach.target.unwrap();
        assert_eq!((pick.request, pick.tab, pick.source), (current, app.active_tab, Source::Camera));
        assert!(app.attaching_media());
        app.on_media(current, Event::Attachment(photo()), cx);
        app.on_media(current, Event::Done, cx);
        assert!(!app.attaching_media() && app.attach.tray_camera.is_none());
        assert_eq!(app.composer.read(cx).text(), "Keep my caption");
        assert_eq!(app.attach.pending, [video(), photo()]);
        assert!(app.session.transcript.is_empty());
    });
    // An uncommitted preview, unlike an actual capture, never disables Send.
    tap(cx, "attach-photo");
    tap(cx, "send");
    draw(cx);
    view.read_with(cx, |app, _| {
        assert!(app.attach.tray_camera.is_none() && !app.attach.menu);
        assert_eq!(app.session.transcript.len(), 1);
        assert_eq!(app.session.transcript[0].text, "Keep my caption");
        assert_eq!(app.session.images_for(app.session.transcript[0].id), [video(), photo()]);
    });
}

fn press_tray_preview(
    view: &gpui::Entity<MobileApp>,
    cx: &mut gpui::VisualTestContext,
    millis: u64,
) -> (u64, gpui::Point<Pixels>) {
    tap(cx, "attach-photo");
    draw(cx);
    let request = view.read_with(cx, |app, _| app.attach.tray_camera.unwrap());
    let at = cx.debug_bounds("attach-preview").unwrap().center();
    touch_at(cx, 7, Started, at);
    cx.run_until_parked();
    cx.executor().advance_clock(std::time::Duration::from_millis(millis));
    cx.run_until_parked();
    draw(cx);
    (request, at)
}

#[gpui::test]
fn tray_video_short_touch_still_takes_a_photo_on_lift(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let (request, at) = press_tray_preview(&view, cx, 499);
    view.read_with(cx, |app, _| assert!(app.attach.menu && app.attach.target.is_none()));
    touch_at(cx, 7, Ended, at);
    view.update(cx, |app, cx| {
        assert!(!app.attach.menu && app.attaching_media());
        app.on_media(request, Event::Attachment(photo()), cx);
        app.on_media(request, Event::Done, cx);
        assert_eq!(app.attach.pending, [photo()]);
        assert!(app.session.transcript.is_empty());
    });
}

#[gpui::test]
fn tray_video_lift_over_send_appends_once_without_sending(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let tab = view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("tray-video".into());
        app.composer.update(cx, |t, cx| t.set_text("Keep my caption", cx));
        app.attach.pending.push(photo());
        app.active_tab
    });
    let (request, _) = press_tray_preview(&view, cx, 501);
    let send = cx.debug_bounds("send").unwrap().center();
    touch_at(cx, 7, Moved, send);
    assert!(cx.debug_bounds("attachment-menu").is_some());
    assert!(cx.debug_bounds("attach-preview").is_some());
    assert!(cx.debug_bounds("attaching-photo-indicator").is_none());
    view.update(cx, |app, cx| {
        let pick = app.attach.target.expect("hold must claim the draft before lift");
        assert_eq!((pick.request, pick.tab, pick.source), (request, tab, Source::Camera));
        assert!(app.begin_pick(Source::Library).is_none());
        app.open_video(&video(), cx);
        assert!(app.attach.holding_video(), "another tap cannot cancel the recording");
        assert!(app.attach.menu && app.attaching_media());
        // The clip is not authorized to enter the draft before release.
        app.on_media(request, Event::Attachment(video()), cx);
        assert_eq!(app.attach.pending, [photo()]);
    });
    touch_at(cx, 7, Ended, send);
    assert!(cx.debug_bounds("attachment-menu").is_none());
    assert!(cx.debug_bounds("attach-preview").is_none());
    assert!(cx.debug_bounds("attaching-photo-indicator").is_some());
    view.update(cx, |app, cx| {
        assert!(!app.attach.menu && app.attaching_media());
        assert_eq!(app.attach.target.unwrap().request, request);
        assert_eq!(app.attach.pending, [photo()]);
        app.on_media(request, Event::Attachment(video()), cx);
        assert!(app.attaching_media());
        app.on_media(request, Event::Done, cx);
        assert!(app.attach.target.is_none() && app.attach.tray_camera.is_none());
        assert_eq!(app.attach.pending, [photo(), video()]);
        assert_eq!(app.composer.read(cx).text(), "Keep my caption");
        assert!(app.session.transcript.is_empty());
    });
}

#[gpui::test]
fn tray_video_cancel_or_tab_switch_discards_late_capture(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    for switch in [false, true] {
        let (request, at) = press_tray_preview(&view, cx, 501);
        view.read_with(cx, |app, _| assert!(app.attach.menu && app.attaching_media()));
        if switch {
            view.update(cx, |app, cx| {
                let owner = app.active_tab;
                app.new_tab(cx);
                assert_ne!(app.active_tab, owner);
                assert!(app.attach.target.is_none(), "cancel before the old finger lifts");
            });
            draw(cx);
            touch_at(cx, 7, Ended, at);
        } else {
            touch_at(cx, 7, Cancelled, at);
        }
        assert!(cx.debug_bounds("attach-preview").is_none());
        assert!(cx.debug_bounds("attaching-photo-indicator").is_none());
        view.update(cx, |app, cx| {
            assert!(!app.attach.menu && app.attach.tray_camera.is_none());
            assert!(app.attach.target.is_none(), "must not fall through to a photo");
            app.on_media(request, Event::Attachment(video()), cx);
            app.on_media(request, Event::Done, cx);
            assert!(app.attach.pending.is_empty() && app.session.transcript.is_empty());
            assert!(app.parked.iter().all(|tab| tab.attachments.is_empty()));
        });
    }
}

#[gpui::test]
fn tray_video_rejected_hold_never_falls_through_to_snapshot(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.open_local_chat(serde_json::from_value(serde_json::json!({
            "session_id": "full-draft", "source": "local", "live": true, "busy": false
        })).unwrap(), None, cx);
        let limit = jcode_mobile_core::mobile_sync::MAX_ATTACHMENT_BYTES;
        app.attach.pending.push(SessionImage::new("image/jpeg", vec![1; limit]));
    });
    let (request, at) = press_tray_preview(&view, cx, 501);
    touch_at(cx, 7, Ended, at);
    view.read_with(cx, |app, _| {
        assert!(app.test_toast().unwrap().contains("No room for video"));
        assert_eq!(app.attach.tray_camera, Some(request));
        assert!(app.attach.menu && !app.attaching_media());
        assert_eq!(app.attach.pending.len(), 1);
    });
}

#[gpui::test]
fn tray_video_hidden_or_failed_recording_unlocks_draft(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    for hidden in [false, true] {
        let (request, at) = press_tray_preview(&view, cx, 501);
        view.update(cx, |app, cx| {
            assert!(app.attach.holding_video());
            if hidden {
                app.model_picker = true;
                cx.notify();
            } else {
                app.on_media(request, media::picker_status(11), cx);
                app.on_media(request, Event::Done, cx);
                assert!(app.test_toast().unwrap().contains("Could not record video"));
            }
        });
        draw(cx);
        touch_at(cx, 7, Ended, at);
        view.read_with(cx, |app, _| {
            assert!(!app.attach.menu && !app.attaching_media());
            assert!(app.attach.tray_camera.is_none() && app.attach.pending.is_empty());
        });
    }
}

#[gpui::test]
fn unavailable_preview_keeps_all_sources_and_no_hidden_camera(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::draw;
    let (view, cx) = mount(cx);
    tap(cx, "attach-photo");
    view.update(cx, |app, cx| {
        let request = app.attach.tray_camera.unwrap();
        app.on_media(request, Event::Unavailable, cx);
        assert!(app.attach.menu && !app.attaching_media());
        assert!(app.test_toast().is_none());
    });
    draw(cx);
    assert!(cx.debug_bounds("attach-preview").is_none());
    for id in ["attach-camera", "attach-library", "attach-file"] {
        let button = cx.debug_bounds(id).unwrap();
        assert_eq!(button.size, size(px(44.), px(44.)));
        assert_eq!(button.center().y, cx.debug_bounds("location").unwrap().center().y);
    }
    tap(cx, "attach-library");
    tap(cx, "attach-photo");
    view.update(cx, |app, cx| {
        assert!(app.attach.tray_camera.is_some());
        app.model_picker = true;
        cx.notify();
    });
    draw(cx);
    view.update(cx, |app, cx| {
        assert!(!app.attach.menu && app.attach.tray_camera.is_none());
        app.model_picker = false;
        cx.notify();
    });
    tap(cx, "attach-photo");
    cx.update(|window, cx| view.update(cx, |app, cx| {
        assert!(app.system_back(window, cx));
        assert!(!app.attach.menu && app.attach.tray_camera.is_none());
    }));
}

#[gpui::test]
fn cancelled_tray_shutter_and_tab_switch_reject_late_photos(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    for switch in [false, true] {
        tap(cx, "attach-photo");
        tap(cx, "attach-preview");
        let request = view.read_with(cx, |app, _| app.attach.target.unwrap().request);
        if switch {
            view.update(cx, |app, cx| app.new_tab(cx));
        } else {
            tap(cx, "attaching-photo-indicator");
        }
        view.update(cx, |app, cx| {
            assert!(app.attach.target.is_none() && app.attach.tray_camera.is_none());
            app.on_media(request, Event::Attachment(photo()), cx);
            app.on_media(request, Event::Done, cx);
            assert!(app.attach.pending.is_empty());
            assert!(app.parked.iter().all(|tab| tab.attachments.is_empty()));
        });
    }
}

#[gpui::test]
fn document_tiles_can_be_removed_and_sent_without_photo_decoding(cx: &mut TestAppContext) {
    use jcode_mobile_core::session::{FILE_TOO_LARGE, MAX_FILE_BYTES};
    let (view, cx) = mount(cx);
    let file = SessionImage::file("routes.csv", b"lake,5\n".to_vec());
    let selector = Box::leak(format!("file-{}", file.id).into_boxed_str());
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("documents".into());
        let request = app.begin_pick(Source::Files).unwrap().request;
        app.on_media(request, Event::Attachment(file.clone()), cx);
        app.on_media(request, Event::Done, cx);
        let request = app.begin_pick(Source::Files).unwrap().request;
        let too_much = SessionImage::file("more.bin", vec![0; MAX_FILE_BYTES]);
        app.on_media(request, Event::Attachment(too_much), cx);
        app.on_media(request, Event::Done, cx);
        assert_eq!(app.test_toast(), Some(FILE_TOO_LARGE));
        assert_eq!(app.attach.pending, [file.clone()]);
    });
    crate::app::navigation_coverage::draw(cx);
    assert!(cx.debug_bounds(selector).is_some());
    tap(cx, "attachment-0");
    view.update(cx, |app, cx| {
        assert!(app.attach.pending.is_empty());
        let request = app.begin_pick(Source::Files).unwrap().request;
        app.on_media(request, Event::Attachment(file.clone()), cx);
        app.on_media(request, Event::Done, cx);
    });
    tap(cx, "send");
    crate::app::navigation_coverage::draw(cx);
    assert!(cx.debug_bounds(selector).is_some());
    view.read_with(cx, |app, _| {
        let row = app.session.transcript.last().unwrap();
        assert_eq!(row.text, "File attached.");
        assert_eq!(app.session.images_for(row.id), [file]);
        assert!(app.attach.pending.is_empty());
        assert!(app.attach.thumbs.0.borrow().is_empty());
    });
}

#[gpui::test]
fn attachment_menu_and_remove_work_through_controls(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    tap(cx, "attach-photo");
    view.update(cx, |app, cx| {
        assert!(app.attach.menu);
        app.attach.pending.push(photo());
        cx.notify();
    });
    tap(cx, "attachment-0");
    view.read_with(cx, |app, _| assert!(app.attach.pending.is_empty()));
}

#[gpui::test]
fn in_flight_camera_blocks_submit_and_closes_with_its_tab(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.new_tab(cx);
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("camera-owner".into());
        app.composer.update(cx, |input, cx| input.set_text("draft", cx));
        app.open_camera(cx);
        assert!(app.attaching_media());
    });
    tap(cx, "send");
    view.update(cx, |app, cx| {
        app.send_draft(cx); // The keyboard submit path.
        assert!(app.session.transcript.is_empty());
        assert_eq!(app.composer.read(cx).text(), "draft");
        app.close_tab(app.active_tab, cx);
        assert!(!app.attach.camera);
        assert!(app.attach.target.is_none());
        assert!(!app.attaching_media());
    });
}

#[gpui::test]
fn attaching_indicator_cancel_preserves_draft_and_fences_old_callbacks(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let old = view.update(cx, |app, cx| {
        app.composer.update(cx, |input, cx| input.set_text("keep this", cx));
        let pick = app.begin_pick(Source::Library).unwrap();
        app.on_media(pick.request, Event::Attachment(video()), cx);
        app.offline = false;
        assert!(!app.scene_allows_voice(), "must not send a partial media batch");
        app.offline = true;
        pick.request
    });
    tap(cx, "attaching-photo-indicator");
    crate::app::navigation_coverage::draw(cx);
    assert!(cx.debug_bounds("attaching-photo-indicator").is_none());
    view.update(cx, |app, cx| {
        assert!(!app.attaching_media());
        assert_eq!(app.composer.read(cx).text(), "keep this");
        assert_eq!(app.attach.pending, [video()]);
        let new = app.begin_pick(Source::Camera).unwrap().request;
        assert_ne!(old, new);
        for event in [Event::Attachment(photo()), media::picker_status(6),
                      Event::Done, Event::Cancelled, Event::Unavailable] {
            app.on_media(old, event, cx);
        }
        assert!(app.attaching_media());
        assert_eq!(app.attach.pending, [video()]);
        app.on_media(new, Event::Attachment(photo()), cx);
        app.on_media(new, Event::Attachment(photo()), cx);
        app.on_media(new, Event::Done, cx);
        assert_eq!(app.attach.pending, [video(), photo()]);
        assert!(!app.attaching_media());
        app.offline = false;
        assert!(app.scene_allows_voice());
        app.offline = true;
    });
}

#[gpui::test]
fn parked_pick_uses_original_sync_budget_while_paste_uses_foreground_tab(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let cloud = app.active_tab;
        let session = serde_json::from_value(serde_json::json!({
            "session_id": "local-pick", "source": "local", "live": true, "busy": false
        })).unwrap();
        app.open_local_chat(session, None, cx);
        let local = app.active_tab;
        assert_ne!(local, cloud);
        let request = app.begin_pick(Source::Library).unwrap().request;
        app.focus_tab(cloud, cx);
        assert!(!app.attaching_media());
        assert!(app.begin_pick(Source::Camera).is_none());
        let cloud_photo = SessionImage::new("image/jpeg", vec![8; 1024 * 1024 + 1]);
        app.paste_photo(cloud_photo.clone(), cx);

        // Rejected siblings must neither consume a slot nor terminate the batch.
        let almost_full = SessionImage::new("image/jpeg", vec![9; 1024 * 1024 - photo().bytes.len()]);
        app.on_media(request, Event::Attachment(almost_full.clone()), cx);
        app.on_media(request, Event::Attachment(video()), cx);
        app.on_media(request, media::picker_status(6), cx);
        app.on_media(request, Event::Attachment(photo()), cx);
        app.on_media(request, Event::Done, cx);
        assert_eq!(app.attach.pending, [cloud_photo]);
        app.focus_tab(local, cx);
        app.paste_photo(video(), cx);
        assert_eq!(app.attach.pending, [almost_full, photo()]);
        assert!(jcode_mobile_core::mobile_sync::validate_message_images(&app.attach.pending, false).is_ok());
    });
}

#[gpui::test]
fn paste_during_pick_rechecks_slots_and_removal_uses_identity(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let third = SessionImage::new("image/png", vec![3]);
        let fourth = SessionImage::new("image/png", vec![4]);
        app.attach.pending = vec![photo(), video(), third.clone()];
        let request = app.begin_pick(Source::Library).unwrap().request;
        app.paste_photo(fourth.clone(), cx);
        app.on_media(request, Event::Attachment(SessionImage::new("image/png", vec![5])), cx);
        app.on_media(request, Event::Done, cx);
        assert_eq!(app.attach.pending, [photo(), video(), third.clone(), fourth.clone()]);
        app.remove_attachment(app.active_tab, photo().id, cx);
        app.remove_attachment(app.active_tab, photo().id, cx);
        app.remove_attachment(app.active_tab + 1, video().id, cx);
        assert_eq!(app.attach.pending, [video(), third, fourth]);
    });
}

#[gpui::test]
fn failed_pick_releases_external_prompt_without_sending_unfinished_draft(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("awake".into());
        app.composer.update(cx, |input, cx| input.set_text("draft", cx));
        app.attach.pending.push(photo());
        app.waking_draft = Some(("awake".into(), "draft".into(), vec![photo().id]));
        app.auto_send = Some("external".into());
        let request = app.begin_pick(Source::Library).unwrap().request;
        app.flush_pending_send(cx);
        assert!(app.session.transcript.is_empty());
        assert!(app.waking_draft.is_none());
        assert_eq!(app.auto_send.as_deref(), Some("external"));
        app.on_media(request, Event::Unavailable, cx);
        app.on_media(request, Event::Done, cx);
        assert_eq!(app.session.transcript.len(), 1);
        let prompt = &app.session.transcript[0];
        assert_eq!(prompt.text, "external");
        assert!(app.session.images_for(prompt.id).is_empty());
        assert_eq!(app.composer.read(cx).text(), "draft");
        assert_eq!(app.attach.pending, [photo()]);
    });
}

#[gpui::test]
fn external_prompt_cannot_cancel_or_claim_a_voice_video(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("external-voice".into());
        app.attach.pending.push(video());
        app.prepare_voice_draft(true, cx);
        app.voice.recording = Some(crate::voice_stream::Recording::test_delayed(
            std::time::Duration::ZERO, Ok("voice caption".into()),
        ));
        app.finish_overscroll_voice(cx);
        app.paste_photo(photo(), cx);
        app.composer.update(cx, |input, cx| input.set_text("newer", cx));
        app.auto_send = Some(" external ".into());
        app.flush_pending_send(cx);
        app.flush_pending_send(cx);
        assert!(app.voice.sending());
        assert_eq!(app.session.transcript.len(), 1);
        assert_eq!(app.session.transcript[0].text, "external");
        assert!(app.session.images_for(app.session.transcript[0].id).is_empty());
        assert_eq!(app.unreserved_attachments(), [photo()]);
    });
    cx.run_until_parked();
    view.read_with(cx, |app, cx| {
        assert_eq!(app.session.transcript.len(), 2);
        assert_eq!(app.session.images_for(app.session.transcript[1].id), [video()]);
        assert_eq!(app.composer.read(cx).text(), "newer");
        assert_eq!(app.attach.pending, [photo()]);
    });
}

#[gpui::test]
fn parked_cloud_pick_releases_only_its_external_prompt_once_on_focus(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let owner = app.active_tab;
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("cloud-owner".into());
        app.session.is_processing = false;
        app.composer.update(cx, |input, cx| input.set_text("caption", cx));
        let request = app.begin_pick(Source::Library).unwrap().request;
        app.auto_send = Some("external".into());
        app.flush_pending_send(cx);
        app.new_tab(cx);
        let other = app.active_tab;
        app.composer.update(cx, |input, cx| input.set_text("other", cx));
        app.focus_tab(owner, cx);
        assert!(app.session.transcript.is_empty());
        app.focus_tab(other, cx);
        app.on_media(request, Event::Attachment(photo()), cx);
        app.on_media(request, Event::Done, cx);
        assert!(app.session.transcript.is_empty());
        assert!(app.attach.pending.is_empty());
        assert_eq!(app.composer.read(cx).text(), "other");
        assert!(app.tab_session(owner).unwrap().transcript.is_empty());
        for _ in 0..2 {
            app.focus_tab(owner, cx);
            assert!(app.auto_send.is_none());
            assert_eq!(app.session.transcript.len(), 1);
            let sent = &app.session.transcript[0];
            assert_eq!(sent.text, "external");
            assert!(app.session.images_for(sent.id).is_empty());
            assert_eq!(app.composer.read(cx).text(), "caption");
            assert_eq!(app.attach.pending, [photo()]);
            app.focus_tab(other, cx);
        }
    });
}

#[gpui::test]
fn late_picker_result_stays_with_parked_tab_and_signout_drops_it(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let request = app.begin_pick(Source::Library).unwrap().request;
        app.park_active(cx);
        app.active_tab = 42;
        app.on_media(request, Event::Attachment(photo()), cx);
        assert!(app.attach.pending.is_empty());
        assert_eq!(app.parked.last().unwrap().attachments, vec![photo()]);
        app.clear_attachments();
        let current = app.begin_pick(Source::Library).unwrap().request;
        app.on_media(request, Event::Attachment(photo()), cx);
        app.on_media(request, Event::Done, cx);
        assert!(app.attach.pending.is_empty());
        assert!(app.attaching_media());
        app.on_media(current, Event::Cancelled, cx);
        assert!(!app.attaching_media());
    });
}

#[test]
fn invalid_thumbnail_is_rejected() {
    assert!(thumbnail(b"not a photo", 384).is_none());
}

#[gpui::test]
fn assistant_image_only_row_has_a_visible_inline_preview(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let pixels = image::RgbaImage::from_pixel(16, 8, image::Rgba([255, 0, 0, 255]));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(pixels).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    let image = SessionImage::new("image/png", bytes.into_inner());
    let id = image.id;
    let (media_type, data) = image.wire();
    view.update(cx, |app, cx| {
        app.session.apply_synced_messages(serde_json::from_value(serde_json::json!([
            {"seq":22,"role":"assistant","text":"","images":[
                {"media_type":media_type,"data":data}]}
        ])).unwrap());
        cx.notify();
    });
    crate::app::navigation_coverage::draw(cx);
    cx.run_until_parked();
    let open = Box::leak(format!("open-photo-{id}").into_boxed_str());
    let bitmap = Box::leak(format!("inline-bitmap-{id}").into_boxed_str());
    for width in [320., 390., 430.] {
        view.update(cx, |app, cx| {
            app.device = Some((width, 844.));
            cx.notify();
        });
        cx.simulate_resize(gpui::size(px(width), px(844.)));
        crate::app::navigation_coverage::draw(cx);
        let fit = cx.debug_bounds(open).expect("decoded image must be visible");
        let viewport = view.read_with(cx, |app, _| app.transcript_scroll.bounds());
        assert!(fit.left() >= viewport.left() && fit.right() <= viewport.right());
        assert!(fit.size.width >= viewport.size.width - px(44.), "{fit:?} in {viewport:?}");
        assert!((fit.size.width - fit.size.height * 2.).abs() <= px(1.), "{fit:?}");
        assert_eq!(cx.debug_bounds(bitmap), Some(fit));
        tap(cx, open);
        crate::app::navigation_coverage::draw(cx);
        assert_eq!(cx.debug_bounds(open), Some(fit), "zoom must not reflow chat");
        assert_eq!(cx.debug_bounds(bitmap).unwrap().size.width, fit.size.width * 2.);
        assert!(cx.debug_bounds("viewer-close").is_none());
        tap(cx, open);
        crate::app::navigation_coverage::draw(cx);
        assert_eq!(cx.debug_bounds(bitmap), Some(fit));
    }
}

#[gpui::test]
fn undecodable_image_settles_to_explicit_unavailable_state(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let image = photo();
    let id = image.id;
    view.update(cx, |app, cx| {
        app.attach.pending.push(image);
        cx.notify();
    });
    crate::app::navigation_coverage::draw(cx);
    cx.run_until_parked();
    view.read_with(cx, |app, _| {
        assert!(matches!(app.attach.thumbs.0.borrow().get(&id), Some(Thumb::Unavailable)),
            "failed decoding must not stay in loading state forever");
    });
    crate::app::navigation_coverage::draw(cx);
    let selector = Box::leak(format!("image-placeholder-{id}").into_boxed_str());
    assert!(cx.debug_bounds(selector).is_some(), "failure keeps an explicit visible attachment placeholder");
}

#[test]
fn thumbnail_decodes_png_and_converts_red_to_bgra() {
    let pixels = image::RgbaImage::from_pixel(16, 8, image::Rgba([255, 0, 0, 255]));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(pixels).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    let thumb = thumbnail(bytes.get_ref(), 4).unwrap();
    assert_eq!(&thumb.as_bytes(0).unwrap()[..4], &[0, 0, 255, 255]);
}

#[gpui::test]
fn disconnected_photo_draft_is_preserved_and_busy_send_queues_it(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.attach.pending.push(photo());
        app.session.phase = ConnectionPhase::Disconnected;
        app.send_draft(cx);
        assert_eq!(app.attach.pending, vec![photo()]);
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("photos".into());
        app.session.is_processing = true;
        app.send_draft(cx);
        let prompt = app.session.transcript.last().unwrap();
        assert!(prompt.is_queued);
        assert_eq!(app.session.images_for(prompt.id), &[photo()]);
        assert!(app.attach.pending.is_empty());
    });
}

mod inline {
    use super::*;
    use crate::app::navigation_coverage::{draw, touch_at};
    use gpui::{Entity, Pixels, Point, TouchPhase, VisualTestContext, point};
    use jcode_mobile_core::{ApiEvent, ConnectionOutput, SessionState};

    fn png(width: u32) -> SessionImage {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(width, width / 2)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        SessionImage::new("image/png", bytes.into_inner())
    }

    fn selector(prefix: &str, id: u64) -> &'static str {
        Box::leak(format!("{prefix}-{id}").into_boxed_str())
    }

    const DIRECT: &str = "session_exec-feedback";

    fn direct(session: &mut SessionState) {
        session.session_id = Some(DIRECT.into());
        session.apply(ConnectionOutput::Event(ApiEvent::HelloOk {
            version: 1, server: "fixture".into(), capabilities: vec!["mobile.cloud.v1".into()],
        }));
        session.apply(ConnectionOutput::Phase(ConnectionPhase::Connected));
    }

    fn visible_prompt_tile(view: &Entity<MobileApp>, cx: &mut VisualTestContext, tile: &'static str) {
        let photo = cx.debug_bounds(tile).expect("photo or loading frame");
        let viewport = view.read_with(cx, |app, _| app.transcript_scroll.bounds());
        assert_eq!(photo.size.width, px(PROMPT_PHOTO));
        assert!(photo.size.height >= px(44.));
        assert_eq!(photo.intersect(&viewport), photo, "{tile} clipped in {viewport:?}");
        assert!(cx.debug_bounds("attachment-0").is_none(), "stale draft");
    }

    #[gpui::test]
    fn first_frame_send_reuses_dark_thumbnail_and_frames_loading_photo(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        let ready = png(180); // All black on a black canvas.
        let loading = png(220);
        let bitmap = selector("inline-bitmap", ready.id);
        let placeholder = selector("image-placeholder", loading.id);
        let label = selector("image-loading", loading.id);
        view.update(cx, |app, cx| {
            cx.set_global(Theme::pure_black());
            direct(&mut app.session);
            app.open_started = Some(std::time::Instant::now());
            app.open_resumes = true;
            app.animate_stream_in_tests = true;
            app.attach.thumbs.0.borrow_mut().insert(loading.id, Thumb::Loading);
            app.attach.pending = vec![ready, loading];
            app.composer.update(cx, |input, cx| input.set_text("Compare", cx));
            cx.notify();
        });
        draw(cx);
        cx.run_until_parked(); // Allow only the draft's first thumbnail to decode.
        draw(cx);
        assert_eq!(cx.debug_bounds(bitmap).unwrap().size.width, px(DRAFT_PHOTO));
        let send = cx.debug_bounds("send").unwrap().center();
        touch_at(cx, 1, Started, send);
        touch_at(cx, 1, Ended, send); // Draw inside the release event, before any work can settle.
        visible_prompt_tile(&view, cx, bitmap);
        visible_prompt_tile(&view, cx, placeholder);
        assert!(cx.debug_bounds(placeholder).unwrap().contains(&cx.debug_bounds(label).unwrap().center()));
        assert!(cx.debug_bounds("activity-uploading").is_some());

        view.update(cx, |app, cx| {
            app.session.apply(ConnectionOutput::Event(ApiEvent::MessageAccepted { session_id: "other".into() }));
            app.session.apply(ConnectionOutput::Event(ApiEvent::History {
                session_id: DIRECT.into(), messages: vec![], images: vec![],
            }));
            cx.notify();
        });
        draw(cx);
        visible_prompt_tile(&view, cx, bitmap);
        assert!(cx.debug_bounds("activity-uploading").is_some());
        view.update(cx, |app, cx| {
            app.session.apply(ConnectionOutput::Event(ApiEvent::MessageAccepted { session_id: DIRECT.into() }));
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("activity-uploading").is_none());
        assert!(cx.debug_bounds("transcript-activity").is_some());
        assert!(cx.debug_bounds(label).is_some(), "decoding and upload are independent");
    }

    #[test]
    fn media_upload_is_only_the_live_unaccepted_direct_turn() {
        let mut session = SessionState::default();
        session.phase = ConnectionPhase::Connected;
        session.session_id = Some(DIRECT.into());
        session.apply_intent(LocalIntent::UserSentMessage("Legacy".into()));
        session.attach_images_to_last_prompt(vec![photo()]);
        assert!(!session.uploading_media(), "an id alone does not establish direct Cloud");
        direct(&mut session);
        session.apply_intent(LocalIntent::UserSentMessage("Document".into()));
        session.attach_images_to_last_prompt(vec![SessionImage::file("a.txt", vec![1])]);
        assert!(!session.uploading_media());
        session.apply_intent(LocalIntent::UserSentMessage("Clip".into()));
        session.attach_images_to_last_prompt(vec![video()]);
        session.apply_intent(LocalIntent::UserQueuedInterrupt("Later".into()));
        session.attach_images_to_last_prompt(vec![photo()]);
        assert!(session.uploading_media(), "a follow-up cannot clear the current upload");
        for end in [
            ConnectionOutput::Phase(ConnectionPhase::Reconnecting { attempt: 1 }),
            ConnectionOutput::Phase(ConnectionPhase::Failed { reason: "offline".into() }),
            ConnectionOutput::Event(ApiEvent::TurnDone { session_id: DIRECT.into(), pending_soft_interrupts: None }),
        ] {
            let mut next = session.clone();
            next.apply(end);
            next.apply(ConnectionOutput::Phase(ConnectionPhase::Connected));
            next.is_processing = true;
            assert!(!next.uploading_media(), "no stale phase on a subsequent turn");
        }
        session.connection_epoch += 1;
        assert!(!session.uploading_media());
    }

    #[gpui::test]
    fn first_frame_woken_media_moves_from_draft_to_upload(cx: &mut TestAppContext) {
        use jcode_mobile_core::{Config, Connection, jcode_sdk::{Error, ErrorKind}};
        let (view, cx) = mount(cx);
        let photo = png(160);
        let frame = selector("image-placeholder", photo.id);
        let clip = selector("video", video().id);
        let config = Config::custom(Arc::new(|| Err(Error::new(ErrorKind::Cancelled, "offline"))));
        view.update(cx, |app, cx| {
            app.connection = Some(Connection::start(config, None, |_| {}));
            app.session.session_id = Some(DIRECT.into());
            app.session.phase = ConnectionPhase::Sleeping;
            app.attach.thumbs.0.borrow_mut().insert(photo.id, Thumb::Loading);
            app.attach.pending = vec![photo, video()];
            cx.notify();
        });
        tap(cx, "send");
        draw(cx);
        assert_eq!(cx.debug_bounds(frame).unwrap().size.width, px(DRAFT_PHOTO));
        assert_eq!(cx.debug_bounds(clip).unwrap().size.width, px(DRAFT_PHOTO));
        assert!(cx.debug_bounds("activity-uploading").is_none());
        view.update(cx, |app, cx| {
            direct(&mut app.session);
            app.flush_pending_send(cx);
        });
        draw(cx);
        visible_prompt_tile(&view, cx, frame);
        visible_prompt_tile(&view, cx, clip);
        assert!(cx.debug_bounds("activity-uploading").is_some());

        // The wake snapshot can arrive after the local handoff. An earlier
        // attachment-only turn has the exact same generated caption.
        view.update(cx, |app, cx| {
            let sent = app.session.transcript.last().unwrap().id;
            app.session.apply(ConnectionOutput::Event(ApiEvent::History {
                session_id: DIRECT.into(),
                messages: serde_json::from_value(serde_json::json!([
                    {"role":"user", "content":"Photos and videos attached."},
                    {"role":"assistant", "content":"Earlier answer"}
                ])).unwrap(),
                images: vec![],
            }));
            assert_eq!(app.session.transcript.last().unwrap().id, sent);
            assert_eq!(app.session.images_for(sent).len(), 2);
            cx.notify();
        });
        draw(cx);
        visible_prompt_tile(&view, cx, frame);
        assert!(cx.debug_bounds("activity-uploading").is_some());
        view.update(cx, |app, _| {
            app.session.apply(ConnectionOutput::Event(ApiEvent::MessageAccepted { session_id: DIRECT.into() }));
            app.session.apply(ConnectionOutput::Event(ApiEvent::History {
                session_id: DIRECT.into(),
                messages: serde_json::from_value(serde_json::json!([
                    {"role":"user", "content":"Photos and videos attached."},
                    {"role":"assistant", "content":"Earlier answer"},
                    {"role":"user", "content":"Photos and videos attached."}
                ])).unwrap(),
                images: vec![],
            }));
            assert_eq!(app.session.transcript.len(), 3, "accepted prompt was duplicated");
            assert!(app.session.images_for(app.session.transcript[0].id).is_empty());
            assert_eq!(app.session.images_for(app.session.transcript[2].id).len(), 2);
        });
    }

    #[gpui::test]
    fn first_frame_voice_photo_is_visible_before_and_after_transcription(cx: &mut TestAppContext) {
        use crate::voice_stream::Recording;
        let (view, cx) = mount(cx);
        for (queued, photo) in [(false, png(120)), (true, png(140))] {
            let tile = selector("image-placeholder", photo.id);
            view.update(cx, |app, cx| {
                app.animate_stream_in_tests = true;
                app.stream_test_now = Some(std::time::Instant::now());
                direct(&mut app.session);
                app.session.apply_intent(LocalIntent::UserSentMessage("Earlier message.\n".repeat(70)));
                app.session.is_processing = queued;
                app.stream_motion.reset();
                app.attach.thumbs.0.borrow_mut().insert(photo.id, Thumb::Loading);
                app.attach.pending.push(photo.clone());
                app.prepare_voice_draft(true, cx);
                app.voice.recording = Some(Recording::test_delayed(
                    std::time::Duration::ZERO, Ok("Describe this photo. ".repeat(12)),
                ));
                cx.notify();
            });
            draw(cx);
            assert!(cx.debug_bounds("attachment-0").is_some());
            view.update(cx, |app, cx| app.finish_overscroll_voice(cx));
            draw(cx); // No executor drain, network response or animation tick before this draw.
            visible_prompt_tile(&view, cx, tile);
            assert!(cx.debug_bounds("activity-uploading").is_none());
            view.read_with(cx, |app, _| assert!(app.voice.sending()));
            cx.run_until_parked();
            draw(cx);
            visible_prompt_tile(&view, cx, tile);
            assert_eq!(cx.debug_bounds("activity-uploading").is_some(), !queued);
            view.read_with(cx, |app, _| {
                assert!(!app.voice.sending());
                assert_eq!(app.stream_motion.shift(), px(0.), "the final caption must not hide the gallery");
                let entry = app.session.transcript.last().unwrap();
                assert_eq!(entry.is_queued, queued);
                assert_eq!(app.session.images_for(entry.id), std::slice::from_ref(&photo));
            });
        }
    }

    fn setup<'a>(
        cx: &'a mut TestAppContext,
        history: &str,
    ) -> (Entity<MobileApp>, &'a mut VisualTestContext, SessionImage) {
        let (view, cx) = mount(cx);
        let image = png(480);
        let (media_type, data) = image.wire();
        view.update(cx, |app, cx| {
            app.session.apply_synced_messages(
                serde_json::from_value(serde_json::json!([
                    {"seq": 1, "role": "user", "text": history},
                    {"seq": 2, "role": "assistant", "text": "Image caption", "images": [
                        {"media_type": media_type, "data": data}]}
                ]))
                .unwrap(),
            );
            cx.notify();
        });
        draw(cx);
        cx.run_until_parked();
        draw(cx);
        (view, cx, image)
    }

    fn touch(cx: &mut VisualTestContext, id: u64, phase: TouchPhase, position: Point<Pixels>) {
        cx.update(|window, cx| {
            window.dispatch_event(
                gpui::PlatformInput::Touch(gpui::TouchEvent {
                    id: gpui::TouchId(id),
                    phase,
                    position,
                    predicted_position: None,
                    force: None,
                }),
                cx,
            );
            window.draw(cx).clear(cx);
        });
    }

    fn spread(cx: &mut VisualTestContext, center: Point<Pixels>, radius: f32) {
        let d = point(px(radius), px(0.));
        touch(cx, 12, TouchPhase::Started, center - d);
        touch(cx, 13, TouchPhase::Started, center + d);
        touch(cx, 12, TouchPhase::Moved, center - d * 2.);
        touch(cx, 13, TouchPhase::Moved, center + d * 2.);
        touch(cx, 13, TouchPhase::Ended, center + d * 2.);
        touch(cx, 12, TouchPhase::Ended, center - d * 2.);
    }

    #[gpui::test]
    fn fitted_reply_uses_detail_before_zoom_and_after_returning_to_fit(cx: &mut TestAppContext) {
        let (view, cx, image) = setup(cx, "Draw a preview");
        let open = selector("open-photo", image.id);
        let detail = Box::leak(format!("photo-source-{}-480x240", image.id).into_boxed_str());
        let fit = cx.debug_bounds(open).unwrap();
        cx.run_until_parked();
        draw(cx);
        assert_eq!(cx.debug_bounds(detail), Some(fit), "no tap required");
        for _ in 0..2 {
            tap(cx, open);
            draw(cx);
            assert_eq!(cx.debug_bounds(detail), Some(fit), "reuse detail across zoom and fit");
        }
        assert_eq!(cx.debug_bounds(selector("inline-bitmap", image.id)), Some(fit));
        view.read_with(cx, |app, _| {
            let thumbs = app.attach.thumbs.0.borrow();
            let Thumb::Ready(bitmap) = &thumbs[&image.id] else { panic!("missing thumbnail") };
            assert_eq!(bitmap.size(0).width.0, THUMB_PX as i32);
        });
    }

    #[gpui::test]
    fn map_keeps_thumbnails_until_the_chat_is_opened(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1., true, false);
        let (view, cx) = mount(cx);
        let image = png(480);
        let (media_type, data) = image.wire();
        view.update(cx, |app, cx| {
            app.session.apply_synced_messages(serde_json::from_value(serde_json::json!([
                {"seq":1,"role":"assistant","text":"","images":[{"media_type":media_type,"data":data}]}
            ])).unwrap());
            app.new_tab(cx);
            app.show_session_map(cx);
        });
        let small = Box::leak(format!("photo-source-{}-384x192", image.id).into_boxed_str());
        let sharp = Box::leak(format!("photo-source-{}-480x240", image.id).into_boxed_str());
        for _ in 0..3 {
            draw(cx);
            cx.run_until_parked();
        }
        assert!(cx.debug_bounds(small).is_some());
        assert!(cx.debug_bounds(sharp).is_none());
        tap(cx, "map-tab-0");
        draw(cx);
        cx.run_until_parked();
        draw(cx);
        assert!(cx.debug_bounds(sharp).is_some());
    }

    #[gpui::test]
    fn inline_photo_pinch_anchors_in_place_and_keeps_map_ownership(cx: &mut TestAppContext) {
        let (view, cx, image) = setup(cx, "Draw a preview");
        let bitmap = selector("inline-bitmap", image.id);
        let open = selector("open-photo", image.id);
        let fit = cx.debug_bounds(open).unwrap();
        spread(cx, fit.center() + point(px(20.), px(0.)), 30.);
        cx.run_until_parked();
        draw(cx);
        let zoomed = cx.debug_bounds(bitmap).unwrap();
        assert_eq!(
            fit,
            cx.debug_bounds(open).unwrap(),
            "the row must not reflow"
        );
        assert_eq!(zoomed.size.width, fit.size.width * 2.);
        assert_eq!(zoomed.center().x, fit.center().x - px(20.));
        view.read_with(cx, |app, _| {
            assert!(!app.map.visible());
        });
        let outside = point(fit.right() + px(3.), fit.center().y);
        let pinch = |cx: &mut VisualTestContext, phase, position, delta| {
            cx.simulate_event(gpui::PinchEvent {
                phase,
                position,
                delta,
                modifiers: Default::default(),
            });
            draw(cx);
        };
        // Leaving the image mid-pinch must not engage the map. A later pinch
        // originating in the margin must stay with the map over the image.
        pinch(cx, TouchPhase::Started, fit.center(), 0.);
        pinch(cx, TouchPhase::Moved, fit.center(), 10.);
        pinch(cx, TouchPhase::Moved, fit.center(), f32::NAN);
        assert_eq!(
            cx.debug_bounds(bitmap).unwrap().size.width,
            fit.size.width * 4.
        );
        pinch(cx, TouchPhase::Moved, outside, -0.9);
        pinch(cx, TouchPhase::Cancelled, outside, 0.);
        assert_eq!(cx.debug_bounds(bitmap).unwrap(), fit);
        view.read_with(cx, |app, _| assert!(!app.map.visible()));
        pinch(cx, TouchPhase::Started, outside, 0.);
        pinch(cx, TouchPhase::Moved, fit.center(), -0.7);
        pinch(cx, TouchPhase::Ended, fit.center(), 0.);
        view.read_with(cx, |app, _| {
            assert!(app.map.open());
        });
    }

    #[gpui::test]
    fn inline_photo_pan_clamps_and_fit_restores_chat_scroll(cx: &mut TestAppContext) {
        let (view, cx, image) = setup(cx, &"Earlier line\n".repeat(80));
        let zoom = selector("open-photo", image.id);
        let bitmap = selector("inline-bitmap", image.id);
        let fit = cx.debug_bounds(bitmap).unwrap();
        let scroll = view.read_with(cx, |app, _| app.transcript_scroll.clone());
        let before = scroll.offset();
        assert!(before.y < px(-100.));
        tap(cx, zoom);
        draw(cx);
        assert_eq!(
            cx.debug_bounds(bitmap).unwrap().size.width,
            fit.size.width * 2.
        );
        let at = fit.center();
        touch(cx, 14, TouchPhase::Started, at);
        touch(cx, 14, TouchPhase::Moved, at + point(px(220.), px(0.)));
        touch(cx, 14, TouchPhase::Cancelled, at);
        touch(cx, 15, TouchPhase::Started, at);
        touch(cx, 15, TouchPhase::Moved, at + point(px(0.), px(70.)));
        touch(cx, 15, TouchPhase::Cancelled, at);
        let panned = cx.debug_bounds(bitmap).unwrap();
        assert_eq!(panned.left(), fit.left(), "stop at the actual image edge");
        assert!(panned.center().y > fit.center().y, "pan the enlarged bitmap, not chat");
        assert!(panned.top() <= fit.top());
        assert_eq!(scroll.offset(), before);
        view.read_with(cx, |app, _| {
            assert!(!app.swipe.active && !app.drawer_open);
        });
        tap(cx, zoom);
        draw(cx);
        assert_eq!(cx.debug_bounds(bitmap).unwrap(), fit);
        touch(cx, 16, TouchPhase::Started, at);
        touch(cx, 16, TouchPhase::Moved, at + point(px(0.), px(70.)));
        touch(cx, 16, TouchPhase::Cancelled, at);
        assert!(
            scroll.offset().y > before.y,
            "a normal swipe over a fitted image scrolls chat"
        );
    }

    #[gpui::test]
    fn prompt_photo_caption_docks_on_one_line_and_copies_in_full(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1., true, false);
        let (view, cx) = mount(cx);
        let caption = "Which trail is this? I would like to walk there tomorrow if possible.";
        let image = png(32);
        let open = selector("open-photo", image.id);
        view.update(cx, |app, cx| {
            app.session.apply_synced_messages(serde_json::from_value(serde_json::json!([
                {"seq":1,"role":"user","text":caption},
                {"seq":2,"role":"assistant","text":"Long answer.\n\n".repeat(90)}
            ])).unwrap());
            app.session.images.insert(1, vec![image]);
            cx.notify();
        });
        draw(cx);
        cx.run_until_parked();
        draw(cx);
        let pin = cx.debug_bounds("pinned-body-1").unwrap();
        assert_eq!(pin.size.height, px(21.));
        tap(cx, "pinned-prompt-1-1");
        draw(cx);
        let body = cx.debug_bounds("prompt-body-1").unwrap();
        let photo = cx.debug_bounds(open).unwrap();
        assert_eq!(photo.size, size(px(96.), px(48.)));
        assert_eq!(body.top(), photo.bottom() + px(4.));
        assert_eq!(body.left(), pin.left());
        assert_eq!(body.size, pin.size);
        let position = body.center();
        cx.simulate_event(gpui::LongPressEvent {
            phase: TouchPhase::Started,
            start_position: position,
            position,
        });
        tap(cx, "msg-select");
        tap(cx, "selection-copy");
        cx.update(|_, cx| {
            let copied = cx.read_from_clipboard().and_then(|item| item.text());
            assert_eq!(copied.as_deref(), Some(caption));
        });
        tap(cx, "selection-done");

        for (text, attached) in [
            ("First line\nSecond line".to_owned(), true),
            (caption.repeat(3), true),
            (caption.to_owned(), false),
        ] {
            view.update(cx, |app, cx| {
                app.session.transcript[0].text = text;
                if !attached {
                    app.session.images.clear();
                }
                cx.notify();
            });
            draw(cx);
            assert!(cx.debug_bounds("prompt-body-1").unwrap().size.height >= px(42.));
        }
    }

    #[gpui::test]
    fn prompt_gallery_rewraps_and_moves_the_dock_when_thumbnails_decode(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1., true, false);
        let (view, cx) = mount(cx);
        cx.simulate_resize(size(px(320.), px(568.)));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(12, 24)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let portrait = SessionImage::new("image/png", bytes.into_inner());
        let images = vec![png(16), portrait, png(20)];
        view.update(cx, |app, cx| {
            app.device = Some((320., 568.));
            app.session.apply_synced_messages(serde_json::from_value(serde_json::json!([
                {"seq":1,"role":"user","text":"Compare these photos"},
                {"seq":2,"role":"assistant","text":"Long answer.\n\n".repeat(90)}
            ])).unwrap());
            app.session.images.insert(1, images.clone());
            // Hold the loading state so the change occurs at a known scroll offset.
            for image in &images {
                app.attach.thumbs.0.borrow_mut().insert(image.id, Thumb::Loading);
            }
            cx.notify();
        });
        tap(cx, "pinned-prompt-1-1");
        draw(cx);
        let gallery_height = |cx: &mut VisualTestContext| {
            cx.debug_bounds("prompt-body-1").unwrap().top()
                - cx.debug_bounds("entry-1").unwrap().top() - px(4.)
        };
        assert_eq!(gallery_height(cx), px(200.));
        view.update(cx, |app, cx| {
            app.transcript_scroll.set_offset(point(px(0.), px(-150.)));
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("pinned-prompt-1-1").is_none());
        view.update(cx, |app, cx| {
            app.attach.thumbs.0.borrow_mut().clear();
            cx.notify();
        });
        draw(cx);
        cx.run_until_parked();
        draw(cx);
        tap(cx, "pinned-prompt-1-1");
        draw(cx);
        assert_eq!(gallery_height(cx), px(100.));
        let [left, middle, right] = [0usize, 1, 2].map(|i| {
            cx.debug_bounds(selector("open-photo", images[i].id)).unwrap()
        });
        assert_eq!(middle.size, size(px(48.), px(96.)));
        assert_eq!(left.bottom(), middle.bottom());
        assert_eq!(middle.bottom(), right.bottom());
        assert_eq!(left.right() + px(PHOTO_GAP), middle.left());
        assert_eq!(middle.right() + px(PHOTO_GAP), right.left());
    }

    #[gpui::test]
    fn pinned_prompt_docks_after_live_photo_rows(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1., true, false);
        let (view, cx) = mount(cx);
        cx.simulate_resize(gpui::size(px(320.), px(568.)));
        let last = png(24);
        let open = selector("open-photo", last.id);
        let bitmap = selector("inline-bitmap", last.id);
        view.update(cx, |app, cx| {
            app.device = Some((320., 568.));
            app.session.apply_synced_messages(serde_json::from_value(serde_json::json!([
                {"seq":1,"role":"user","text":"Look at these\n  second\nthird"},
                {"seq":2,"role":"assistant","text":"Long answer.\n\n".repeat(90)}
            ])).unwrap());
            app.session.images.insert(1, vec![png(16), png(20), last]);
            cx.notify();
        });
        draw(cx);
        cx.run_until_parked();
        draw(cx);
        let compact = cx.debug_bounds("prompt-preview-1").unwrap();
        let badge = cx.debug_bounds("pinned-badge-1").unwrap();
        tap(cx, "pinned-prompt-1-1");
        draw(cx);
        let handle = view.read_with(cx, |app, _| app.transcript_scroll.clone());
        let first = cx.debug_bounds("entry-1").unwrap();
        let inline = cx.debug_bounds("prompt-body-1").unwrap();
        assert_eq!(inline.top(), cx.debug_bounds(open).unwrap().bottom() + px(4.));
        let contact = inline.top() - badge.top();
        let scroll = |cx: &mut VisualTestContext, offset: Pixels| {
            view.update(cx, |_, cx| {
                handle.set_offset(point(px(0.), -offset));
                cx.notify();
            });
            draw(cx);
        };
        scroll(cx, contact - px(60.));
        assert!(cx.debug_bounds("pinned-prompt-1-1").is_none());
        tap(cx, open);
        draw(cx);
        assert_eq!(cx.debug_bounds(bitmap).unwrap().size.width, px(PROMPT_PHOTO * 2.));
        tap(cx, open);
        draw(cx);
        scroll(cx, contact);
        assert_eq!(cx.debug_bounds("prompt-badge-1").unwrap(), badge);
        assert!(cx.debug_bounds("pinned-prompt-1-1").is_none());
        scroll(cx, contact + px(1.));
        let face = cx.debug_bounds("prompt-preview-1").unwrap();
        assert_eq!(face.size.width, compact.size.width);
        assert_eq!(face.bottom(), cx.debug_bounds("entry-1").unwrap().bottom());
        assert_eq!(cx.debug_bounds("pinned-badge-1").unwrap(), badge);
        tap(cx, "pinned-prompt-1-1");
        draw(cx);
        assert_eq!(cx.debug_bounds("entry-1").unwrap(), first);
    }

    fn swipe_photo(cx: &mut VisualTestContext, id: u64, distance: f32, end: TouchPhase) {
        let at = cx.debug_bounds(selector("open-photo", id)).unwrap().center();
        let to = at + point(px(distance), px(1.));
        touch_at(cx, 19, TouchPhase::Started, at);
        touch_at(cx, 19, TouchPhase::Moved, to);
        assert!(cx.debug_bounds("photo-reply-swipe").is_some());
        touch_at(cx, 19, end, to);
        assert!(cx.debug_bounds("photo-reply-swipe").is_none());
    }

    #[gpui::test]
    fn swipe_replies_to_the_exact_photo_not_the_whole_message(cx: &mut TestAppContext) {
        let (view, cx, generated) = setup(cx, "Two options");
        let (first, second) = (png(64), png(80));
        view.update(cx, |app, cx| {
            app.session.phase = ConnectionPhase::Connected;
            app.session.session_id = Some("photos".into());
            app.session.attach_images_to_last_prompt(vec![first.clone(), second.clone()]);
            app.composer.update(cx, |input, cx| input.set_text("Crop this one", cx));
            cx.notify();
        });
        draw(cx);
        cx.run_until_parked();
        draw(cx);
        let (_, feedback) = haptics::capture(|| swipe_photo(cx, second.id, 76., TouchPhase::Ended));
        assert_eq!(feedback, [Haptic::Selection]);
        assert!(cx.debug_bounds("image-reply").is_some());
        view.read_with(cx, |app, cx| {
            assert_eq!(app.composer.read(cx).text(), "Crop this one");
            assert_eq!(app.attach.pending.len(), 1);
            assert!(app.attach.pending[0].is_reply);
            assert_eq!(app.attach.pending[0].wire(), second.wire());
            assert!(!app.swipe_engaged() && !app.drawer_open);
            assert_eq!(app.debug_share_probe.submitted_count, 0);
        });
        swipe_photo(cx, generated.id, 84., TouchPhase::Ended);
        view.read_with(cx, |app, _| {
            assert_eq!(app.attach.pending.len(), 1);
            assert_eq!(app.attach.pending[0].wire(), generated.wire());
        });
        tap(cx, "attachment-0");
        draw(cx);
        assert!(cx.debug_bounds("image-reply").is_none());
        swipe_photo(cx, second.id, 88., TouchPhase::Ended);
        tap(cx, "send");
        view.read_with(cx, |app, _| {
            let prompt = app.session.transcript.last().unwrap();
            assert_eq!(prompt.text, "Crop this one");
            let images = app.session.images_for(prompt.id);
            assert_eq!(images.len(), 1);
            assert_eq!(images[0].wire(), second.wire());
            assert!(app.attach.pending.is_empty());
            assert_eq!(app.debug_share_probe.submitted_count, 1);
        });
    }

    #[gpui::test]
    fn photo_reply_requires_a_real_lift_and_preserves_other_draft_items(cx: &mut TestAppContext) {
        let (view, cx, image) = setup(cx, "Draw");
        let file = SessionImage::file("notes.txt", vec![1]);
        view.update(cx, |app, cx| {
            app.attach.pending.push(file.clone());
            cx.notify();
        });
        draw(cx);
        swipe_photo(cx, image.id, 32., TouchPhase::Ended);
        swipe_photo(cx, image.id, 100., TouchPhase::Cancelled);
        let at = cx.debug_bounds(selector("open-photo", image.id)).unwrap().center();
        touch_at(cx, 8, TouchPhase::Started, at);
        touch_at(cx, 8, TouchPhase::Moved, at + point(px(98.), px(0.)));
        touch_at(cx, 8, TouchPhase::Ended, at + point(px(12.), px(0.)));
        view.read_with(cx, |app, _| assert_eq!(app.attach.pending, [file.clone()]));
        swipe_photo(cx, image.id, 88., TouchPhase::Ended);
        view.update(cx, |app, cx| {
            assert_eq!(app.attach.pending[0].wire(), image.wire());
            assert_eq!(app.attach.pending[1..], [file.clone()]);
            let tab = app.active_tab;
            app.new_tab(cx);
            assert!(app.attach.pending.is_empty());
            app.focus_tab(tab, cx);
            assert!(app.attach.pending[0].is_reply);
            assert_eq!(app.attach.pending[1..], [file]);
        });
    }

    #[gpui::test]
    fn swipe_photo_does_not_discard_a_full_draft_or_an_existing_reply(cx: &mut TestAppContext) {
        let (view, cx, image) = setup(cx, "Draw");
        let files = (0..MAX_ATTACHMENTS)
            .map(|i| SessionImage::file(&format!("{i}.txt"), vec![i as u8]))
            .collect::<Vec<_>>();
        view.update(cx, |app, cx| {
            app.attach.pending = files.clone();
            cx.notify();
        });
        draw(cx);
        swipe_photo(cx, image.id, 70., TouchPhase::Ended);
        view.update(cx, |app, cx| {
            assert_eq!(app.attach.pending, files);
            app.attach.pending.pop();
            cx.notify();
        });
        draw(cx);
        swipe_photo(cx, image.id, 70., TouchPhase::Ended);
        view.update(cx, |app, _| {
            let mut invalid = SessionImage::new("image/png", vec![]);
            invalid.is_reply = true;
            assert!(!app.add_attachment_to_tab(app.active_tab, false, invalid));
            assert!(app.attach.pending[0].is_reply);
            assert_eq!(app.attach.pending[0].id, image.id);
            assert_eq!(app.attach.pending[1..], files[..MAX_ATTACHMENTS - 1]);
        });
    }

    #[gpui::test]
    fn photo_taps_zoom_without_adding_to_draft(cx: &mut TestAppContext) {
        let (view, cx, generated) = setup(cx, "Draw a preview");
        let sent = png(32);
        let sent_id = sent.id;
        view.update(cx, |app, cx| {
            app.composer.update(cx, |input, cx| input.set_text("Keep this draft", cx));
            app.session.attach_images_to_last_prompt(vec![sent]);
            cx.notify();
        });
        draw(cx);
        cx.run_until_parked();
        draw(cx);
        for id in [generated.id, sent_id] {
            let open = selector("open-photo", id);
            let bitmap = selector("inline-bitmap", id);
            assert!(cx.debug_bounds(selector("reuse-photo", id)).is_none());
            let before = cx.debug_bounds(bitmap).unwrap();
            tap(cx, open);
            draw(cx);
            assert_eq!(cx.debug_bounds(bitmap).unwrap().size.width, before.size.width * 2.);
            tap(cx, open);
            draw(cx);
            assert_eq!(cx.debug_bounds(bitmap), Some(before));
        }
        view.read_with(cx, |app, cx| {
            assert!(app.attach.pending.is_empty());
            assert_eq!(app.composer.read(cx).text(), "Keep this draft");
        });
    }

    #[gpui::test]
    fn tray_video_hold_survives_a_competing_draft_photo_tap(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        let draft = png(160);
        let open = selector("open-photo", draft.id);
        view.update(cx, |app, cx| app.paste_photo(draft.clone(), cx));
        draw(cx);
        cx.run_until_parked();
        let (request, at) = press_tray_preview(&view, cx, 501);
        tap(cx, open);
        // Capture can suppress the tap itself. Also exercise the callback
        // from an already hit-tested chip, as with the video player action.
        cx.update(|window, cx| {
            view.update(cx, |app, cx| {
                assert!(app.attach.holding_video());
                app.open_draft_photo(app.active_tab, draft.id, window, cx);
            });
        });
        view.read_with(cx, |app, _| {
            assert!(app.attach.holding_video(), "a photo tap must not cancel the recording");
            assert!(app.attach.viewer.is_none());
        });
        touch_at(cx, 7, Ended, at);
        view.update(cx, |app, cx| {
            app.on_media(request, Event::Attachment(video()), cx);
            app.on_media(request, Event::Done, cx);
            assert_eq!(app.attach.pending, [draft, video()]);
            assert!(app.session.transcript.is_empty());
        });
        tap(cx, open);
        draw(cx);
        assert!(cx.debug_bounds("draft-viewer-close").is_some());
    }

    #[gpui::test]
    fn draft_tap_opens_a_full_detail_viewer_without_changing_the_draft(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        let draft = png(960);
        let id = draft.id;
        let open = selector("open-photo", id);
        let bitmap = selector("inline-bitmap", id);
        view.update(cx, |app, cx| {
            app.composer
                .update(cx, |input, cx| input.set_text("Keep this caption", cx));
            app.paste_photo(draft.clone(), cx);
        });
        draw(cx);
        cx.run_until_parked();
        draw(cx);
        let chip = cx.debug_bounds(open).unwrap();
        assert_eq!(chip.size.width, px(DRAFT_PHOTO));
        tap(cx, open);
        draw(cx);
        cx.run_until_parked();
        draw(cx);
        let close = cx
            .debug_bounds("draft-viewer-close")
            .expect("the tap must leave the 56pt tile");
        let fit = cx.debug_bounds(open).unwrap();
        assert!(fit.size.width >= px(386.) && fit.size.height >= px(755.));
        assert!(close.size.width >= px(44.) && close.size.height >= px(44.));
        assert!(close.bottom() <= fit.top());
        assert_eq!(cx.debug_bounds(bitmap), Some(fit));
        assert_eq!(
            cx.debug_bounds(Box::leak(
                format!("photo-source-{id}-960x480").into_boxed_str()
            )),
            Some(fit)
        );
        assert!(
            cx.debug_bounds("attachment-0").is_none(),
            "the tray must not receive touches"
        );
        spread(cx, fit.center(), 30.);
        draw(cx);
        assert_eq!(
            cx.debug_bounds(bitmap).unwrap().size.width,
            fit.size.width * 2.
        );
        tap(cx, open);
        draw(cx);
        assert_eq!(cx.debug_bounds(bitmap), Some(fit));
        tap(cx, open);
        draw(cx);
        tap(cx, "draft-viewer-close");
        draw(cx);
        assert_eq!(cx.debug_bounds(open), Some(chip));
        tap(cx, open);
        draw(cx);
        assert_eq!(cx.debug_bounds(bitmap), Some(fit), "reopen at fit");
        view.read_with(cx, |app, cx| {
            assert!(!app.map.visible());
            assert_eq!(app.composer.read(cx).text(), "Keep this caption");
            assert_eq!(app.attach.pending, [draft]);
            assert!(app.session.transcript.is_empty());
        });
        tap(cx, "draft-viewer-close");
        tap(cx, "attachment-0");
        view.read_with(cx, |app, _| assert!(app.attach.pending.is_empty()));
    }

    #[gpui::test]
    fn draft_preview_uses_the_tapped_portrait_and_closes_on_back_or_tab_change(
        cx: &mut TestAppContext,
    ) {
        let _settings = crate::system::settings_fixture(1., true, false);
        let (view, cx) = mount(cx);
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(640, 1440)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let portrait = SessionImage::new("image/png", bytes.into_inner());
        let id = portrait.id;
        let open = selector("open-photo", id);
        let bitmap = selector("inline-bitmap", id);
        view.update(cx, |app, cx| {
            app.safe.top = 59.;
            app.safe.bottom = 34.;
            app.paste_photo(png(220), cx);
            app.paste_photo(portrait.clone(), cx);
        });
        draw(cx);
        cx.run_until_parked();
        tap(cx, "composer-input");
        tap(cx, open);
        draw(cx);
        cx.run_until_parked();
        draw(cx);
        let fit = cx.debug_bounds(open).unwrap();
        assert!(fit.size.height > px(700.) && fit.bottom() <= px(810.));
        assert_eq!(
            cx.debug_bounds(Box::leak(
                format!("photo-source-{id}-640x1440").into_boxed_str()
            )),
            Some(fit)
        );
        tap(cx, open);
        draw(cx);
        let at = fit.center();
        touch(cx, 14, TouchPhase::Started, at);
        touch(cx, 14, TouchPhase::Moved, at + point(px(0.), px(130.)));
        touch(cx, 14, TouchPhase::Cancelled, at);
        assert!(cx.debug_bounds(bitmap).unwrap().center().y > at.y);
        cx.update(|window, cx| {
            view.update(cx, |app, cx| {
                assert!(!app.drawer_open && !app.map.visible() && !app.swipe.active);
                assert!(!app.composer.read(cx).is_focused(window));
                assert!(app.system_back(window, cx));
            })
        });
        draw(cx);
        assert!(cx.debug_bounds("draft-viewer-close").is_none());
        tap(cx, open);
        draw(cx);
        assert!(cx.debug_bounds("draft-viewer-close").is_some());
        view.update(cx, |app, cx| app.new_tab(cx));
        draw(cx);
        assert!(cx.debug_bounds("draft-viewer-close").is_none());
        assert!(cx.debug_bounds(open).is_none());
        view.update(cx, |app, cx| app.focus_tab(0, cx));
        draw(cx);
        assert!(cx.debug_bounds("draft-viewer-close").is_none());
        view.read_with(cx, |app, _| assert_eq!(app.attach.pending[1], portrait));
    }

    #[gpui::test]
    fn draft_pinch_preserves_tap_to_fit_and_remove(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        let draft = png(480);
        let id = draft.id;
        view.update(cx, |app, cx| app.paste_photo(draft, cx));
        draw(cx);
        cx.run_until_parked();
        draw(cx);
        let open = selector("open-photo", id);
        let bitmap = selector("inline-bitmap", id);
        let fit = cx.debug_bounds(open).unwrap();
        assert!(cx.debug_bounds(selector("reuse-photo", id)).is_none());
        spread(cx, fit.center(), 10.);
        cx.run_until_parked();
        draw(cx);
        let small = Box::leak(format!("photo-source-{id}-384x192").into_boxed_str());
        assert_eq!(cx.debug_bounds(small), Some(fit));
        assert_eq!(
            cx.debug_bounds(bitmap).unwrap().size.width,
            fit.size.width * 2.
        );
        view.read_with(cx, |app, _| {
            assert!(!app.map.visible())
        });
        tap(cx, open);
        draw(cx);
        assert_eq!(cx.debug_bounds(bitmap), Some(fit));
        tap(cx, "attachment-0");
        view.read_with(cx, |app, _| assert!(app.attach.pending.is_empty()));
    }

    #[gpui::test]
    fn assistant_caption_hugs_the_bitmap_without_clipping_the_full_reply(cx: &mut TestAppContext) {
        let (view, cx, image) = setup(cx, "Make a poster");
        let open = selector("open-photo", image.id);
        let caption = "**Lake at sunset** with a lone sailboat framed by pines on the west shore.";
        for (width, scale) in [(320., 1.), (390., 1.6), (430., 2.), (320., 3.1)] {
            let _settings = crate::system::settings_fixture(scale, true, false);
            view.update(cx, |app, cx| {
                app.device = Some((width, 1000.));
                app.session.transcript[1].text = caption.into();
                cx.notify();
            });
            cx.simulate_resize(size(px(width), px(1000.)));
            draw(cx);
            let photo = cx.debug_bounds(open).unwrap();
            let label = cx.debug_bounds("image-caption-0").expect("compact photo label");
            let row = cx.debug_bounds("entry-2").unwrap();
            assert_eq!(photo.top(), row.top());
            assert_eq!(label.top(), photo.bottom() + px(4.));
            assert_eq!(label.bottom(), row.bottom());
            assert!((label.size.height - crate::system::fs(18.)).abs() <= px(1.));
            assert_eq!(label.size.width, photo.size.width);
            view.read_with(cx, |app, _| {
                assert_eq!(app.transcript_scroll.max_offset().x, px(0.));
                assert_eq!(app.session.transcript[1].text, caption);
            });
            // Neither a multi-block answer nor a long paragraph is a caption.
            for answer in ["## Notes\n\n- Bring water.\n- Stop by the pier.".into(), caption.repeat(3)] {
                view.update(cx, |app, cx| {
                    app.session.transcript[1].text = answer;
                    cx.notify();
                });
                draw(cx);
                assert!(cx.debug_bounds("image-caption-0").is_none());
                assert!(cx.debug_bounds("entry-2").unwrap().size.height > row.size.height);
            }
        }
    }

    #[gpui::test]
    fn markdown_figures_pair_bytes_in_order_and_never_drop_extra_media(cx: &mut TestAppContext) {
        let (view, cx, first) = setup(cx, "Two pictures");
        let second = png(24);
        let a = selector("open-photo", first.id);
        let b = selector("open-photo", second.id);
        view.update(cx, |app, cx| {
            app.session.images.insert(2, vec![first.clone(), second]);
            app.session.transcript[1].text = format!(
                "![Photo one](a.jpg)\n![{}](b.jpg)\n\nKeep **both**.\n\n- Item", "🌊 Water ".repeat(50)
            );
            cx.notify();
        });
        draw(cx);
        cx.run_until_parked();
        draw(cx);
        let first_photo = cx.debug_bounds(a).unwrap();
        let first_label = cx.debug_bounds("image-caption-0").unwrap();
        let second_photo = cx.debug_bounds(b).unwrap();
        let second_label = cx.debug_bounds("image-caption-1").unwrap();
        assert_eq!(first_label.top(), first_photo.bottom() + px(4.));
        assert!(first_label.bottom() < second_photo.top());
        assert_eq!(second_label.top(), second_photo.bottom() + px(4.));
        assert_eq!(second_label.size.height, px(18.));
        assert!(cx.debug_bounds("entry-2").unwrap().bottom() >= second_label.bottom() + px(42.));
        tap(cx, b);
        draw(cx);
        assert_eq!(cx.debug_bounds("image-caption-1"), Some(second_label));
        assert_eq!(cx.debug_bounds(selector("inline-bitmap", first.id)), Some(first_photo));
        view.update(cx, |app, cx| {
            app.session.transcript[1].text = "![](a.jpg)".into();
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("image-caption-0").is_none(), "no empty caption row");
        assert_eq!(cx.debug_bounds(a).unwrap().bottom() + px(4.), cx.debug_bounds(b).unwrap().top());
    }

    #[gpui::test]
    fn generated_caption_spacing_survives_windowing_and_does_not_follow_a_read(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1., true, false);
        let (view, cx) = mount(cx);
        let photo = png(36);
        let open = selector("open-photo", photo.id);
        let (mime, data) = photo.wire();
        let history = |tool: &str| vec![
            serde_json::json!({"seq":1,"role":"assistant","text":"","tool_calls":[{"id":"pic","name":tool,"input":null}]}),
            serde_json::json!({"seq":2,"role":"tool","text":"","tool_results":[{"tool_use_id":"pic","content":"ok"}],
                "images":[{"media_type":mime,"data":data}]}),
            serde_json::json!({"seq":3,"role":"assistant","text":"A mountain lake with a single sailboat crossing the horizon."}),
        ];
        for tool in ["image_generation", "read", "image_gen"] {
            view.update(cx, |app, cx| {
                app.session.apply_synced_messages(serde_json::from_value(history(tool).into()).unwrap());
                cx.notify();
            });
            draw(cx);
            cx.run_until_parked();
            draw(cx);
            let photo = cx.debug_bounds(open).unwrap();
            assert_eq!(cx.debug_bounds("tool-pic").unwrap().bottom() + px(6.), photo.top());
            if tool == "read" {
                assert!(cx.debug_bounds("image-caption-0").is_none());
                assert!(cx.debug_bounds("entry-3").unwrap().size.height > px(21.));
            } else {
                let label = cx.debug_bounds("image-caption-0").unwrap();
                assert_eq!(label.size.height, px(18.));
                assert_eq!(label.top(), photo.bottom() + px(4.));
            }
        }
        view.update(cx, |app, cx| {
            let mut rows = history("image_gen");
            rows.push(serde_json::json!({"seq":4,"role":"assistant","text":"Ordinary paragraph.\n\n".repeat(130)}));
            app.session.apply_synced_messages(serde_json::from_value(rows.into()).unwrap());
            app.follow = true;
            cx.notify();
        });
        draw(cx);
        // First draw measures the new rows, next render substitutes spacers.
        view.update(cx, |_, cx| cx.notify());
        draw(cx);
        assert!(cx.debug_bounds("entry-3").is_none(), "caption should be offscreen");
        let max = view.read_with(cx, |app, _| app.transcript_scroll.max_offset().y);
        let hidden = cx.debug_bounds("entry-4").unwrap();
        view.update(cx, |app, cx| { app.disable_transcript_windowing = true; cx.notify(); });
        draw(cx);
        assert!(cx.debug_bounds("entry-3").is_some());
        assert_eq!(cx.debug_bounds("entry-4"), Some(hidden));
        view.read_with(cx, |app, _| assert_eq!(app.transcript_scroll.max_offset().y, max));
    }

    #[gpui::test]
    fn inline_photo_does_not_claim_caption_selection(cx: &mut TestAppContext) {
        let (view, cx, image) = setup(cx, "Draw a preview");
        tap(cx, selector("open-photo", image.id));
        draw(cx);
        let photo = cx.debug_bounds(selector("open-photo", image.id)).unwrap();
        let position = point(photo.left() + px(25.), photo.bottom() + px(18.));
        cx.simulate_event(gpui::LongPressEvent {
            phase: TouchPhase::Started,
            start_position: position,
            position,
        });
        tap(cx, "msg-select");
        tap(cx, "selection-copy");
        cx.update(|_, cx| {
            assert_eq!(
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some("Image caption")
            );
        });
        tap(cx, "selection-done");
        view.read_with(cx, |app, _| {
            assert!(app.attach.pending.is_empty())
        });
    }
}
