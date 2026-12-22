use super::*;
use jcode_mobile_core::SessionImage;

#[path = "synced_chat_photo_http_tests.rs"]
mod http_tests;

fn photo(byte: u8) -> SessionImage {
    SessionImage::new("image/jpeg", vec![byte])
}

fn release_voice(app: &mut MobileApp, auto_send: bool, cx: &mut Context<MobileApp>) {
    app.prepare_voice_draft(auto_send, cx);
    app.voice.recording = Some(crate::voice_stream::Recording::test_delayed(
        Duration::ZERO,
        Ok("spoken".into()),
    ));
    if auto_send {
        app.finish_overscroll_voice(cx);
        app.finish_overscroll_voice(cx);
    } else {
        app.toggle_voice(cx);
    }
}

#[gpui::test]
fn refused_voice_photo_stays_with_draft_instead_of_sending_text(cx: &mut gpui::TestAppContext) {
    cx.update(app::init);
    for case in ["dictate", "budget", "pending", "uncertain", "busy", "offline", "archived"] {
        let (view, cx) = cx.add_window_view(fixture_app);
        let original = if case == "budget" {
            SessionImage::new("image/jpeg", vec![1; 1024 * 1024 + 1])
        } else {
            photo(1)
        };
        view.update(cx, |app, cx| {
            app.account.as_mut().unwrap().api_base = "http://127.0.0.1:1/v1".into();
            app.open_local_chat(live(), None, cx);
            let tab = app.active_tab;
            app.apply_local_poll(tab, snapshot(true, false, "Existing"), None);
            app.attach.pending.push(original.clone());
            app.composer.update(cx, |input, cx| input.set_text("Typed", cx));
            app.offline = false;
            assert!(app.local_voice_ready());
            release_voice(app, case != "dictate", cx);
            match case {
                "pending" => app.synced.chats.get_mut(&tab).unwrap().pending = Some("earlier".into()),
                "uncertain" => app.synced.chats.get_mut(&tab).unwrap().uncertain = true,
                "busy" => app.apply_local_poll(tab, snapshot(true, true, "Working"), None),
                "offline" => app.offline = true,
                "archived" => app.apply_local_poll(tab, snapshot(false, false, "Archive"), None),
                _ => {}
            }
        });
        cx.run_until_parked();
        view.update(cx, |app, cx| {
            app.offline = true;
            assert_eq!(app.debug_share_probe.submitted_count, 0, "{case}");
            assert_eq!(app.composer.read(cx).text(), "Typed spoken", "{case}");
            assert_eq!(app.unreserved_attachments(), [original], "{case}");
            assert_eq!(app.voice.has_error(), case != "dictate", "{case}");
            assert!(!app.local_transfer_in_flight("local-chat"));
            if case == "budget" {
                assert!(app.session.error_banner.as_deref().unwrap().contains("1 MiB"));
            }
        });
    }
}

#[gpui::test]
fn failed_voice_submission_restores_only_on_explicit_review(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::tap;
    cx.update(app::init);
    for uncertain in [false, true] {
        let (view, cx) = cx.add_window_view(fixture_app);
        view.update(cx, |app, cx| {
            app.open_local_chat(live(), None, cx);
            let tab = app.active_tab;
            app.apply_local_poll(tab, snapshot(true, false, "Existing"), None);
            let account = app.account.clone().unwrap();
            let chat = app.synced.chats.get_mut(&tab).unwrap();
            chat.submitting = true;
            chat.submitted_voice = Some("spoken".into());
            chat.submitted_images = vec![photo(1)];
            app.paste_photo(photo(2), cx);
            app.composer.update(cx, |input, cx| input.set_text("next draft", cx));
            let result = if uncertain { Err("lost response".into()) } else { Ok(command("queued")) };
            app.complete_local_submission(tab, &account, app.auth_generation, "spoken", result, cx);
            if !uncertain {
                app.apply_local_command(tab, Some(Ok(command("failed"))));
            }
            assert_eq!(app.local_delivery_uncertain(&app.session), uncertain);
            app.review_local_voice(cx);
            assert_eq!(app.attach.pending, [photo(2)]);
            assert_eq!(app.composer.read(cx).text(), "next draft");
            app.attach.pending.clear();
            app.composer.update(cx, |input, cx| input.set_text("", cx));
            assert_eq!(app.local_voice_review_ready(cx), (!uncertain).then_some(true));
        });
        if uncertain {
            tap(cx, "local-delivery-checked");
        }
        tap(cx, "review-computer-message");
        view.read_with(cx, |app, cx| {
            assert_eq!(app.composer.read(cx).text(), "spoken");
            assert_eq!(app.attach.pending, [photo(1)]);
            assert_eq!(app.debug_share_probe.submitted_count, 0);
            assert!(app.synced.chats[&app.active_tab].voice_review.is_none());
        });
    }
}

#[gpui::test]
fn over_budget_synced_video_is_not_submitted_and_draft_is_preserved(cx: &mut gpui::TestAppContext) {
    cx.update(app::init);
    let (view, cx) = cx.add_window_view(fixture_app);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        app.apply_local_poll(app.active_tab, snapshot(true, false, "Existing"), None);
        let mut bytes = vec![0x1a, 0x45, 0xdf, 0xa3];
        bytes.resize(1024 * 1024, 0);
        let video = SessionImage::new("video/webm", bytes);
        app.attach.pending = vec![video.clone(), photo(1)];
        app.composer
            .update(cx, |input, cx| input.set_text("watch this", cx));
        app.offline = false;
        app.send_local_draft(cx);
        app.offline = true;
        assert!(
            app.session
                .error_banner
                .as_deref()
                .unwrap()
                .contains("1 MiB")
        );
        assert!(!app.synced.chats[&app.active_tab].submitting);
        assert_eq!(app.attach.pending, vec![video, photo(1)]);
        assert_eq!(app.composer.read(cx).text(), "watch this");
    });
}

