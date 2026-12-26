use super::*;
use crate::voice_stream::Recording;

fn release(app: &mut MobileApp, text: &str, cx: &mut Context<MobileApp>) {
    app.prepare_voice_draft(true, cx);
    app.voice.recording = Some(Recording::test_delayed(Duration::ZERO, Ok(text.into())));
    app.finish_overscroll_voice(cx);
}

fn committed() -> Snapshot {
    let mut view = ready();
    view.revision = Some(TURN.into());
    view.cursor = Some("c".repeat(64));
    view
}

#[gpui::test]
fn released_pulls_wait_for_the_exact_turn_without_touching_the_editor(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    let tab = view.update(cx, |app, cx| {
        let tab = open(app, cx);
        receive(app, tab, active(), cx);
        release(app, " first ", cx);
        release(app, "second", cx);
        tab
    });
    cx.run_until_parked();
    draw(cx);
    assert!(cx.debug_bounds("serverless-voice-queued-0").is_some());
    assert!(cx.debug_bounds("serverless-voice-queued-1").is_some());
    view.update(cx, |app, cx| {
        assert_eq!(app.voice.status(), None);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        let mut update = active();
        update.cursor = Some("d".repeat(64));
        receive(app, tab, update, cx);
        assert_paused(app, Status::Working);
        assert!(app.synced.chats[&tab].native.voice_post.is_none());
        receive(app, tab, committed(), cx);
        assert_paused(app, Status::Sending);
        let chat = &app.synced.chats[&tab];
        assert_eq!(chat.native.voice_post.as_ref().unwrap().text, "first");
        assert_eq!(chat.native.voice_queue[0].text, "second");
        assert!(chat.native.submitted.is_none());
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        assert_eq!(app.debug_share_probe.submitted_count, 0);
    });
    draw(cx);
    assert!(cx.debug_bounds("serverless-voice-post").is_some());
    assert!(cx.debug_bounds("serverless-voice-queued-0").is_some());
    assert!(cx.debug_bounds("serverless-voice-queued-1").is_none());
    view.update(cx, |app, _| app.offline = true);
}

#[gpui::test]
fn serverless_voice_can_be_taken_back_before_dispatch(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    let tab = view.update(cx, |app, cx| {
        let tab = open(app, cx);
        app.composer.update(cx, |input, cx| input.set_text("", cx));
        receive(app, tab, active(), cx);
        assert!(app.send_local_voice("take back", &[], cx));
        tab
    });
    crate::app::queue_swipe::tests::swipe(cx, "serverless-voice-queued-0");
    view.update(cx, |app, cx| {
        receive(app, tab, committed(), cx);
        assert_eq!(app.composer.read(cx).text(), "take back");
        assert!(app.native_text_ready());
        assert!(!app.pending_computer_delivery(tab));
        app.offline = true;
    });
}

#[gpui::test]
fn unrelated_commit_or_path_loss_cannot_release_queued_speech(cx: &mut gpui::TestAppContext) {
    for loss in [false, true] {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            let tab = open(app, cx);
            receive(app, tab, active(), cx);
            assert!(app.send_local_voice("recover", &[], cx));
            if loss {
                use crate::notify::PushEvent::NetworkUnavailable;
                app.on_push(NetworkUnavailable(true), cx);
                app.on_push(NetworkUnavailable(false), cx);
            } else {
                receive(app, tab, ready(), cx); // committed revision isn't the active ID
            }
            receive(app, tab, committed(), cx);
            let chat = &app.synced.chats[&tab];
            assert!(chat.native.voice_queue.is_empty() && !chat.native.pending());
            assert!(chat.native.posted.is_empty() && chat.native.voice_review.len() == 1);
            assert!(app.native_text_ready(), "saved speech must not block the typed draft");
            assert_eq!(app.debug_share_probe.submitted_count, 0);
            assert_eq!(app.composer.read(cx).text(), DRAFT);
            app.composer.update(cx, |input, cx| input.set_text("", cx));
            app.offline = true;
        });
        draw(cx);
        tap(cx, "review-computer-message");
        view.read_with(cx, |app, cx| assert_eq!(app.composer.read(cx).text(), "recover"));
    }
}

#[gpui::test]
fn ready_voice_waits_out_a_read_and_never_clears_an_identical_draft(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        receive(app, tab, ready(), cx);
        let account = app.account.clone().unwrap();
        let read = app.begin_native_read(tab, &account).unwrap();
        assert!(app.send_local_voice("same text", &[], cx));
        app.send_draft(cx);
        assert!(!app.synced.chats[&tab].native.pending());
        app.finish_native_read(tab, read.reduce(ready()), cx);
        assert_paused(app, Status::Sending);
        app.composer.update(cx, |input, cx| input.set_text("same text", cx));
        let owner = Owner { tab, id: SID.into(), account, login: app.auth_generation,
            poll: app.synced.chats[&tab].poll_generation };
        assert!(app.recheck_native_send(&owner, &ready(), "same text", cx));
        app.synced.chats.get_mut(&tab).unwrap().native.delivery = Some(Delivery::Posting(TURN.into()));
        assert!(app.finish_native_send(&owner, TURN, SendOutcome::Uncertain, cx));
        assert!(!app.send_local_voice("never retry", &[], cx));
        receive(app, tab, ready(), cx);
        assert_paused(app, Status::Uncertain);
        assert!(app.synced.chats[&tab].native.voice_post.is_some());
        receive(app, tab, committed(), cx);
        assert!(app.synced.chats[&tab].native.voice_post.is_none());
        assert_eq!(app.composer.read(cx).text(), "same text");
        assert!(app.native_text_ready());
        app.offline = true;
    });
}
