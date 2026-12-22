//! Drive the same touch recognizer and window capture as an iPhone. These
//! fixtures have no account credentials, live transport or microphone.
use super::*;
use crate::app::{ConnectionPhase, LocalIntent, navigation_coverage::{draw, drawer, mount, tap, touch_at}};
use gpui::{Pixels, Point, TestAppContext, TouchPhase::*, VisualTestContext, point};

pub(in crate::app) fn pull(cx: &mut VisualTestContext, body: &'static str) -> Point<Pixels> {
    draw(cx);
    let row = cx.debug_bounds(body).unwrap_or_else(|| panic!("missing {body}"));
    let start = point(row.center().x.max(px(130.)), row.center().y);
    assert!(start.y < cx.debug_bounds("chat-composer").unwrap().top(), "{row:?}");
    touch_at(cx, 52, Started, start);
    touch_at(cx, 52, Moved, start - point(px(24.), px(0.)));
    let end = start - point(px(100.), px(0.));
    touch_at(cx, 52, Moved, end);
    assert!(cx.debug_bounds("queue-take-back").is_some(), "no reveal on {body}");
    end
}

pub(in crate::app) fn swipe(cx: &mut VisualTestContext, body: &'static str) {
    let end = pull(cx, body);
    touch_at(cx, 52, Ended, end);
    assert!(cx.debug_bounds("queue-take-back").is_none());
}

fn ready(app: &mut MobileApp) {
    app.session.session_id = Some("waiting".into());
    app.session.phase = ConnectionPhase::Connected;
    app.session.apply_intent(LocalIntent::UserSentMessage("Run a task".into()));
}

fn video() -> SessionImage {
    SessionImage::new("video/webm", vec![0x1a, 0x45, 0xdf, 0xa3])
}

#[gpui::test]
fn recalled_clip_stays_with_its_tab_when_starting_in_another_directory(cx: &mut TestAppContext) {
    for quick_start in [false, true] {
        let (view, cx) = mount(cx);
        let clip = video();
        view.update(cx, |app, cx| {
            app.session.session_id = Some("original".into());
            app.session.session_list = serde_json::from_value(serde_json::json!([
                {"session_id":"other", "status":"idle", "working_dir":"/other"}
            ])).unwrap();
            // The receipt arrived after typing started. A new editor must
            // neither inherit the clip nor discard it with the old session.
            app.composer.update(cx, |input, cx| input.set_text("newer draft", cx));
            assert!(app.session.stage_recalled_prompt(String::new(), vec![clip.clone()]));
            cx.notify();
        });
        if quick_start {
            tap(cx, "recent-dir-0");
        } else {
            tap(cx, "location");
            tap(cx, "dir-row-0");
        }
        view.read_with(cx, |app, cx| {
            assert_eq!(app.session.working_dir.as_deref(), Some("/other"));
            assert!(app.tab_session(0).unwrap().has_recalled_prompt());
            assert!(app.composer.read(cx).text().is_empty() && app.attach.pending.is_empty());
            assert!(!app.session.has_recalled_prompt());
        });
        tap(cx, "tab-0");
        view.update(cx, |app, cx| {
            assert_eq!(app.session.session_id.as_deref(), Some("original"));
            assert_eq!(app.composer.read(cx).text(), "newer draft");
            assert!(app.attach.pending.is_empty());
            app.composer.update(cx, |input, cx| input.set_text("", cx));
        });
        tap(cx, "restore-queued-message");
        view.read_with(cx, |app, _| {
            assert_eq!(app.attach.pending, [clip]);
            assert!(!app.session.owns_recall());
            assert_eq!(app.debug_share_probe.submitted_count, 0);
        });
    }
}

#[gpui::test]
fn recalled_clip_alone_keeps_an_unlisted_tab_in_the_drawer(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let clip = video();
    view.update(cx, |app, cx| {
        app.session.session_id = Some("original".into());
        assert!(app.session.stage_recalled_prompt(String::new(), vec![clip.clone()]));
        app.new_tab(cx);
    });
    drawer(&view, cx);
    tap(cx, "drawer-tab-0");
    view.read_with(cx, |app, _| {
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.attach.pending, [clip]);
        assert!(!app.session.has_recalled_prompt());
        assert_eq!(app.debug_share_probe.submitted_count, 0);
    });
}

