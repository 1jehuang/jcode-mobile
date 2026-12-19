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
        ("turn_done", "JCODE_TURN", "passive", 0.2),
    ];
    assert_eq!(kinds.len(), FIXTURES.len());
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
        if level == "passive" {
            assert!(aps.get("sound").is_none());
        } else {
            assert_eq!(aps["sound"], "default");
        }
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

fn hold(cx: &mut VisualTestContext, selector: &'static str) {
    draw(cx);
    let point = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"))
        .center();
    cx.simulate_event(gpui::LongPressEvent {
        start_position: point,
        position: point,
        phase: gpui::TouchPhase::Started,
    });
    draw(cx);
}

fn check_chat(app: &MobileApp, id: &str, reply: Option<&str>) {
    assert_eq!(app.notification_demo.as_ref().unwrap().page, Page::Chat);
    assert_eq!(app.session.session_id.as_deref(), Some(id));
    assert!(app.offline && app.connection.is_none() && app.auto_send.is_none());
    assert!(app.parked.iter().all(|tab| tab.connection.is_none()));
    assert!(app.push_token.is_none() && app.live_tokens.is_empty());
    assert_eq!(app.tab_order.len(), FIXTURES.len());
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
    assert!(cx.debug_bounds("alert-Reply-0").is_none());
    assert!(cx.debug_bounds("alert-Open-3").is_none());
    assert!(cx.debug_bounds("alert-3").unwrap().bottom() <= px(810.));
    hold(cx, "alert-2");
    assert!(cx.debug_bounds("alert-Continue-2").is_none());
    assert!(cx.debug_bounds("alert-Reply-2").is_none());
    assert!(cx.debug_bounds("alert-Answer-2").is_some());
    tap(cx, "alerts-toggle");
    tap(cx, "alert-0");
    view.read_with(cx, |app, _| check_chat(app, "session_preview_login", None));
    tap(cx, "alerts-toggle");
    hold(cx, "alert-1");
    assert!(cx.debug_bounds("alert-0").is_none());
    tap(cx, "alert-Open-1");
    view.read_with(cx, |app, _| check_chat(app, "session_preview_build", None));
    tap(cx, "alerts-toggle");
    hold(cx, "alert-3");
    tap(cx, "alert-Continue-3");
    draw(cx);
    view.read_with(cx, |app, _| {
        assert_eq!(app.notification_demo.as_ref().unwrap().page, Page::Center)
    });
    assert!(cx.debug_bounds("alert-3").is_none());
    tap(cx, "alerts-toggle");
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
    tap(cx, "alerts-reset");
    hold(cx, "alert-3");
    tap(cx, "alert-Continue-3");
    tap(cx, "alerts-toggle");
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
    hold(cx, "alert-0");
    tap(cx, "alert-Reply-0");
    draw(cx);
    cx.simulate_input("cancel this");
    tap(cx, "alerts-toggle");
    hold(cx, "alert-2");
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
    view.read_with(cx, |app, _| {
        assert_eq!(app.notification_demo.as_ref().unwrap().page, Page::Center)
    });
    tap(cx, "alerts-toggle");
    view.read_with(cx, |app, cx| {
        check_chat(app, "session_preview_notes", Some("Yes, please ✓"));
        assert_eq!(app.composer.read(cx).text(), "");
    });
    tap(cx, "alerts-toggle");
    tap(cx, "alert-4");
    view.read_with(cx, |app, cx| {
        check_chat(app, "session_preview_history", None);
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
    hold(cx, "alert-0");
    tap(cx, "alert-Reply-0");
    draw(cx);
    cx.simulate_input("   ");
    tap(cx, "sim-key-30");
    draw(cx);
    view.read_with(cx, |app, _| {
        assert_eq!(app.notification_demo.as_ref().unwrap().page, Page::Reply(0));
        assert_eq!(app.tab_order.len(), FIXTURES.len() - 1);
    });
    tap(cx, "sim-key-0");
    tap(cx, "sim-key-30");
    cx.run_until_parked();
    tap(cx, "alerts-toggle");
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
            .debug_bounds("alert-4")
            .is_some_and(|b| b.bottom() <= px(494.))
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
    assert!(cx.debug_bounds("alert-4").unwrap().bottom() <= px(494.));
    hold(cx, "alert-4");
    // The full long preview now scrolls above its actions at 2x type.
    for _ in 0..24 {
        draw(cx);
        if cx
            .debug_bounds("alert-Reply-4")
            .is_some_and(|b| b.bottom() <= px(560.))
        {
            break;
        }
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: gpui::point(px(160.), px(300.)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-80.))),
            touch_phase: gpui::TouchPhase::Moved,
            modifiers: Default::default(),
        });
    }
    tap(cx, "alert-Reply-4");
    draw(cx);
    cx.simulate_input("Thanks!");
    view.update(cx, |app, _| app.device = Some((568., 320.)));
    cx.simulate_resize(gpui::size(px(568.), px(320.)));
    draw(cx);
    let send = cx.debug_bounds("alert-send").unwrap();
    assert!(send.top() >= cx.debug_bounds("alerts-toggle").unwrap().bottom());
    assert!(send.bottom() <= cx.debug_bounds("sim-keyboard").unwrap().top());
    tap(cx, "alert-send");
    tap(cx, "alerts-toggle");
    view.read_with(cx, |app, _| {
        check_chat(app, "session_preview_history", Some("Thanks!"))
    });
}

