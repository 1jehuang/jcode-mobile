use super::*;
use crate::app::navigation_coverage::{mount, tap};
use gpui::TestAppContext;
use jcode_mobile_core::ConnectionPhase;

fn photo() -> SessionImage {
    SessionImage::new("image/jpeg", vec![1, 2, 3])
}

fn video() -> SessionImage {
    SessionImage::new("video/mp4", b"\0\0\0\x18ftypisom\0\0\0\0isommp42".to_vec())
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
    for change in ["edit", "remove", "switch", "unchanged"] {
        tap(cx, "send");
        view.update(cx, |app, cx| {
            assert_eq!(app.session.phase, ConnectionPhase::Connecting);
            assert!(app.waking_draft.is_some());
            assert!(app.session.transcript.is_empty());
            assert_eq!(app.attach.pending, [video()]);
            match change {
                "edit" => app.composer.update(cx, |t, cx| t.set_text("edited", cx)),
                "remove" => app.attach.pending.clear(),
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
        app.on_media(request, Event::Attachment(video()), cx);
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

fn composer_edit_menu(cx: &mut gpui::VisualTestContext) {
    // First focus reserves space for the preview keyboard and moves the
    // composer. Dispatch the GPUI double-tap result at its settled position.
    // The portable recognizer uses wall time, so drawing this full app twice
    // between raw taps can exceed its interval on a loaded parallel runner.
    tap(cx, "composer-input");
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
    composer_edit_menu(cx);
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
    composer_edit_menu(cx);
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
        composer_edit_menu(cx);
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
        assert!(jcode_mobile_core::mobile_sync::validate_message_images(&app.attach.pending).is_ok());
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
    let selector = Box::leak(format!("assistant-image-{id}").into_boxed_str());
    let bounds = cx.debug_bounds(selector).expect("assistant inline image region");
    assert!(bounds.size.width >= px(240.) && bounds.size.height >= px(240.));
    cx.run_until_parked();
    view.read_with(cx, |app, _| {
        assert!(app.attach.thumbs.0.borrow().get(&id).is_some_and(|thumb| matches!(thumb, Thumb::Ready(_))),
            "generated PNG must decode into a render image, not stay a placeholder");
    });
    tap(cx, Box::leak(format!("open-photo-{id}").into_boxed_str()));
    cx.run_until_parked();
    crate::app::navigation_coverage::draw(cx);
    let fitted = cx.debug_bounds("viewer-bitmap").unwrap().size;
    assert_eq!(fitted, cx.debug_bounds("viewer-viewport").unwrap().size);
    assert!(fitted.height > px(0.));
    tap(cx, "viewer-zoom");
    crate::app::navigation_coverage::draw(cx);
    let enlarged = cx.debug_bounds("viewer-bitmap").unwrap().size;
    assert!(enlarged.width > fitted.width && enlarged.height > fitted.height);
    view.read_with(cx, |app, _| assert_eq!(app.attach.viewer.as_ref().unwrap().zoom, 2.0));
    tap(cx, "viewer-close");
    view.read_with(cx, |app, _| assert!(app.attach.viewer.is_none()));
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
