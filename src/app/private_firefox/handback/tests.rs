use super::*;
use crate::app::navigation_coverage::mount;
use gpui::TestAppContext;
use jcode_mobile_core::{LocalIntent, SessionImage};

const TARGET: &str = "item/v1/target/12345678/1";

#[test]
fn native_review_and_the_delivered_message_must_stay_identical() {
    let swift =
        include_str!("../../../../ios-ext/Sources/JcodeBridge/PrivateFirefoxControls.swift");
    let review = message(r"\(target)");
    assert!(swift.contains(&format!("message = \"{review}\"")));
}

fn open(app: &mut MobileApp, cx: &mut Context<MobileApp>) -> u64 {
    app.session.session_id = Some("session-shopping".into());
    app.session.phase = ConnectionPhase::Connected;
    native::CALLS.with_borrow_mut(Vec::clear);
    assert!(handle(app, TARGET, cx));
    let id = LIVE.with_borrow(|slot| slot.as_ref().unwrap().id);
    assert_ne!(id, 0);
    native::CALLS.with_borrow(|calls| assert_eq!(calls, &[(id, -1)]));
    id
}

#[gpui::test]
fn confirmed_only_once_reopens_the_same_ticket_without_leaking_drafts(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let id = view.update(cx, |app, cx| {
        app.composer.update(cx, |input, cx| {
            input.set_text("unrelated private draft", cx)
        });
        app.attach
            .pending
            .push(SessionImage::new("image/png", vec![1, 2, 3]));
        open(app, cx)
    });
    event(id + 1, 1);
    cx.run_until_parked();
    view.read_with(cx, |app, _| {
        assert_eq!(app.debug_share_probe.submitted_count, 0)
    });
    event(id, 1);
    event(id, 1);
    cx.run_until_parked();
    event(id, 1);
    cx.run_until_parked();
    view.update(cx, |app, cx| {
        assert_eq!(app.debug_share_probe.submitted_count, 1);
        assert_eq!(app.composer.read(cx).text(), "unrelated private draft");
        assert_eq!(app.attach.pending.len(), 1);
        let entry = app.session.transcript.last().unwrap();
        assert!(entry.is_prompt());
        assert_eq!(entry.text, "Continue the task from item/v1/target/12345678/1. My private Firefox tab stays open. You can suggest a step with jcode-private://step/resume, jcode-private://step/down or jcode-private://step/up as a Markdown link. No order or account action is authorized.");
        assert!(app.session.images.is_empty());
        assert!(handle(app, "other.example", cx));
        assert!(handle(app, "step/down", cx));
        assert!(handle(app, "step/up", cx)); // cannot interleave a second action
        native::CALLS.with_borrow(|calls| assert_eq!(calls, &[(id,-1), (id,2)]));
        app.session.is_processing = false;
    });
    event(id, 1);
    cx.run_until_parked();
    view.update(cx, |app, cx| {
        assert_eq!(app.debug_share_probe.submitted_count, 2);
        assert!(handle(app, TARGET, cx));
        native::CALLS.with_borrow(|calls| assert_eq!(calls.last(), Some(&(id, 1))));
    });
    event(id, 0);
    event(id, 1);
    cx.run_until_parked();
    view.update(cx, |app, cx| {
        assert!(handle(app, "step/resume", cx));
        assert_eq!(
            app.test_toast(),
            Some("No private tab is open for this chat.")
        );
        assert_eq!(app.debug_share_probe.submitted_count, 2);
        native::CALLS.with_borrow(|calls| assert_eq!(calls.len(), 3));
    });
}

