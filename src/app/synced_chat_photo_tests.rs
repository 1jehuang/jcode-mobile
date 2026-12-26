use super::*;
use jcode_mobile_core::SessionImage;

#[path = "synced_chat_photo_http_tests.rs"]
mod http_tests;

fn photo(byte: u8) -> SessionImage {
    SessionImage::new("image/jpeg", vec![byte])
}

fn clip(tag: u8) -> SessionImage {
    SessionImage::new("video/webm", vec![0x1a, 0x45, 0xdf, 0xa3, tag])
}

fn video_echo(text: &str, clips: &[SessionImage]) -> Result<SyncedTranscript, String> {
    let mut history = snapshot(true, false, "Previous answer")?;
    let images: Vec<_> = clips.iter().map(|clip| {
        let (mime, data) = clip.wire();
        serde_json::json!({"media_type": mime, "data": data})
    }).collect();
    history.messages.push(serde_json::from_value(serde_json::json!({
        "seq": 9, "role": "user", "text": text, "images": images
    })).unwrap());
    Ok(history)
}

#[gpui::test]
fn combined_echo_requires_the_full_ordered_media_group(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount};
    for (media, matched) in [
        (vec![clip(1), clip(2)], true),
        (vec![clip(2), clip(1)], false),
        (vec![clip(1), clip(3)], false),
    ] {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.open_local_chat(live(), None, cx);
            let tab = app.active_tab;
            let account = app.account.clone().unwrap();
            for (i, text) in ["Check the pier", "Compare\n\nthe ferry"].into_iter().enumerate() {
                app.synced.chats.get_mut(&tab).unwrap().outbox.seed_post(text, vec![clip(i as u8 + 1)]);
                app.complete_local_submission(tab, &account, app.auth_generation, Ok(command("done")), cx);
            }
            let row = "[Video]\n\n[Video]\n\nCheck the pier\n\nCompare\n\nthe ferry";
            app.apply_local_poll(tab, video_echo(row, &media), None);
            cx.notify();
        });
        draw(cx);
        assert_eq!(cx.debug_bounds("computer-sent-0").is_none(), matched);
        assert_eq!(cx.debug_bounds("computer-sent-1").is_none(), matched);
    }
}

#[gpui::test]
fn synced_chat_video_echo_hides_only_the_matching_clip(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount, tap};
    for first_done in [false, true] {
        let (view, cx) = mount(cx);
        let tab = view.update(cx, |app, cx| {
            app.open_local_chat(live(), None, cx);
            let tab = app.active_tab;
            let account = app.account.clone().unwrap();
            app.synced.chats.get_mut(&tab).unwrap().outbox.seed_post("", vec![clip(1)]);
            let first = command(if first_done { "done" } else { "queued" });
            app.complete_local_submission(tab, &account, app.auth_generation, Ok(first), cx);
            app.synced.chats.get_mut(&tab).unwrap().outbox.seed_post("", vec![clip(2)]);

            // Both sends have the generated caption. Only the second clip has arrived.
            app.apply_local_poll(tab, video_echo("Video attached.", &[clip(2)]), None);
            assert_eq!(app.session.images_for(9), [clip(2)]);
            cx.notify();
            tab
        });
        draw(cx);
        assert!(cx.debug_bounds("entry-9").is_some());
        assert!(cx.debug_bounds("computer-sending-0").is_none());
        assert!(cx.debug_bounds("computer-sending-1").is_none());
        assert_eq!(cx.debug_bounds("computer-sent-0").is_some(), first_done);
        assert_eq!(cx.debug_bounds("computer-queued-0").is_some(), !first_done);
        view.update(cx, |app, cx| {
            let queue = &app.synced.chats[&tab].outbox;
            assert_eq!(queue.outstanding(), if first_done { 1 } else { 2 });
            if !first_done {
                app.apply_local_command(tab, Some(Ok(command("failed"))));
            }
            let account = app.account.clone().unwrap();
            let mut second = command("done");
            second.command_id = "12345678-1234-1234-1234-123456789abd".into();
            app.complete_local_submission(tab, &account, app.auth_generation, Ok(second), cx);
            assert_eq!(app.debug_share_probe.submitted_count, 0);
        });
        if !first_done {
            tap(cx, "review-computer-message");
            view.read_with(cx, |app, _| assert_eq!(app.attach.pending, [clip(1)]));
        }
    }
}