#[gpui::test]
fn recalled_clip_does_not_survive_explicit_close_or_sign_out(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.session_id = Some("original".into());
        assert!(app.session.stage_recalled_prompt(String::new(), vec![video()]));
        app.new_tab(cx);
        app.close_tab(0, cx);
        app.drawer_open_session("original".into(), cx);
        assert_eq!(app.session.session_id.as_deref(), Some("original"));
        assert!(!app.session.owns_recall() && app.attach.pending.is_empty());
        assert!(app.session.stage_recalled_prompt(String::new(), vec![video()]));
        app.sign_out(cx);
        assert!(app.parked.is_empty() && !app.session.owns_recall());
        assert!(app.attach.pending.is_empty());
    });
}

#[gpui::test]
fn swipe_queued_prompt_restores_just_the_selected_text_files_and_media(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let text = "An identical instruction 👩🏽‍💻\n".repeat(30);
    let items = vec![
        SessionImage::file("notes.txt", b"only the second file".to_vec()),
        video(),
        SessionImage::new("image/jpeg", vec![42]),
    ];
    view.update(cx, |app, cx| {
        ready(app);
        for media in [vec![], items.clone(), vec![]] {
            app.composer.update(cx, |input, cx| input.set_text(text.clone(), cx));
            app.attach.pending = media;
            app.send_draft(cx);
        }
        assert_eq!(app.session.pending_interrupts.len(), 3);
    });
    let (_, feedback) = haptics::capture(|| swipe(cx, "queue-body-2"));
    assert_eq!(feedback, [Haptic::Selection, Haptic::Light]);
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), text.trim());
        assert_eq!(app.attach.pending, items);
        assert_eq!(app.session.pending_interrupts, [text.trim(), text.trim()]);
        assert_eq!(app.session.transcript.iter().map(|e| e.id).collect::<Vec<_>>(), [1, 2, 4]);
        assert!(app.session.images.is_empty());
        assert!(app.session.is_processing && !app.swipe_engaged());
        assert_eq!(app.debug_share_probe.submitted_count, 3);
    });
    assert!(cx.debug_bounds("attachment-0").is_some());
    assert!(cx.debug_bounds("queue-number-3").is_none());
}

#[gpui::test]
fn recall_only_removes_generated_captions_not_identical_typed_text(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let file = SessionImage::file("notes.txt", b"Keep me".to_vec());
    let photo = SessionImage::new("image/jpeg", vec![12]);
    view.update(cx, |app, _| ready(app));
    for media in [vec![file.clone()], vec![photo.clone()], vec![file, photo]] {
        let caption = super::super::attachments::caption(&media);
        view.update(cx, |app, cx| {
            for text in ["", &caption] {
                app.attach.pending = media.clone();
                app.composer.update(cx, |input, cx| input.set_text(text, cx));
                app.send_draft(cx);
            }
            assert_eq!(app.session.pending_interrupts, [caption.as_str(); 2]);
        });
        for (body, text) in [("queue-body-2", caption.as_str()), ("queue-body-1", "")] {
            swipe(cx, body);
            view.update(cx, |app, cx| {
                assert_eq!(app.composer.read(cx).text(), text);
                assert_eq!(app.attach.pending, media);
                app.composer.update(cx, |input, cx| input.set_text("", cx));
                app.attach.pending.clear();
                cx.notify();
            });
        }
    }
    view.read_with(cx, |app, _| {
        assert!(app.session.pending_interrupts.is_empty());
        assert!(app.session.images.is_empty());
        assert_eq!(app.debug_share_probe.submitted_count, 6);
    });
}

#[gpui::test]
fn held_stop_cannot_send_a_prompt_restored_before_lift(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        ready(app);
        cx.notify();
    });
    draw(cx);
    let button = cx.debug_bounds("stop").unwrap().center();
    touch_at(cx, 90, Started, button);
    view.update(cx, |app, cx| {
        // Model a withdrawal receipt after touch-down but before GPUI's tap.
        assert!(app.session.stage_recalled_prompt("Review first".into(), vec![]));
        app.restore_recalled_prompt(cx);
    });
    draw(cx);
    assert_eq!(cx.debug_bounds("send").unwrap().center(), button);
    touch_at(cx, 90, Ended, button);
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "Review first");
        assert!(app.session.pending_interrupts.is_empty());
        assert_eq!(app.debug_share_probe.submitted_count, 0);
    });
    touch_at(cx, 91, Started, button);
    touch_at(cx, 91, Ended, button);
    view.read_with(cx, |app, cx| {
        assert!(app.composer.read(cx).text().is_empty());
        assert_eq!(app.session.pending_interrupts, ["Review first"]);
        assert_eq!(app.debug_share_probe.submitted_count, 1);
    });
}

