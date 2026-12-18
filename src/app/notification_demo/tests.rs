use super::*;
use crate::app::navigation_coverage::{draw, tap};
use gpui::{TestAppContext, VisualTestContext};

#[test]
fn simulator_files_match_the_mobile_push_contract() {
    let kinds = [
        ("turn_done", "JCODE_TURN", "active", 0.6),
        ("turn_error", "JCODE_TURN", "active", 0.8),
        ("needs_input", "JCODE_INPUT", "time-sensitive", 1.0),
        ("wake", "JCODE_TURN", "active", 0.5),
    ];
    let mut ids = std::collections::HashSet::new();
    for (i, (kind, category, level, score)) in kinds.into_iter().enumerate() {
        let data: serde_json::Value = serde_json::from_str(FIXTURES[i]).unwrap();
        let aps = &data["aps"];
        assert_eq!(data["Simulator Target Bundle"], crate::notify::BUNDLE_ID);
        assert_eq!(data["kind"], kind);
        assert_eq!(aps["category"], category);
        assert_eq!(aps["interruption-level"], level);
        assert_eq!(aps["relevance-score"].as_f64(), Some(score));
        assert_eq!(aps["badge"], i + 1);
        assert_eq!(aps["sound"], "default");
        assert_eq!(aps["thread-id"], data["session_id"]);
        assert_eq!(aps["target-content-id"], data["session_id"]);
        let sample = Sample::from_fixture(FIXTURES[i]);
        assert!(sample.session.starts_with("session_preview_"));
        assert!(ids.insert(sample.session));
        assert!(!sample.body.is_empty() && sample.body.chars().count() <= 180);
        assert!(!sample.subtitle.is_empty() && sample.subtitle.chars().count() <= 120);
        let elapsed = data["duration_secs"].as_u64();
        assert_eq!(elapsed.is_none(), kind == "wake");
        assert_eq!(data["turn_id"].is_null(), kind == "wake");
        assert_eq!(sample.subtitle == "Update", kind == "wake");
        let name = sample.title.split(" · ").next().unwrap();
        assert_eq!(
            sample.title.as_ref(),
            jcode_core::notification::title(name, elapsed)
        );
    }
}

fn mount(cx: &mut TestAppContext) -> (Entity<MobileApp>, &mut VisualTestContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut app = MobileApp::new_offline(
            SafeArea {
                top: 47.,
                bottom: 34.,
            },
            window,
            cx,
        );
        app.device = Some((390., 844.));
        app.seed_notification_demo(cx);
        app
    });
    cx.simulate_resize(gpui::size(px(390.), px(844.)));
    cx.update(|window, _| window.set_emulate_touch_from_mouse(true));
    draw(cx);
    (view, cx)
}

fn check_chat(app: &MobileApp, id: &str, reply: Option<&str>) {
    assert_eq!(app.notification_demo.as_ref().unwrap().page, Page::Chat);
    assert_eq!(app.session.session_id.as_deref(), Some(id));
    assert!(app.offline && app.connection.is_none() && app.auto_send.is_none());
    assert!(app.parked.iter().all(|tab| tab.connection.is_none()));
    assert!(app.push_token.is_none() && app.live_tokens.is_empty());
    assert_eq!(app.tab_order.len(), 4);
    let last = app.session.transcript.last().unwrap();
    if let Some(reply) = reply {
        assert_eq!(last.role, Role::User);
        assert_eq!(last.text, reply);
        assert!(!last.is_queued && !app.session.is_processing);
    } else {
        assert_eq!(last.role, Role::Assistant);
    }
}

#[gpui::test]
fn notification_demo_never_claims_an_existing_account_or_online_window(cx: &mut TestAppContext) {
    let (view, cx) = crate::app::navigation_coverage::mount(cx);
    view.update(cx, |app, cx| {
        let original = app.account.clone().unwrap();
        app.seed_notification_demo(cx);
        assert!(app.notification_demo.is_none());
        assert_eq!(app.account.as_ref().unwrap().api_key, original.api_key);
        app.account = None;
        // Only test the admission guard. Do not render or start services online.
        app.offline = false;
        app.seed_notification_demo(cx);
        app.offline = true;
        assert!(app.account.is_none() && app.notification_demo.is_none());
        assert_eq!(app.tab_order, [0]);
    });
}