#[gpui::test]
fn desktop_video_blocks_resolve_mixed_previews_without_hiding_a_different_clip(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount};
    for (arrived, sent, sending) in [(1, false, true), (2, true, false), (3, true, true)] {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.open_local_chat(live(), None, cx);
            let tab = app.active_tab;
            let account = app.account.clone().unwrap();
            let caption = "[Video]\n\nlook at the end";
            let file = SessionImage::file("note.txt", b"hello".to_vec());
            let post = |n| vec![file.clone(), photo(10), clip(n)];
            app.synced.chats.get_mut(&tab).unwrap().outbox.seed_post(caption, post(1));
            app.complete_local_submission(tab, &account, app.auth_generation, Ok(command("done")), cx);
            app.synced.chats.get_mut(&tab).unwrap().outbox.seed_post(caption, post(2));
            // Desktop returns a new JPEG and the original video. Files come from the text.
            let text = format!("[Video]\n\n<transcription>{caption}</transcription>\n\n[Attached files (JSON)]\n[{{\"name\":\"note.txt\",\"text\":\"hello\"}}]");
            app.apply_local_poll(tab, video_echo(&text, &[photo(11), clip(arrived)]), None);
            assert_eq!(app.session.images_for(9), [photo(11), clip(arrived), file]);
            assert_eq!(app.synced.chats[&tab].outbox.outstanding(), 1);
            cx.notify();
        });
        draw(cx);
        assert_eq!(cx.debug_bounds("computer-sent-0").is_some(), sent);
        assert_eq!(cx.debug_bounds("computer-sending-0").is_some(), sending);
    }
}

#[gpui::test]
fn synced_chat_video_echo_matches_one_complete_group_or_omitted_media(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount};
    for (second, echo, show_first, show_second) in [
        (2, vec![clip(1), clip(2)], false, true), // intentional repeat
        (3, vec![], false, true),                 // legacy text-only echo
        (3, vec![clip(1), clip(3)], true, false), // shared clip, different second clip
        (3, vec![clip(2), clip(3)], true, true),  // unrelated group
    ] {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.open_local_chat(live(), None, cx);
            let tab = app.active_tab;
            let queue = &mut app.synced.chats.get_mut(&tab).unwrap().outbox;
            queue.seed_receipt(command("queued").command_id, vec![clip(1), clip(2)]);
            queue.seed_post("Submitted", vec![clip(1), clip(second)]);
            app.apply_local_poll(tab, video_echo("<transcription>Submitted</transcription>", &echo), None);
            cx.notify();
        });
        draw(cx);
        draw(cx); // The same sequence must not consume a second preview on redraw.
        assert_eq!(cx.debug_bounds("computer-queued-0").is_some(), show_first);
        assert_eq!(cx.debug_bounds("computer-sending-1").is_some(), show_second);
    }
}

fn release_voice(app: &mut MobileApp, cx: &mut Context<MobileApp>) {
    app.prepare_voice_draft(true, cx);
    app.voice.recording = Some(crate::voice_stream::Recording::test_delayed(
        Duration::ZERO,
        Ok("spoken".into()),
    ));
    app.finish_overscroll_voice(cx);
}