#[gpui::test]
fn notification_banners_limit_actions_and_model_suppression(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    tap(cx, "alerts-banners");
    draw(cx);
    assert!(cx.debug_bounds("alert-Reply-0").is_none());
    assert!(cx.debug_bounds("alert-0").unwrap().top() < px(75.));
    hold(cx, "alert-0");
    assert!(cx.debug_bounds("alert-Reply-0").is_some());
    assert!(cx.debug_bounds("alert-Continue-0").is_some());
    assert!(cx.debug_bounds("alert-Open-0").is_none());
    tap(cx, "alert-0");
    view.read_with(cx, |app, _| check_chat(app, "session_preview_login", None));
    tap(cx, "alerts-toggle");
    tap(cx, "alerts-banners");
    tap(cx, "banner-next");
    hold(cx, "alert-1");
    assert!(cx.debug_bounds("alert-Open-1").is_none());
    tap(cx, "banner-next");
    hold(cx, "alert-2");
    assert!(cx.debug_bounds("alert-Answer-2").is_some());
    assert!(cx.debug_bounds("alert-Open-2").is_some());
    assert!(cx.debug_bounds("alert-Continue-2").is_none());
    tap(cx, "banner-next");
    draw(cx);
    let remote = cx.debug_bounds("alert-3").unwrap();
    for _ in 0..2 {
        tap(cx, "banner-next");
        draw(cx);
        for selector in [
            "alert-0", "alert-1", "alert-2", "alert-3", "alert-4", "alert-5",
        ] {
            assert!(cx.debug_bounds(selector).is_none(), "unexpected {selector}");
        }
    }
    tap(cx, "banner-next");
    draw(cx);
    assert!(cx.debug_bounds("alert-5").unwrap().size.height < remote.size.height);
    view.read_with(cx, |app, _| {
        let samples = &app.notification_demo.as_ref().unwrap().samples;
        assert_eq!(samples[LOCAL_WAKE].session, samples[WAKE].session);
        assert_eq!(samples[LOCAL_WAKE].body, samples[WAKE].body);
        assert!(samples[LOCAL_WAKE].subtitle.is_empty());
    });
    tap(cx, "banner-back");
    tap(cx, "alerts-banners");
    tap(cx, "banner-prev");
    hold(cx, "alert-5");
    tap(cx, "alert-Continue-5");
    draw(cx);
    assert!(cx.debug_bounds("alert-3").is_some());
    assert!(cx.debug_bounds("alert-5").is_none());
    tap(cx, "alerts-toggle");
    view.read_with(cx, |app, _| {
        check_chat(app, "session_preview_checks", Some("Continue"))
    });
}

#[gpui::test]
fn notification_laptop_action_leaves_a_draft_and_never_overwrites_it(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    hold(cx, "alert-1");
    tap(cx, "alert-Continue-1");
    draw(cx);
    view.read_with(cx, |app, cx| {
        assert_eq!(app.notification_demo.as_ref().unwrap().page, Page::Center);
        assert!(app.is_local_chat() && app.connection.is_none() && app.auto_send.is_none());
        assert_eq!(app.composer.read(cx).text(), "Continue");
        assert_eq!(app.session.transcript.len(), 1);
    });
    tap(cx, "alerts-reset");
    hold(cx, "alert-1");
    tap(cx, "alert-Reply-1");
    draw(cx);
    cx.simulate_input("This must not replace my earlier draft");
    tap(cx, "alert-send");
    view.read_with(cx, |app, _| {
        assert_eq!(
            app.notification_demo.as_ref().unwrap().result,
            Some("Laptop · Kept existing draft")
        );
    });
    tap(cx, "alerts-toggle");
    view.read_with(cx, |app, cx| {
        check_chat(app, "session_preview_build", None);
        assert_eq!(app.composer.read(cx).text(), "Continue");
    });
}