#[gpui::test]
fn notification_cards_open_and_continue_on_the_target_tab(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    assert!(cx.debug_bounds("alert-Continue-2").is_none());
    assert!(cx.debug_bounds("alert-Reply-2").is_none());
    assert!(cx.debug_bounds("alert-Answer-2").is_some());
    assert!(cx.debug_bounds("alert-Open-3").unwrap().bottom() <= px(810.));
    tap(cx, "alert-0");
    view.read_with(cx, |app, _| check_chat(app, "session_preview_login", None));
    tap(cx, "alerts-toggle");
    tap(cx, "alert-Open-1");
    view.read_with(cx, |app, _| check_chat(app, "session_preview_build", None));
    tap(cx, "alerts-toggle");
    tap(cx, "alert-Continue-3");
    view.read_with(cx, |app, _| {
        check_chat(app, "session_preview_checks", Some("Continue"))
    });
    tap(cx, "alerts-toggle");
    tap(cx, "alerts-toggle");
    view.read_with(cx, |app, _| {
        check_chat(app, "session_preview_checks", Some("Continue"));
        assert_eq!(app.session.transcript.len(), 2);
    });
    tap(cx, "alerts-toggle");
    tap(cx, "alert-Continue-3");
    view.read_with(cx, |app, _| {
        check_chat(app, "session_preview_checks", Some("Continue"));
        assert_eq!(app.session.transcript.len(), 3);
    });
}

#[gpui::test]
fn notification_answer_is_separate_from_drafts_and_cancel(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, true);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.composer
            .update(cx, |input, cx| input.set_text("unsent draft", cx));
    });
    tap(cx, "alert-Reply-0");
    draw(cx);
    cx.simulate_input("cancel this");
    tap(cx, "alerts-toggle");
    tap(cx, "alert-Answer-2");
    draw(cx);
    view.read_with(cx, |app, cx| {
        let demo = app.notification_demo.as_ref().unwrap();
        assert_eq!(demo.page, Page::Reply(2));
        assert_eq!(demo.reply.read(cx).text(), "");
    });
    let send = cx.debug_bounds("alert-send").unwrap();
    assert!(send.bottom() <= cx.debug_bounds("sim-keyboard").unwrap().top());
    cx.simulate_input("Yes, please ✓");
    tap(cx, "alert-send");
    view.read_with(cx, |app, cx| {
        check_chat(app, "session_preview_notes", Some("Yes, please ✓"));
        assert_eq!(app.composer.read(cx).text(), "");
    });
    tap(cx, "alerts-toggle");
    tap(cx, "alert-3");
    view.read_with(cx, |app, cx| {
        check_chat(app, "session_preview_checks", None);
        assert_eq!(app.composer.read(cx).text(), "unsent draft");
    });
}

#[gpui::test]
fn notification_reply_keyboard_and_replay_after_tab_close(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1.6, true, false);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.close_tab(0, cx);
        app.device = Some((320., 568.));
        app.safe = SafeArea {
            top: 20.,
            bottom: 0.,
        };
    });
    cx.simulate_resize(gpui::size(px(320.), px(568.)));
    tap(cx, "alert-Reply-0");
    draw(cx);
    cx.simulate_input("   ");
    tap(cx, "sim-key-30");
    draw(cx);
    view.read_with(cx, |app, _| {
        assert_eq!(app.notification_demo.as_ref().unwrap().page, Page::Reply(0));
        assert_eq!(app.tab_order.len(), 3);
    });
    tap(cx, "sim-key-0");
    tap(cx, "sim-key-30");
    cx.run_until_parked();
    view.read_with(cx, |app, _| {
        check_chat(app, "session_preview_login", Some("q"))
    });
}

#[gpui::test]
fn notification_center_scrolls_and_preserves_reply_on_rotation(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(2., true, false);
    let (view, cx) = mount(cx);
    view.update(cx, |app, _| {
        app.safe = SafeArea {
            top: 20.,
            bottom: 0.,
        };
        app.device = Some((320., 568.));
    });
    cx.simulate_resize(gpui::size(px(320.), px(568.)));
    for _ in 0..28 {
        draw(cx);
        if cx
            .debug_bounds("alert-Reply-3")
            .is_some_and(|b| b.bottom() <= px(568.))
        {
            break;
        }
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: gpui::point(px(160.), px(320.)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-80.))),
            touch_phase: gpui::TouchPhase::Moved,
            modifiers: gpui::Modifiers::default(),
        });
    }
    assert!(cx.debug_bounds("alert-Reply-3").unwrap().bottom() <= px(568.));
    tap(cx, "alert-Reply-3");
    draw(cx);
    cx.simulate_input("Thanks!");
    view.update(cx, |app, _| app.device = Some((568., 320.)));
    cx.simulate_resize(gpui::size(px(568.), px(320.)));
    draw(cx);
    let send = cx.debug_bounds("alert-send").unwrap();
    assert!(send.top() >= cx.debug_bounds("alerts-toggle").unwrap().bottom());
    assert!(send.bottom() <= cx.debug_bounds("sim-keyboard").unwrap().top());
    tap(cx, "alert-send");
    view.read_with(cx, |app, _| {
        check_chat(app, "session_preview_checks", Some("Thanks!"))
    });
}