#[gpui::test]
fn refused_voice_photo_stays_with_draft_instead_of_sending_text(cx: &mut gpui::TestAppContext) {
    cx.update(app::init);
    for full in [false, true] {
        let (view, cx) = cx.add_window_view(fixture_app);
        let original = if full {
            photo(1)
        } else {
            SessionImage::new("image/jpeg", vec![1; 1024 * 1024 + 1])
        };
        let before = view.update(cx, |app, cx| {
            app.open_local_chat(live(), None, cx);
            let tab = app.active_tab;
            app.apply_local_poll(tab, snapshot(true, false, "Existing"), None);
            // A seeded front prevents any real POST even if a guard regresses.
            let queue = &mut app.synced.chats.get_mut(&tab).unwrap().outbox;
            for _ in 0..if full { 8 } else { 1 } {
                queue.seed_post("earlier", vec![]);
            }
            assert_eq!(queue.has_room(), !full);
            let before = queue.outstanding();
            app.attach.pending.push(original.clone());
            app.offline = false;
            release_voice(app, cx);
            before
        });
        cx.run_until_parked();
        view.update(cx, |app, cx| {
            app.offline = true;
            assert_eq!(app.synced.chats[&app.active_tab].outbox.outstanding(), before);
            assert_eq!(app.debug_share_probe.submitted_count, 0);
            assert_eq!(app.composer.read(cx).text(), "spoken");
            assert_eq!(app.unreserved_attachments(), [original]);
            assert!(app.voice.has_error());
            if !full {
                assert!(app.session.error_banner.as_deref().unwrap().contains("1 MiB"));
            }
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
        assert!(!app.synced.chats[&app.active_tab].outbox.retained());
        assert_eq!(app.attach.pending, vec![video, photo(1)]);
        assert_eq!(app.composer.read(cx).text(), "watch this");
    });
}

#[gpui::test]
fn closed_uncertain_local_photo_is_restored_on_reopen(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount, tap};
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        let account = app.account.clone().unwrap();
        app.synced
            .chats
            .get_mut(&tab)
            .unwrap()
            .outbox
            .seed_post("Photo draft", vec![photo(1)]);
        app.close_tab(tab, cx);
        app.complete_local_submission(
            tab,
            &account,
            app.auth_generation,
            Err(mobile_sync::SubmissionError::Uncertain(
                "lost response".into(),
            )),
            cx,
        );
        app.open_local_chat(live(), None, cx);
        assert_eq!(app.active_tab, tab);
        assert!(app.attach.pending.is_empty());
        assert!(app.local_delivery_uncertain(&app.session));
    });
    draw(cx);
    assert!(cx.debug_bounds("review-computer-message").is_none());
    tap(cx, "local-delivery-checked");
    tap(cx, "review-computer-message");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.attach.pending, vec![photo(1)]);
        assert_eq!(app.composer.read(cx).text(), "Photo draft");
        assert_eq!(
            app.debug_share_probe.submitted_count, 0,
            "review is never a resend"
        );
    });
}

#[gpui::test]
fn full_computer_review_queue_can_keep_a_newer_video_without_resending(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount, tap};
    use mobile_sync::SubmissionError;
    for uncertain in [false, true] {
        let (view, cx) = mount(cx);
        let tab = view.update(cx, |app, cx| {
            app.open_local_chat(live(), None, cx);
            let tab = app.active_tab;
            app.apply_local_poll(tab, snapshot(true, false, "Existing"), None);
            let queue = &mut app.synced.chats.get_mut(&tab).unwrap().outbox;
            for i in 1..=8 {
                queue.seed_post(&format!("review {i}"), vec![clip(i)]);
            }
            let account = app.account.clone().unwrap();
            let failure = if uncertain { SubmissionError::Uncertain("check delivery".into()) }
                else { SubmissionError::Rejected("rejected".into()) };
            app.complete_local_submission(tab, &account, app.auth_generation, Err(failure), cx);
            app.attach.pending.push(clip(9));
            app.composer.update(cx, |input, cx| {
                input.set_text(" new caption 🎥 ", cx);
                input.select_all_text(cx);
            });
            assert!(!app.local_chat_ready(&app.session));
            assert_eq!(app.synced.chats[&tab].outbox.outstanding(), 0);
            tab
        });
        if uncertain {
            draw(cx);
            assert!(cx.debug_bounds("review-computer-message").is_none());
            tap(cx, "local-delivery-checked");
        }
        tap(cx, "review-computer-message");
        view.update(cx, |app, cx| {
            assert_eq!(app.composer.read(cx).text(), "review 1");
            assert_eq!(app.attach.pending, [clip(1)]);
            assert!(app.local_chat_ready(&app.session));
            assert_eq!(app.debug_share_probe.submitted_count, 0);
            app.new_tab(cx);
            assert!(app.attach.pending.is_empty());
            app.focus_tab(tab, cx);
            assert_eq!(app.attach.pending, [clip(1)]);
            app.attach.pending.clear();
            app.composer.update(cx, |input, cx| input.set_text("", cx));
            cx.notify();
        });
        tap(cx, "review-computer-message");
        view.update(cx, |app, cx| {
            assert_eq!(app.composer.read(cx).text(), " new caption 🎥 ");
            assert_eq!(app.composer.read(cx).selected_text(), " new caption 🎥 ");
            assert_eq!(app.attach.pending, [clip(9)]);
            app.attach.pending.clear();
            app.composer.update(cx, |input, cx| input.set_text("", cx));
            cx.notify();
        });
        for i in 2..=8 {
            tap(cx, "review-computer-message");
            view.update(cx, |app, cx| {
                assert_eq!(app.composer.read(cx).text(), format!("review {i}"));
                assert_eq!(app.attach.pending, [clip(i)]);
                assert_eq!(app.debug_share_probe.submitted_count, 0);
                app.attach.pending.clear();
                app.composer.update(cx, |input, cx| input.set_text("", cx));
                cx.notify();
            });
        }
        view.read_with(cx, |app, _| assert!(!app.synced.chats[&tab].outbox.retained()));
    }
}