#[gpui::test]
fn swipe_queued_prompt_uses_final_finger_position_and_protects_new_drafts(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        ready(app);
        app.session.apply_intent(LocalIntent::UserQueuedInterrupt("Check the crossing time".into()));
        cx.notify();
    });
    let (end, _) = haptics::capture(|| pull(cx, "queue-body-1"));
    touch_at(cx, 52, Cancelled, end);
    assert!(cx.debug_bounds("queue-take-back").is_none());
    let end = pull(cx, "queue-body-1");
    touch_at(cx, 52, Ended, end + point(px(30.), px(0.))); // 70 pt, not the predicted fling
    let end = pull(cx, "queue-body-1");
    view.update(cx, |app, cx| {
        app.composer.update(cx, |input, cx| input.set_text("New draft", cx));
    });
    touch_at(cx, 52, Ended, end);
    let file = SessionImage::file("new.txt", b"keep".to_vec());
    view.update(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "New draft");
        app.composer.update(cx, |input, cx| input.set_text("", cx));
        app.attach.pending.push(file.clone());
        cx.notify();
    });
    swipe(cx, "queue-body-1");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.attach.pending, [file]);
        assert!(app.composer.read(cx).text().is_empty());
        assert_eq!(app.session.pending_interrupts, ["Check the crossing time"]);
        assert!(!app.swipe_engaged() && !app.drawer_open && !app.voice.sending());
    });
}

#[gpui::test]
fn swipe_queued_prompt_cannot_jump_sessions_or_recall_an_injected_message(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let original = view.update(cx, |app, cx| {
        ready(app);
        let id = app.active_tab;
        app.session.apply_intent(LocalIntent::UserQueuedInterrupt("Original instruction".into()));
        app.new_tab(cx);
        ready(app);
        app.session.session_id = Some("other".into());
        app.session.apply_intent(LocalIntent::UserQueuedInterrupt("Another instruction".into()));
        app.focus_tab(id, cx);
        id
    });
    let end = pull(cx, "queue-body-1");
    view.update(cx, |app, cx| app.focus_tab(1, cx));
    touch_at(cx, 52, Ended, end);
    view.update(cx, |app, cx| {
        assert_eq!(app.active_tab, 1);
        assert!(app.composer.read(cx).text().is_empty());
        assert_eq!(app.session.pending_interrupts, ["Another instruction"]);
        app.focus_tab(original, cx);
    });
    let end = pull(cx, "queue-body-1");
    view.update(cx, |app, cx| {
        app.session.apply(super::super::ConnectionOutput::Event(serde_json::from_value(serde_json::json!({
            "ev":"soft_interrupt_injected", "session_id":"waiting", "point":"remote", "client_ids":[]
        })).unwrap()));
        app.session.apply_intent(LocalIntent::UserQueuedInterrupt("Original instruction".into()));
        cx.notify();
    });
    touch_at(cx, 52, Ended, end);
    view.read_with(cx, |app, cx| {
        assert_eq!(app.active_tab, original);
        assert!(app.composer.read(cx).text().is_empty());
        assert_eq!(app.session.pending_interrupts, ["Original instruction"]);
        assert!(app.session.transcript[1].is_prompt());
        assert!(app.session.transcript[2].is_queued);
    });
}

#[gpui::test]
fn swipe_queued_prompt_never_claims_vertical_or_rightward_motion(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        ready(app);
        app.session.apply_intent(LocalIntent::UserQueuedInterrupt("Leave this queued".into()));
        cx.notify();
    });
    for (dx, dy) in [(-15., -80.), (84., 5.)] {
        draw(cx);
        let start = cx.debug_bounds("queue-body-1").unwrap().center();
        touch_at(cx, 53, Started, start);
        let end = start + point(px(dx), px(dy));
        touch_at(cx, 53, Moved, end);
        assert!(cx.debug_bounds("queue-take-back").is_none());
        touch_at(cx, 53, Cancelled, end);
        view.read_with(cx, |app, cx| {
            assert_eq!(app.session.pending_interrupts, ["Leave this queued"]);
            assert!(app.composer.read(cx).text().is_empty());
        });
    }
}