#[gpui::test]
fn cancel_close_race_and_changes_to_the_recipient_revoke_without_sending(cx: &mut TestAppContext) {
    for change in 0..10 {
        let (view, cx) = mount(cx);
        let id = view.update(cx, open);
        if change != 0 {
            event(id, 1);
        }
        view.update(cx, |app, cx| {
            match change {
                0 | 1 => event(id, 0),
                2 => app.auth_generation += 1,
                3 => app.active_tab += 1,
                4 => app.phone_path_epoch += 1,
                5 => app.session.connection_epoch += 1,
                6 => app.session.session_id = Some("different".into()),
                7 => app.account = None,
                8 => app.screen = Screen::Settings,
                _ => app.account.as_mut().unwrap().api_base = "https://other.invalid".into(),
            }
            cx.notify();
        });
        cx.run_until_parked();
        event(id, 1);
        cx.run_until_parked();
        assert!(LIVE.with_borrow(Option::is_none));
        view.read_with(cx, |app, _| {
            assert_eq!(app.debug_share_probe.submitted_count, 0, "case {change}")
        });
        if change > 1 {
            native::CALLS.with_borrow(|calls| assert_eq!(calls.last(), Some(&(id, 0))));
        }
    }
}

#[gpui::test]
fn busy_newer_or_disconnected_chats_never_auto_retry(cx: &mut TestAppContext) {
    for change in 0..5 {
        let (view, cx) = mount(cx);
        let id = view.update(cx, open);
        view.update(cx, |app, _| match change {
            0 => app.session.phase = ConnectionPhase::Disconnected,
            1 => app.session.is_processing = true,
            2 => app.voice.starting = true,
            3 => {
                app.session
                    .apply_intent(LocalIntent::UserSentMessage("another task".into()));
                app.session.is_processing = false;
            }
            _ => app.auto_send = Some("separate action".into()),
        });
        event(id, 1);
        cx.run_until_parked();
        view.update(cx, |app, cx| {
            assert_eq!(app.debug_share_probe.submitted_count, 0);
            app.session.phase = ConnectionPhase::Connected;
            app.session.is_processing = false;
            app.voice.starting = false;
            app.auto_send = None;
            cx.notify();
        });
        event(id, 1);
        cx.run_until_parked();
        view.read_with(cx, |app, _| {
            assert_eq!(app.debug_share_probe.submitted_count, 0)
        });
        event(id, 0);
        cx.run_until_parked();
    }
}

#[gpui::test]
fn archived_computer_cannot_dispatch_to_cloud_or_reuse_a_held_session(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let id = view.update(cx, |app,cx| {
        let row = serde_json::from_value(serde_json::json!({
            "session_id":"session_private_fixture", "source":"local", "host":"desk", "live":false,"busy":false,"message_count":2
        })).unwrap();
        app.open_local_chat(row, Some("unrelated".into()), cx);
        app.session.phase = ConnectionPhase::Connected;
        assert!(app.local_chat_cloud_failover(&app.session));
        assert!(handle(app, "shop.example", cx));
        LIVE.with_borrow(|slot| slot.as_ref().unwrap().id)
    });
    event(id, 1);
    cx.run_until_parked();
    view.update(cx, |app, cx| {
        assert_eq!(app.debug_share_probe.submitted_count, 0);
        assert_eq!(app.composer.read(cx).text(), "unrelated");
        assert!(!app.pending_computer_delivery(app.active_tab));
        assert!(app.local_chat_cloud_failover(&app.session));
        app.new_tab(cx);
    });
    cx.run_until_parked();
    assert!(LIVE.with_borrow(Option::is_none));
    native::CALLS.with_borrow(|calls| assert_eq!(calls.last(), Some(&(id, 0))));
}

#[gpui::test]
fn only_regular_chat_targets_can_create_a_handoff(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.session_id = None;
        assert!(!handle(app, TARGET, cx));
        app.session.session_id = Some("test".into());
        assert!(!handle(app, "item/v1/sandbox/flat-stone-34-white/1", cx));
        for s in [
            "step/down",
            "step/open",
            "step/pay",
            "step/down/2",
            "step/up?ticket=1",
            "shop.example/secret",
            "",
            "127.0.0.1",
        ] {
            assert!(handle(app, s, cx));
            assert!(LIVE.with_borrow(Option::is_none));
        }
    });
}