#[gpui::test]
fn brief_phone_loss_holds_unsent_photos_without_replaying_accepted_posts(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::{mount, tap};
    use crate::notify::PushEvent::NetworkUnavailable;
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let cloud = app.active_tab;
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        app.apply_local_poll(tab, snapshot(true, false, "Existing"), None);
        let queue = &mut app.synced.chats.get_mut(&tab).unwrap().outbox;
        queue.seed_receipt(command("queued").command_id, vec![photo(1)]);
        queue.seed_post("on the wire", vec![photo(2)]);
        app.offline = false;
        app.attach.pending.push(photo(3));
        app.send_draft(cx);
        assert_eq!(app.synced.chats[&tab].outbox.outstanding(), 3);
        app.offline = true;
        app.focus_tab(cloud, cx);
        app.apply_local_command(tab, Some(Err(ReadFailure::Timeout)));
        let since = app.receipt_outage(tab).unwrap().since;
        app.on_push(NetworkUnavailable(true), cx);
        app.on_push(NetworkUnavailable(false), cx);
        assert_eq!(app.synced.chats[&tab].outbox.outstanding(), 2);
        app.focus_tab(tab, cx);
        let owner = app.account.clone().unwrap();
        let mut second = command("queued");
        second.command_id = "12345678-1234-1234-1234-123456789abd".into();
        app.offline = false;
        app.complete_local_submission(tab, &owner, app.auth_generation, Ok(second.clone()), cx);
        app.offline = true;
        second.status = "done".into();
        app.apply_local_command(tab, Some(Ok(second.clone())));
        assert_eq!(app.receipt_outage(tab).unwrap().since, since, "only the front receipt can clear its clock");
        assert_eq!(app.synced.chats[&tab].outbox.receipt_images(), 2);
        assert!(!app.local_chat_ready(&app.session));
        app.apply_local_command(tab, Some(Ok(command("done"))));
        assert!(app.receipt_outage(tab).is_none());
        assert_eq!(app.synced.chats[&tab].outbox.receipt_images(), 1);
        app.apply_local_command(tab, Some(Ok(second)));
        assert_eq!(app.synced.chats[&tab].outbox.outstanding(), 0);
        cx.notify();
    });
    tap(cx, "review-computer-message");
    view.read_with(cx, |app, _| {
        assert_eq!(app.attach.pending, [photo(3)]);
        assert_eq!(app.debug_share_probe.submitted_count, 0);
        assert!(!app.synced.chats[&app.active_tab].outbox.retained());
    });
}