#[gpui::test]
fn live_activity_rows_and_islands_route_without_sending(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    tap(cx, "alerts-live");
    draw(cx);
    let lock = cx.debug_bounds("live-lock").unwrap();
    assert!(lock.size.height <= px(160.));
    assert!(cx.debug_bounds("live-row-2").unwrap().bottom() <= lock.bottom());
    tap(cx, "live-row-1");
    view.read_with(cx, |app, _| {
        check_chat(app, "session_preview_build", None);
        assert!(app.is_local_chat());
    });
    tap(cx, "alerts-toggle");
    tap(cx, "live-tab-compact");
    hold(cx, "live-island");
    let island = cx.debug_bounds("live-island").unwrap();
    assert!(island.size.height > px(80.) && island.size.height <= px(160.));
    assert!(cx.debug_bounds("live-row-2").unwrap().top() > px(47.));
    tap(cx, "live-row-2");
    view.read_with(cx, |app, _| check_chat(app, "session_preview_login", None));
    tap(cx, "alerts-toggle");
    for id in ["live-tab-minimal", "live-tab-compact"] {
        tap(cx, id);
        draw(cx);
        assert_eq!(cx.debug_bounds("live-island").unwrap().size.height, px(36.));
        tap(cx, "live-island");
        view.read_with(cx, |app, _| check_chat(app, "session_preview_notes", None));
        tap(cx, "alerts-toggle");
    }
    tap(cx, "live-tab-banner");
    tap(cx, "live-next");
    tap(cx, "live-row-0");
    view.read_with(cx, |app, _| check_chat(app, "session_preview_checks", None));
    tap(cx, "alerts-toggle");
    tap(cx, "live-alerts");
    view.read_with(cx, |app, _| {
        assert_eq!(app.notification_demo.as_ref().unwrap().page, Page::Center)
    });
}

#[gpui::test]
fn live_workspace_uses_placement_not_urgency_and_still_opens_by_id(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    tap(cx, "alerts-live");
    draw(cx);
    assert!(
        cx.debug_bounds("live-tile-0").is_none(),
        "Cloud has no placement"
    );
    assert!(cx.debug_bounds("live-tile-1").is_some());
    for _ in 0..3 {
        tap(cx, "live-prev");
    }
    draw(cx);
    for id in ["live-tile-0", "live-tile-1", "live-tile-2"] {
        assert!(cx.debug_bounds(id).is_some(), "missing {id}");
    }
    view.read_with(cx, |app, _| {
        let state = app.notification_demo.as_ref().unwrap().live.current();
        for item in &state.items {
            let session = app
                .synced
                .sessions
                .iter()
                .find(|s| s.session_id == item.id)
                .unwrap();
            assert_eq!(item.position, session.live_layout().map(Into::into));
        }
    });
    tap(cx, "live-tab-compact");
    draw(cx);
    assert!(cx.debug_bounds("island-tile").is_some());
    hold(cx, "live-island");
    tap(cx, "live-tile-1");
    view.read_with(cx, |app, _| {
        check_chat(app, "session_preview_build", None);
        assert_eq!(
            app.laptop_tile(app.active_tab).unwrap().position.row.get(),
            2
        );
    });
    tap(cx, "alerts-toggle");
    tap(cx, "live-tab-minimal");
    draw(cx);
    assert!(cx.debug_bounds("island-tile").is_some());
    tap(cx, "live-island");
    view.read_with(cx, |app, _| {
        assert_eq!(
            app.session.session_id.as_deref(),
            Some("session_preview_tests")
        );
        assert!(app.is_local_chat() && app.auto_send.is_none());
    });
}

