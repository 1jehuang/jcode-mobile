//! Rejected prompts are local recovery controls, never pending sends.
use super::navigation_coverage::{draw, mount, tap};
use super::*;
use gpui::TestAppContext;
use jcode_mobile_core::{ApiEvent, LOGIN_REFRESH_FAILED, SessionImage, jcode_sdk::api::ErrorCode};

const ID: &str = "session_exec-recovery";

fn connected(app: &mut MobileApp) {
    app.session.session_id = Some(ID.into());
    app.session
        .apply(ConnectionOutput::Event(ApiEvent::HelloOk {
            version: 1,
            server: "fixture".into(),
            capabilities: vec!["mobile.cloud.v1".into()],
        }));
    app.session
        .apply(ConnectionOutput::Phase(ConnectionPhase::Connected));
}

fn rejected(app: &mut MobileApp, code: ErrorCode, message: &str) {
    app.session.apply(ConnectionOutput::Event(ApiEvent::Error {
        code,
        message: message.into(),
    }));
    app.session
        .apply(ConnectionOutput::Event(ApiEvent::TurnDone {
            session_id: ID.into(),
            pending_soft_interrupts: None,
        }));
}

#[gpui::test]
fn cloud_edit_recovers_original_movie_only_after_the_new_draft_is_clear(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let movie = SessionImage::new("video/quicktime", b"\0\0\0\x18ftypqt  ".to_vec());
    let newer = SessionImage::new("image/jpeg", vec![7]);
    view.update(cx, |app, cx| {
        connected(app);
        app.attach.pending = vec![movie.clone()];
        cx.notify();
    });
    draw(cx);
    let disclosure = cx.debug_bounds("video-frames-disclosure").unwrap();
    let tray = cx.debug_bounds("attachment-0").unwrap();
    assert!(
        disclosure.top() >= tray.bottom()
            && disclosure.bottom() <= cx.debug_bounds("send").unwrap().top()
    );
    tap(cx, "send");
    view.update(cx, |app, cx| {
        assert_eq!(app.session.images_for(1), [movie.clone()]);
        rejected(
            app,
            ErrorCode::InvalidRequest,
            jcode_mobile_core::connection::VIDEO_PREVIEW_FAILED,
        );
        app.composer
            .update(cx, |draft, cx| draft.set_text("Next draft", cx));
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("video-frames-disclosure").is_none());
    assert!(cx.debug_bounds("prompt-badge-1").is_none());
    assert!(cx.debug_bounds("queue-number-1").is_none());
    assert!(cx.debug_bounds("edit-rejected-1").unwrap().size.height >= px(44.));
    tap(cx, "edit-rejected-1");
    view.update(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "Next draft");
        assert!(app.attach.pending.is_empty());
        app.composer.update(cx, |draft, cx| draft.set_text("", cx));
        app.attach.pending = vec![newer.clone()];
        cx.notify();
    });
    tap(cx, "edit-rejected-1");
    view.update(cx, |app, cx| {
        assert_eq!(app.attach.pending, [newer]);
        assert_eq!(app.session.images_for(1), [movie.clone()]);
        app.attach.pending.clear();
        cx.notify();
    });
    tap(cx, "edit-rejected-1");
    draw(cx);
    assert!(cx.debug_bounds("edit-rejected-1").is_none());
    assert!(cx.debug_bounds("video-frames-disclosure").is_some());
    view.read_with(cx, |app, cx| {
        assert!(
            app.composer.read(cx).text().is_empty(),
            "generated caption is not user text"
        );
        assert_eq!(app.attach.pending, [movie]);
        assert!(app.session.transcript.is_empty() && app.session.images.is_empty());
        assert!(!app.session.has_pending_interrupts() && !app.session.is_processing);
        assert!(app.auto_send.is_none());
        assert_eq!(app.debug_share_probe.submitted_count, 1);
    });
}

#[gpui::test]
fn cloud_login_review_chooses_a_route_without_resubmitting_the_rejected_prompt(
    cx: &mut TestAppContext,
) {
    let (view, cx) = mount(cx);
    view.update(cx, |app,cx| {
        connected(app);
        app.session.routes = serde_json::from_value(serde_json::json!([
            {"model":"alternative","provider":"OpenAI","api_method":"serverless:openai","available":true,"detail":""}
        ])).unwrap();
        app.send_prompt("Can you check?".into(),vec![]);
        rejected(app,ErrorCode::InvalidRequest, LOGIN_REFRESH_FAILED);
        cx.notify();
    });
    tap(cx, "err");
    view.update(cx, |app, cx| {
        assert!(app.model_picker && app.session.error_banner.is_none());
        assert_eq!(app.session.rejection(1), Some(LOGIN_REFRESH_FAILED));
        app.feel.g.sheet_y = 0.;
        cx.notify();
    });
    tap(cx, "model-row-route-0");
    view.read_with(cx, |app, cx| {
        assert!(!app.model_picker && !app.session.is_processing);
        assert_eq!(app.session.session_id.as_deref(), Some(ID));
        assert!(app.composer.read(cx).text().is_empty() && app.auto_send.is_none());
        assert_eq!(app.session.transcript.len(), 1);
    });
    tap(cx, "edit-rejected-1");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "Can you check?");
        assert!(app.session.transcript.is_empty() && app.auto_send.is_none());
        assert_eq!(app.debug_share_probe.submitted_count, 1);
    });
}

#[gpui::test]
fn cloud_edit_never_offers_to_resend_an_uncertain_delivery(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        connected(app);
        app.send_prompt("First".into(), vec![]);
        app.send_prompt("Follow-up".into(), vec![]);
        rejected(app, ErrorCode::Internal, LOGIN_REFRESH_FAILED);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("edit-rejected-1").is_none());
    assert!(cx.debug_bounds("edit-rejected-2").is_none());
    assert!(cx.debug_bounds("queue-number-1").is_none());
    view.update(cx, |app, cx| {
        assert!(app.session.interrupt_unconfirmed(2));
        assert!(app.session.take_rejected_prompt(1).is_none());
        assert!(app.session.take_rejected_prompt(2).is_none());
        assert!(app.auto_send.is_none());
        app.send_prompt("Rejected".into(), vec![]);
        rejected(app, ErrorCode::InvalidRequest, LOGIN_REFRESH_FAILED);
        app.send_prompt("Another task".into(), vec![]);
        app.send_prompt("Real Q1".into(), vec![]);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("edit-rejected-3").is_some());
    assert!(cx.debug_bounds("queue-number-1").is_some());
    assert!(cx.debug_bounds("queue-number-2").is_none());
    assert!(cx.debug_bounds("prompt-badge-2").is_some());
}