#[gpui::test]
fn unsuccessful_front_holds_followup_photos_for_ordered_manual_review(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::{mount, tap};
    use mobile_sync::SubmissionError;
    let (view, cx) = mount(cx);
    for uncertain in [false, true] {
        view.update(cx, |app, cx| {
            app.open_local_chat(live(), None, cx);
            let tab = app.active_tab;
            app.apply_local_poll(tab, snapshot(true, false, "Existing"), None);
            app.synced.chats.get_mut(&tab).unwrap().outbox.seed_post("first", vec![photo(1)]);
            app.offline = false;
            app.attach.pending.push(photo(2));
            app.send_draft(cx);
            assert!(app.attach.pending.is_empty());
            assert_eq!(app.synced.chats[&tab].outbox.outstanding(), 2);
            app.paste_photo(photo(3), cx);
            release_voice(app, cx);
            app.paste_photo(photo(4), cx);
            app.composer.update(cx, |input, cx| input.set_text("next draft", cx));
        });
        cx.run_until_parked();
        view.update(cx, |app, cx| {
            let tab = app.active_tab;
            let account = app.account.clone().unwrap();
            assert_eq!(app.synced.chats[&tab].outbox.outstanding(), 3);
            assert_eq!(app.attach.pending, [photo(4)]);
            let failure = if uncertain {
                SubmissionError::Uncertain("lost response".into())
            } else {
                SubmissionError::Rejected("rejected".into())
            };
            app.complete_local_submission(tab, &account, app.auth_generation, Err(failure), cx);
            assert_eq!(app.synced.chats[&tab].outbox.outstanding(), 0);
            assert_eq!(app.local_delivery_uncertain(&app.session), uncertain);
            assert_eq!(app.attach.pending, [photo(4)]);
            assert_eq!(app.composer.read(cx).text(), "next draft");
            app.attach.pending.clear();
            app.composer.update(cx, |input, cx| input.set_text("", cx));
            app.offline = true;
        });
        if uncertain {
            tap(cx, "local-delivery-checked");
        }
        for (text, image) in [("first", photo(1)), ("", photo(2)), ("spoken", photo(3))] {
            tap(cx, "review-computer-message");
            view.update(cx, |app, cx| {
                assert_eq!(app.composer.read(cx).text(), text);
                assert_eq!(app.attach.pending, [image]);
                assert_eq!(app.debug_share_probe.submitted_count, 0);
                app.composer.update(cx, |input, cx| input.set_text("", cx));
                app.attach.pending.clear();
                cx.notify();
            });
        }
        view.read_with(cx, |app, _| assert!(!app.synced.chats[&app.active_tab].outbox.retained()));
    }
}

#[gpui::test]
fn photo_acknowledgement_preserves_new_attachments_and_parked_tabs(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::{mount, tap};
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let cloud = app.active_tab;
        app.open_local_chat(live(), None, cx);
        let local = app.active_tab;
        app.apply_local_poll(local, snapshot(true, false, "Existing"), None);
        let account = app.account.clone().unwrap();
        let generation = app.auth_generation;
        app.synced
            .chats
            .get_mut(&local)
            .unwrap()
            .outbox
            .seed_post("original", vec![photo(1)]);
        app.attach.pending = vec![photo(2)];
        app.complete_local_submission(
            local,
            &account,
            generation.wrapping_add(1),
            Ok(command("done")),
            cx,
        );
        assert_eq!(app.synced.chats[&local].outbox.outstanding(), 1);
        app.complete_local_submission(local, &account, generation, Ok(command("queued")), cx);
        assert_eq!(app.attach.pending, vec![photo(2)]);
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
        app.synced
            .chats
            .get_mut(&local)
            .unwrap()
            .outbox
            .seed_post("failed caption", vec![photo(4)]);
        app.complete_local_submission(local, &account, generation, Ok(command("queued")), cx);
        app.apply_local_poll(
            local,
            snapshot(true, false, "Failed"),
            Some(Ok(command("failed"))),
        );
        assert_eq!(app.attach.pending, vec![photo(2)]);
        cx.notify();
    });
    tap(cx, "review-computer-message");
    view.update(cx, |app, cx| {
        assert_eq!(
            app.attach.pending,
            vec![photo(2)],
            "a newer photo must not be replaced"
        );
        app.attach.pending.clear();
        cx.notify();
    });
    tap(cx, "review-computer-message");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.attach.pending, vec![photo(4)]);
        assert_eq!(app.composer.read(cx).text(), "failed caption");
        assert!(app.session.error_banner.is_none());
    });
}