#[gpui::test]
fn large_type_reduces_rows_instead_of_clipping_a_link(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(2., true, true);
    let (view, cx) = mount(cx);
    tap(cx, "alerts-live");
    view.update(cx, |app, _| app.device = Some((320., 568.)));
    cx.simulate_resize(gpui::size(px(320.), px(568.)));
    for id in ["live-tab-lock", "live-tab-expanded", "live-tab-banner"] {
        tap(cx, id);
        draw(cx);
        let container = if id == "live-tab-expanded" {
            "live-island"
        } else {
            "live-lock"
        };
        let card = cx.debug_bounds(container).unwrap();
        let row = cx.debug_bounds("live-row-0").unwrap();
        assert!(card.size.height <= px(160.) && row.bottom() <= card.bottom());
        assert!(cx.debug_bounds("live-row-1").is_none());
        let count = cx.debug_bounds("live-count").unwrap();
        assert!(count.left() >= card.left() && count.right() <= card.right());
    }
}

#[gpui::test]
fn live_activity_limits_and_ended_state(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, true);
    let (view, cx) = mount(cx);
    tap(cx, "alerts-live");
    tap(cx, "live-prev");
    draw(cx);
    assert!(cx.debug_bounds("live-lock").is_some());
    assert!(cx.debug_bounds("live-row-0").is_none());
    for id in [
        "live-tab-expanded",
        "live-tab-minimal",
        "live-tab-compact",
        "live-tab-banner",
    ] {
        tap(cx, id);
        draw(cx);
        assert!(cx.debug_bounds("live-island").is_none());
        assert!(cx.debug_bounds("live-lock").is_none());
    }
    tap(cx, "live-prev");
    tap(cx, "live-tab-expanded");
    draw(cx);
    assert!(cx.debug_bounds("live-row-2").is_some());
    assert!(cx.debug_bounds("live-row-3").is_none());
    tap(cx, "live-tab-lock");
    draw(cx);
    let normal = cx.debug_bounds("live-lock").unwrap();
    assert!(normal.size.height <= px(160.));
    assert!(cx.debug_bounds("live-row-2").unwrap().bottom() <= normal.bottom());
    assert!(
        cx.debug_bounds("live-row-3").is_none(),
        "no clipped row or invisible link"
    );
    tap(cx, "live-clip");
    draw(cx);
    let lock = cx.debug_bounds("live-lock").unwrap();
    assert!(lock.size.height > px(160.));
    assert!(cx.debug_bounds("live-row-5").unwrap().bottom() < lock.bottom());
    tap(cx, "live-row-4");
    view.read_with(cx, |app, _| {
        assert_eq!(
            app.session.session_id.as_deref(),
            Some("session_preview_docs")
        );
        assert_eq!(app.session.session_title.as_deref(), Some("Update docs"));
        assert!(app.is_local_chat() && app.connection.is_none() && app.auto_send.is_none());
    });
}

#[gpui::test]
fn live_minimal_placement_and_long_alert_details(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    let collapsed = cx.debug_bounds("alert-4").unwrap();
    assert!(collapsed.bottom() <= cx.debug_bounds("alerts-live").unwrap().top());
    hold(cx, "alert-4");
    let expanded = cx.debug_bounds("alert-4").unwrap();
    assert!(expanded.size.height > collapsed.size.height);
    tap(cx, "alerts-toggle");
    tap(cx, "alerts-live");
    tap(cx, "live-tab-minimal");
    draw(cx);
    let detached = cx.debug_bounds("live-island").unwrap();
    tap(cx, "live-side");
    draw(cx);
    let attached = cx.debug_bounds("live-island").unwrap();
    assert!(attached.right() < detached.left() && attached.size.width > detached.size.width);
    hold(cx, "live-island");
    assert!(cx.debug_bounds("live-row-0").is_some());
    tap(cx, "live-tab-lock");
    draw(cx);
    let header = cx.debug_bounds("live-lock").unwrap().center();
    let position = gpui::point(
        header.x,
        cx.debug_bounds("live-lock").unwrap().top() + px(17.),
    );
    cx.simulate_event(gpui::MouseDownEvent {
        button: gpui::MouseButton::Left,
        position,
        modifiers: Default::default(),
        click_count: 1,
        first_mouse: false,
    });
    cx.simulate_event(gpui::MouseUpEvent {
        button: gpui::MouseButton::Left,
        position,
        modifiers: Default::default(),
        click_count: 1,
    });
    view.read_with(cx, |app, _| check_chat(app, "session_preview_notes", None));
}