#[gpui::test]
fn closed_uncertain_local_photo_is_restored_on_reopen(cx: &mut gpui::TestAppContext) {
    cx.update(app::init);
    let (view, cx) = cx.add_window_view(fixture_app);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        app.attach.pending.push(photo(1));
        let chat = app.synced.chats.get_mut(&tab).unwrap();
        chat.submitted_images = vec![photo(1)];
        chat.uncertain = true;
        app.close_tab(tab, cx);
        app.open_local_chat(live(), None, cx);
        assert_eq!(app.active_tab, tab);
        assert_eq!(app.attach.pending, vec![photo(1)]);
        assert!(app.local_delivery_uncertain(&app.session));
    });
}

#[gpui::test]
fn same_caption_video_edits_survive_local_submission(cx: &mut gpui::TestAppContext) {
    cx.update(app::init);
    let clip = |byte| SessionImage::new("video/webm", vec![0x1a, 0x45, 0xdf, 0xa3, byte]);
    let sent = clip(1);
    // Replace, append, re-pick identical bytes, or leave the original untouched.
    for (parked, status, draft, caption, remaining) in [
        (false, "queued", vec![clip(2)], "Watch", vec![clip(2)]),
        (true, "done", vec![sent.clone(), clip(2)], "Watch", vec![clip(2)]),
        (true, "running", vec![clip(1)], "Watch", vec![clip(1)]),
        (false, "done", vec![sent.clone()], "", vec![]),
    ] {
        let (view, cx) = cx.add_window_view(fixture_app);
        view.update(cx, |app, cx| {
            let other = app.active_tab;
            app.open_local_chat(live(), Some("Watch".into()), cx);
            let tab = app.active_tab;
            app.apply_local_poll(tab, snapshot(true, false, "Existing"), None);
            let account = app.account.clone().unwrap();
            let chat = app.synced.chats.get_mut(&tab).unwrap();
            chat.submitting = true;
            chat.submitted_images = vec![sent.clone()];
            app.attach.pending = draft;
            if parked {
                app.focus_tab(other, cx);
                app.composer.update(cx, |input, cx| input.set_text("Other tab", cx));
            }
            app.complete_local_submission(
                tab, &account, app.auth_generation, "Watch", Ok(command(status)), cx,
            );
            if status != "done" {
                assert!(app.synced.chats[&tab].pending.is_some());
                assert_eq!(app.apply_local_command(tab, Some(Ok(command("done")))), None);
            }
            if parked {
                assert_eq!(app.composer.read(cx).text(), "Other tab");
                let p = app.parked.iter().find(|p| p.id == tab).unwrap();
                assert_eq!(p.preview_composer.read(cx).text(), caption);
                app.focus_tab(tab, cx);
            }
            assert_eq!(app.composer.read(cx).text(), caption);
            assert_eq!(app.attach.pending, remaining);
            assert!(app.synced.chats[&tab].pending.is_none());
        });
    }
}

#[gpui::test]
fn photo_acknowledgement_preserves_new_attachments_and_parked_tabs(cx: &mut gpui::TestAppContext) {
    cx.update(app::init);
    let (view, cx) = cx.add_window_view(fixture_app);
    view.update(cx, |app, cx| {
        let cloud = app.active_tab;
        app.open_local_chat(live(), None, cx);
        let local = app.active_tab;
        app.apply_local_poll(local, snapshot(true, false, "Existing"), None);
        let account = app.account.clone().unwrap();
        let generation = app.auth_generation;
        app.attach.pending = vec![photo(1)];
        app.synced.chats.get_mut(&local).unwrap().submitted_images = app.attach.pending.clone();
        app.attach.pending.push(photo(2));
        app.complete_local_submission(local, &account, generation, "", Ok(command("queued")), cx);
        assert_eq!(app.attach.pending, vec![photo(1), photo(2)]);
        app.focus_tab(cloud, cx);
        app.attach.pending.push(photo(3));
        app.apply_local_poll(
            local,
            snapshot(true, false, "Done"),
            Some(Ok(command("done"))),
        );
        assert_eq!(app.attach.pending, vec![photo(3)]);
        app.focus_tab(local, cx);
        assert_eq!(app.attach.pending, vec![photo(2)]);
        app.synced.chats.get_mut(&local).unwrap().submitted_images = app.attach.pending.clone();
        app.complete_local_submission(
            local,
            &account,
            generation,
            "",
            Err("lost response".into()),
            cx,
        );
        assert_eq!(app.attach.pending, vec![photo(2)]);
        app.acknowledge_local_delivery(cx);
        app.complete_local_submission(
            local,
            &account,
            generation.wrapping_add(1),
            "",
            Ok(command("done")),
            cx,
        );
        assert_eq!(app.attach.pending, vec![photo(2)]);
        app.complete_local_submission(local, &account, generation, "", Ok(command("queued")), cx);
        app.apply_local_poll(
            local,
            snapshot(true, false, "Failed"),
            Some(Ok(command("failed"))),
        );
        assert_eq!(app.attach.pending, vec![photo(2)]);
    });
}
