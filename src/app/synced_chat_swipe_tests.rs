//! Computer queue gestures through the same mounted, offline chat as the delivery tests.
use super::*;
use crate::app::{
    navigation_coverage::{draw, mount, touch_at},
    queue_swipe::tests::{pull, swipe},
};
use gpui::{TestAppContext, TouchPhase::*, point, px};
use jcode_mobile_core::SessionImage;

#[gpui::test]
fn swipe_computer_duplicate_preserves_neighbors_and_attachment_only_draft(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let text = "Review this 👩🏽‍💻\nKeep the second line";
    let first = vec![SessionImage::new("image/jpeg", vec![1])];
    let second = vec![SessionImage::new("image/jpeg", vec![2])];
    let media = vec![
        SessionImage::new("video/webm", vec![0x1a, 0x45, 0xdf, 0xa3]),
        SessionImage::file("notes.txt", b"attachment only".to_vec()),
    ];
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let queue = &mut app.synced.chats.get_mut(&app.active_tab).unwrap().outbox;
        queue.seed_post("In flight", vec![]);
        queue.seed_post(text, first.clone());
        queue.seed_post(text, second.clone());
        queue.seed_post("", media.clone());
        cx.notify();
    });

    // Recall the second duplicate first, then check both neighbors in FIFO order.
    // The last row's generated display caption must not become editable text.
    for (body, expected, images, remaining) in [
        ("queue-body-3", text, second, 3),
        ("queue-body-2", text, first, 2),
        ("queue-body-2", "", media, 1),
    ] {
        swipe(cx, body);
        view.update(cx, |app, cx| {
            assert_eq!(app.composer.read(cx).text(), expected);
            assert_eq!(app.attach.pending, images);
            assert_eq!(
                app.synced.chats[&app.active_tab].outbox.outstanding(),
                remaining
            );
            assert_eq!(app.debug_share_probe.submitted_count, 0);
            app.composer.update(cx, |input, cx| input.set_text("", cx));
            app.attach.pending.clear();
            cx.notify();
        });
    }
    draw(cx);
    assert!(cx.debug_bounds("computer-sending-0").is_some());
    assert!(cx.debug_bounds("queue-body-2").is_none());
    assert!(cx.debug_bounds("review-computer-message").is_none());
}

#[gpui::test]
fn computer_receipt_and_in_flight_post_do_not_offer_take_back(cx: &mut TestAppContext) {
    // A full left pan on an inert card can start a tab gesture. Start each
    // attempt in a fresh window so its animation cannot suppress the next one.
    for (body, can_recall) in [
        ("queue-body-1", false), // accepted receipt
        ("queue-body-2", false), // POST in flight
        ("queue-body-3", true),  // unsent
    ] {
        let (view, cx) = mount(cx);
        let receipt = command("queued").command_id;
        let tab = view.update(cx, |app, cx| {
            app.open_local_chat(live(), None, cx);
            let queue = &mut app.synced.chats.get_mut(&app.active_tab).unwrap().outbox;
            queue.seed_receipt(
                receipt.clone(),
                vec![SessionImage::new("image/jpeg", vec![1])],
            );
            queue.seed_post("In flight", vec![]);
            queue.seed_post("Still waiting", vec![]);
            cx.notify();
            app.active_tab
        });
        draw(cx);
        let row = cx.debug_bounds(body).unwrap();
        let start = point(row.center().x.max(px(130.)), row.center().y);
        touch_at(cx, 52, Started, start);
        touch_at(cx, 52, Moved, start - point(px(24.), px(0.)));
        let end = start - point(px(100.), px(0.));
        touch_at(cx, 52, Moved, end);
        assert_eq!(
            cx.debug_bounds("queue-take-back").is_some(),
            can_recall,
            "{body}"
        );
        touch_at(cx, 52, Ended, end);
        view.read_with(cx, |app, cx| {
            assert_eq!(app.active_tab, tab);
            let queue = &app.synced.chats[&tab].outbox;
            assert_eq!(queue.pending(), Some(receipt.as_str()));
            assert_eq!(queue.receipt_images(), 1);
            assert_eq!(queue.outstanding(), if can_recall { 2 } else { 3 });
            assert_eq!(
                app.composer.read(cx).text(),
                if can_recall { "Still waiting" } else { "" }
            );
            assert!(app.attach.pending.is_empty());
            assert_eq!(app.debug_share_probe.submitted_count, 0);
        });
    }
}

#[gpui::test]
fn computer_http_acceptance_promotes_dragged_post_before_lift(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let later = SessionImage::new("image/jpeg", vec![3]);
    let tab = view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let queue = &mut app.synced.chats.get_mut(&app.active_tab).unwrap().outbox;
        queue.seed_post("In flight", vec![SessionImage::new("image/jpeg", vec![1])]);
        queue.seed_post("Same", vec![SessionImage::new("image/jpeg", vec![2])]);
        queue.seed_post("Same", vec![later.clone()]);
        cx.notify();
        app.active_tab
    });
    let end = pull(cx, "queue-body-2");
    view.update(cx, |app, cx| {
        // GPUI queues the next POST on its deterministic executor. Don't pump it
        // before lift, and leave no valid URL even if the executor is drained.
        app.account.as_mut().unwrap().api_base.clear();
        let account = app.account.clone().unwrap();
        app.offline = false;
        app.complete_local_submission(
            tab,
            &account,
            app.auth_generation,
            Ok(command("queued")),
            cx,
        );
        app.offline = true;
        assert_eq!(app.debug_share_probe.submitted_count, 1);
    });
    draw(cx);
    assert!(cx.debug_bounds("computer-queued-0").is_some());
    assert!(cx.debug_bounds("computer-sending-1").is_some());
    assert!(cx.debug_bounds("computer-queued-2").is_some());
    touch_at(cx, 52, Ended, end);
    view.read_with(cx, |app, cx| {
        let queue = &app.synced.chats[&tab].outbox;
        assert_eq!(queue.pending(), Some(command("queued").command_id.as_str()));
        assert_eq!(queue.receipt_images(), 1);
        assert_eq!(queue.outstanding(), 3);
        assert!(app.composer.read(cx).text().is_empty());
        assert!(app.attach.pending.is_empty());
    });
    swipe(cx, "queue-body-3");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "Same");
        assert_eq!(app.attach.pending, [later]);
        assert_eq!(app.synced.chats[&tab].outbox.outstanding(), 2);
        assert_eq!(app.debug_share_probe.submitted_count, 1);
    });
}
