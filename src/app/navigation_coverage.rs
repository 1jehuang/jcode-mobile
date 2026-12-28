//! Offline, hit-tested navigation workflows. Fixtures never load accounts or start transport.
use super::*;
use gpui::{
    Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext, VisualTestContext,
};

pub(super) fn mount(cx: &mut TestAppContext) -> (Entity<MobileApp>, &mut VisualTestContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut app = MobileApp::new_offline(
            SafeArea {
                top: 20.,
                bottom: 0.,
            },
            window,
            cx,
        );
        app.screen = Screen::Chat;
        app.device = Some((390., 844.));
        app.account = Some(Account {
            given_name: None,
            name: None,
            api_key: "navigation-fixture".into(),
            api_base: "https://offline.invalid".into(),
            email: Some("fixture@example.test".into()),
        });
        app.session.working_dir = Some("/repo".into());
        app
    });
    cx.simulate_resize(gpui::size(px(390.), px(844.)));
    cx.update(|window, _| window.set_emulate_touch_from_mouse(true));
    (view, cx)
}

pub(super) fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

/// Headless windows bypass MobileWindow. Include its dispatch scope when
/// testing gestures that need both axes of the original contact.
pub(super) fn input(cx: &mut VisualTestContext, event: gpui::PlatformInput) {
    cx.update(|window, cx| {
        let pointer = cx.default_global::<crate::platform::PanInput>().clone();
        pointer.dispatch(event, |input| window.dispatch_event(input, cx));
        window.draw(cx).clear(cx);
    });
}

pub(super) fn touch_at(
    cx: &mut VisualTestContext,
    id: u64,
    phase: gpui::TouchPhase,
    position: gpui::Point<gpui::Pixels>,
) {
    input(cx, gpui::PlatformInput::Touch(gpui::TouchEvent {
        id: gpui::TouchId(id),
        phase,
        position,
        ..Default::default()
    }));
}

/// Raw mouse down/up is translated by GPUI into the phone touch path.
pub(super) fn tap(cx: &mut VisualTestContext, selector: &'static str) {
    draw(cx);
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing navigation control {selector}"));
    assert!(
        bounds.size.width > px(0.) && bounds.size.height > px(0.),
        "empty hit target {selector}"
    );
    let position = bounds.center();
    cx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    cx.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::default(),
        click_count: 1,
    });
}

/// Use the touch pan phases GPUI dispatches to the chat. A zero-duration
/// raw fling would consume the fixture's next tap to stop its momentum.
pub(super) fn swipe_chat(cx: &mut VisualTestContext, from_x: f32, to_x: f32) {
    use gpui::TouchPhase::{Ended, Moved, Started};
    draw(cx);
    for (touch_phase, dx) in [(Started, 0.), (Moved, to_x - from_x), (Ended, 0.)] {
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: gpui::point(px(from_x), px(300.)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(dx), px(0.))),
            modifiers: Modifiers::default(),
            touch_phase,
        });
        draw(cx);
    }
}

pub(super) fn drawer(view: &Entity<MobileApp>, cx: &mut VisualTestContext) {
    swipe_chat(cx, 20., 180.);
    // Animation time is not advanced by headless frames. Pin only the
    // presentation after the left-edge swipe has committed on lift.
    view.update(cx, |app, cx| {
        assert!(app.drawer_open);
        app.drawer_t = 1.;
        cx.notify();
    });
}

pub(super) fn swipe_drawer_tab(cx: &mut VisualTestContext, selector: &'static str) {
    use gpui::TouchPhase::*;
    draw(cx);
    let row = cx.debug_bounds(selector).unwrap();
    let start = row.center();
    let finish = start - gpui::point(px(126.), px(0.));
    touch_at(cx, 81, Started, start);
    touch_at(cx, 81, Moved, start - gpui::point(px(36.), px(0.)));
    touch_at(cx, 81, Moved, finish);
    let cue = cx.debug_bounds("drawer-close-cue").expect("swipe did not reveal the close cue");
    assert!(row.contains(&cue.center()) && cue.size.width > px(100.));
    assert_eq!(cx.debug_bounds(selector), Some(row), "row hit target moved");
    let (_, pulses) = crate::haptics::capture(|| touch_at(cx, 81, Ended, finish));
    assert_eq!(pulses, [crate::haptics::Haptic::Rigid]);
    assert!(cx.debug_bounds("drawer-close-cue").is_none());
}

#[gpui::test]
fn directory_sheet_hit_test_invalid_same_valid_and_dismiss(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    tap(cx, "location");
    view.update(cx, |app, cx| {
        assert!(app.dir_picker);
        app.dir_input
            .update(cx, |input, cx| input.set_text("   ", cx));
    });
    tap(cx, "dir-go");
    view.read_with(cx, |app, _| {
        assert!(app.dir_picker);
        assert_eq!(app.session.working_dir.as_deref(), Some("/repo"));
    });
    view.update(cx, |app, cx| {
        app.dir_input
            .update(cx, |input, cx| input.set_text(" /repo/ ", cx))
    });
    tap(cx, "dir-go");
    view.read_with(cx, |app, _| {
        assert!(!app.dir_picker);
        assert_eq!(app.tab_order, [0]);
    });
    tap(cx, "location");
    view.update(cx, |app, cx| {
        app.dir_input
            .update(cx, |input, cx| input.set_text(" /other ", cx))
    });
    tap(cx, "dir-go");
    view.read_with(cx, |app, _| {
        assert!(!app.dir_picker);
        assert_eq!(app.session.working_dir.as_deref(), Some("/other"));
        assert!(app.connection.is_none());
    });
    tap(cx, "location");
    tap(cx, "dir-dismiss");
    view.read_with(cx, |app, _| {
        assert!(!app.dir_picker)
    });
}

#[gpui::test]
fn directory_recent_row_and_start_suggestions_hit_test(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.session_list = serde_json::from_value(serde_json::json!([
            {"session_id":"session_fixture_1700000001000", "title":"Continue fixture", "status":"running", "working_dir":"/other"}
        ])).unwrap();
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("start-suggestions").is_some());
    tap(cx, "location");
    tap(cx, "dir-row-0");
    view.read_with(cx, |app, _| {
        assert_eq!(app.directory_workspace(), Workspace::Persistent);
        assert_eq!(app.session.working_dir.as_deref(), Some("/other"));
        assert!(!app.dir_picker);
    });
    // Explicitly choosing a destination leaves home, even when its chat
    // has no history. A fresh + still has access to the cached catalog.
    tap(cx, "new-session");
    tap(cx, "recent-dir-0");
    view.read_with(cx, |app, _| {
        assert_eq!(app.session.working_dir.as_deref(), Some("/other"));
        assert!(app.connection.is_none());
    });
    tap(cx, "new-session");
    draw(cx);
    assert!(cx.debug_bounds("suggested-session-0").is_none());
    assert!(cx.debug_bounds("recent-dir-0").is_some());
    view.read_with(cx, |app, _| {
        assert_eq!(app.tab_order.len(), 3);
        assert!(app.session.session_id.is_none());
        assert!(app.connection.is_none());
    });
}

#[gpui::test]
fn execution_directories_stay_on_their_workspace_through_retries(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        // Before attachment even a cached result has a specific owner.
        app.session.session_list = serde_json::from_value(serde_json::json!([
            {"session_id":"session_exec-fixture", "status":"idle", "working_dir":"/sandbox"}
        ])).unwrap();
        cx.notify();
    });
    tap(cx, "location");
    tap(cx, "dir-row-0");
    view.update(cx, |app, cx| {
        let execution = app.active_tab;
        assert_eq!(app.directory_workspace(), Workspace::Execution);
        assert_eq!(app.session.working_dir.as_deref(), Some("/sandbox"));
        app.session.phase = ConnectionPhase::Failed { reason: "offline".into() };
        app.open_original_machine(cx);
        let original = app.active_tab;
        assert_eq!(app.directory_workspace(), Workspace::Persistent);
        assert!(app.cloud_catalog(&app.session).is_empty());
        app.session.session_list = serde_json::from_value(serde_json::json!([
            {"session_id":"old-a", "status":"idle", "working_dir":"/first"},
            {"session_id":"old-b", "status":"idle", "working_dir":"/second"}
        ])).unwrap();
        app.focus_tab(execution, cx);
        app.reconnect(cx);
        assert_eq!(app.directory_workspace(), Workspace::Execution);
        assert_eq!(app.session.working_dir.as_deref(), Some("/sandbox"));
        assert_eq!(app.cloud_catalog(&app.session)[0].session_id, "session_exec-fixture");
        app.open_original_machine(cx);
        assert_eq!(app.active_tab, original, "reuse the pending original tab");
        app.reconnect(cx);
        assert_eq!(app.directory_workspace(), Workspace::Persistent);
        assert_eq!(app.tab_order.len(), 2);
    });
}

#[gpui::test]
fn old_connection_cannot_change_a_reused_tab_or_its_parked_copy(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let (old, old_rx) = unbounded();
    let (new, new_rx) = unbounded();
    let tab = view.update(cx, |app, cx| {
        app.pump(app.active_tab, old_rx, cx);
        app.session = SessionState::default();
        app.session.session_id = Some("session_exec-live".into());
        app.pump(app.active_tab, new_rx, cx);
        app.active_tab
    });
    new.unbounded_send(ConnectionOutput::Phase(ConnectionPhase::Connected)).unwrap();
    cx.run_until_parked();
    old.unbounded_send(ConnectionOutput::Phase(ConnectionPhase::Disconnected)).unwrap();
    cx.run_until_parked();
    view.update(cx, |app, cx| {
        assert_eq!(app.session.phase, ConnectionPhase::Connected);
        app.new_tab(cx);
    });
    old.unbounded_send(ConnectionOutput::Event(jcode_mobile_core::ApiEvent::Attached {
        session: serde_json::from_value(serde_json::json!({"session_id":"old", "status":"idle"})).unwrap(),
    })).unwrap();
    new.unbounded_send(ConnectionOutput::Phase(ConnectionPhase::Sleeping)).unwrap();
    cx.run_until_parked();
    view.read_with(cx, |app, _| {
        let parked = app.tab_session(tab).unwrap();
        assert_eq!(parked.phase, ConnectionPhase::Sleeping);
        assert_eq!(parked.session_id.as_deref(), Some("session_exec-live"));
    });
}

#[gpui::test]
fn header_plus_opens_one_new_tab_and_preserves_the_previous_draft(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.composer.update(cx, |input, cx| input.set_text("Keep my draft", cx));
    });
    tap(cx, "new-session");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.tab_order, [0, 1]);
        assert_eq!(app.active_tab, 1);
        assert!(!app.drawer_open && !app.dir_picker);
        assert!(app.composer.read(cx).text().is_empty());
    });
    tap(cx, "tab-0");
    view.update(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "Keep my draft");
        app.account = None;
        cx.notify();
    });
    tap(cx, "new-session");
    view.read_with(cx, |app, _| assert_eq!(app.tab_order, [0, 1]));
}

#[gpui::test]
fn header_plus_keeps_the_phone_strip_and_cloud_workspace(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.map.set_row(0, 2);
        app.session.session_id = Some("session_exec-current".into());
        app.new_tab(cx);
        app.focus_tab(0, cx);
    });
    tap(cx, "new-session");
    view.read_with(cx, |app, _| {
        assert_eq!(app.active_tab, 2);
        assert_eq!(app.tab_neighbors(), (Some(0), Some(1)));
        assert_eq!(app.map.row(2), 2);
        assert_eq!(app.session.requested_workspace, Workspace::Execution);
        assert!(app.session.session_id.is_none());
    });
}

#[gpui::test]
fn right_edge_new_session_has_no_directory_sheet_and_preserves_draft(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.composer
            .update(cx, |input, cx| input.set_text("Original draft", cx))
    });
    swipe_chat(cx, 370., 90.);
    draw(cx);
    assert!(cx.debug_bounds("dir-go").is_none());
    assert!(cx.debug_bounds("dir-input").is_none());
    view.read_with(cx, |app, _| {
        assert!(!app.dir_picker);
        assert_eq!(app.tab_order.len(), 2);
        assert!(app.session.working_dir.is_none());
        assert!(app.connection.is_none());
    });
    tap(cx, "tab-0");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.composer.read(cx).text(), "Original draft");
    });
}

#[gpui::test]
fn directory_change_with_history_opens_tab_and_preserves_conversation(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.transcript.push(TranscriptEntry {
            id: 1,
            role: Role::User,
            text: "Keep this conversation".into(),
            reasoning: String::new(),
            tool_calls: vec![],
            is_streaming: false,
            is_queued: false,
        });
        cx.notify();
    });
    tap(cx, "location");
    view.update(cx, |app, cx| {
        app.dir_input
            .update(cx, |input, cx| input.set_text("/new-repo", cx))
    });
    tap(cx, "dir-go");
    view.read_with(cx, |app, _| {
        assert_eq!(app.tab_order.len(), 2);
        assert_eq!(app.session.working_dir.as_deref(), Some("/new-repo"));
        assert!(app.session.transcript.is_empty());
        assert!(app.connection.is_none());
    });
    tap(cx, "tab-0");
    view.read_with(cx, |app, _| {
        assert_eq!(app.session.working_dir.as_deref(), Some("/repo"));
        assert_eq!(app.session.transcript[0].text, "Keep this conversation");
    });
}

#[gpui::test]
fn drawer_new_switch_close_refresh_and_account_hit_test(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.composer.update(cx, |input, cx| input.set_text("First draft", cx));
        app.device = Some((1024., 844.));
        cx.notify();
    });
    cx.simulate_resize(gpui::size(px(1024.), px(844.)));
    // These quick actions belong to the docked wide sidebar, not the phone drawer.
    tap(cx, "drawer-refresh");
    view.read_with(cx, |app, _| assert!(app.connection.is_none()));
    tap(cx, "drawer-new-thread");
    view.update(cx, |app, cx| {
        app.composer.update(cx, |input, cx| input.set_text("Second draft", cx));
        assert_eq!(app.tab_order.len(), 2);
        assert!(!app.drawer_open);
        app.drawer_t = 0.;
        app.device = Some((390., 844.));
        cx.notify();
    });
    cx.simulate_resize(gpui::size(px(390.), px(844.)));
    drawer(&view, cx);
    tap(cx, "drawer-tab-0");
    view.update(cx, |app, cx| {
        assert_eq!(app.active_tab, 0);
        assert!(!app.drawer_open);
        app.drawer_t = 0.;
        cx.notify();
    });
    drawer(&view, cx);
    swipe_drawer_tab(cx, "drawer-tab-1");
    view.read_with(cx, |app, _| {
        assert_eq!(app.tab_order, [0]);
        assert!(app.drawer_open, "close must not bubble into tab switch");
    });
    // The horizontal swipe must not leave a fling that eats the next tap.
    tap(cx, "drawer-account");
    view.read_with(cx, |app, _| {
        assert!(matches!(app.screen, Screen::Settings));
        assert!(!app.drawer_open);
        assert!(app.connection.is_none());
    });
}

#[gpui::test]
fn settings_gesture_guide_matches_left_edge_drawer_zone(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    drawer(&view, cx);
    tap(cx, "drawer-account");
    view.update(cx, |app, cx| {
        assert!(!app.drawer_open);
        app.drawer_t = 0.;
        cx.notify();
    });
    account_coverage::settle_settings_fixture(&view, cx);
    tap(cx, "gesture-guide");
    view.read_with(cx, |app, _| assert_eq!(app.settings_section, Some(settings::Section::Gestures)));
    for width in [320., 390.] {
        cx.simulate_resize(gpui::size(px(width), px(844.)));
        view.update(cx, |app, cx| {
            app.device = Some((width, 844.));
            cx.notify();
        });
        draw(cx);
        let zones = cx.debug_bounds("gesture-zones").unwrap();
        let edge = cx.debug_bounds("gesture-drawer-zone").unwrap();
        assert_eq!(edge.left(), zones.left());
        assert!(zones.left() >= px(0.) && zones.right() <= px(width));
        assert!((edge.size.width - zones.size.width * sidebar::PULL_ZONE_SHARE).abs() <= px(1.));
    }
    tap(cx, "gesture-guide");
    draw(cx);
    assert!(cx.debug_bounds("gesture-zones").is_none());
}

#[gpui::test]
fn drawer_live_first_and_search_hit_test(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        // Both past sessions are newer than every live one. Saving the older
        // past session must not move it ahead of the more recent local one.
        app.synced.sessions = serde_json::from_value(serde_json::json!([
            {"session_id":"past", "source":"local", "cwd":"/desk", "updated_at_ms":500},
            {"session_id":"live", "source":"local", "cwd":"/work", "live":true, "updated_at_ms":200}
        ]))
        .unwrap();
        app.session.session_list = serde_json::from_value(serde_json::json!([
            {"session_id":"alpha", "status":"idle", "title":"Alpha needle", "saved":true, "updated_at_ms":400},
            {"session_id":"running", "status":"running", "working_dir":"/beta", "updated_at_ms":100},
            {"session_id":"connected", "status":"idle", "user_connected":true, "working_dir":"/gamma", "updated_at_ms":300}
        ]))
        .unwrap();
        cx.notify();
    });
    drawer(&view, cx);
    draw(cx);
    assert!(cx.debug_bounds("drawer-directory-/beta").is_none());
    assert!(cx.debug_bounds("drawer-local-directory-/desk").is_none());
    let rows = [
        "drawer-session-connected",
        "drawer-local-session-live",
        "drawer-session-running",
        "drawer-local-session-past",
        "drawer-session-alpha",
    ];
    let overview = cx.debug_bounds("drawer-overview").unwrap();
    let mut bottom = overview.top();
    for selector in rows {
        let row = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"));
        assert!(row.top() >= bottom, "{selector} out of order: {row:?}");
        assert!(
            row.size.width > px(0.) && row.size.height > px(0.) && overview.contains(&row.center()),
            "{selector} not visible: {row:?} in {overview:?}"
        );
        bottom = row.bottom();
    }

    tap(cx, "drawer-search-input");
    cx.simulate_input("needle");
    draw(cx);
    for selector in rows {
        assert_eq!(
            cx.debug_bounds(selector).is_some(),
            selector == "drawer-session-alpha",
            "{selector}"
        );
    }
    tap(cx, "drawer-session-alpha");
    view.read_with(cx, |app, _| {
        assert_eq!(app.tab_order.len(), 2);
        assert_eq!(app.session.session_id.as_deref(), Some("alpha"));
        assert!(!app.drawer_open);
        assert!(app.connection.is_none());
    });
}

#[gpui::test]
fn drawer_merged_tab_close_hit_test(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.session_list = serde_json::from_value(serde_json::json!([
            {"session_id":"alpha", "status":"idle", "title":"Alpha", "working_dir":"/alpha"}
        ]))
        .unwrap();
        app.drawer_open_session("alpha".into(), cx);
        app.focus_tab(0, cx);
    });
    drawer(&view, cx);
    draw(cx);
    assert!(cx.debug_bounds("drawer-tab-close-1").is_none());
    assert!(
        cx.debug_bounds("drawer-tab-1").is_none(),
        "duplicate tab row"
    );

    swipe_drawer_tab(cx, "drawer-session-alpha");
    view.read_with(cx, |app, _| {
        assert_eq!(app.tab_order, [0]);
        assert_eq!(app.active_tab, 0);
        assert!(app.session.session_id.is_none());
        assert!(app.drawer_open, "close must not bubble into opening alpha");
        assert!(app.connection.is_none());
    });
    draw(cx);
    assert!(cx.debug_bounds("drawer-session-alpha").is_some());
    assert!(cx.debug_bounds("drawer-tab-close-1").is_none());
    assert!(cx.debug_bounds("drawer-tab-close-0").is_none());
}

#[gpui::test]
fn drawer_tab_swipe_only_closes_the_original_tab_on_lift(cx: &mut TestAppContext) {
    use gpui::TouchPhase::*;
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.session_list = serde_json::from_value(serde_json::json!([
            {"session_id":"one", "status":"idle", "updated_at_ms":2},
            {"session_id":"two", "status":"idle", "updated_at_ms":1}
        ])).unwrap();
        app.drawer_open_session("one".into(), cx);
        app.drawer_open_session("two".into(), cx);
        app.focus_tab(0, cx);
    });
    drawer(&view, cx);
    draw(cx);
    let at = cx.debug_bounds("drawer-session-one").unwrap().center();
    let pan = |cx: &mut VisualTestContext, touch_phase, x, y| {
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: at,
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(x), px(y))),
            touch_phase,
            ..Default::default()
        });
        draw(cx);
    };
    for (start, step, end) in [
        (-30., -20., Ended), (-135., 105., Ended), (-135., 0., Cancelled), (125., 0., Ended),
    ] {
        pan(cx, Started, start, 0.);
        pan(cx, Moved, step, 0.);
        pan(cx, end, 0., 0.);
        // A fling can deliver more distance and even another nonzero Ended.
        pan(cx, Moved, -140., 0.);
        pan(cx, Ended, -140., 0.);
        view.read_with(cx, |app, _| {
            assert_eq!(app.tab_order.len(), 3);
            assert!(app.drawer_open && !app.swipe.active);
            assert_eq!(app.drawer_drag, 0.);
        });
    }
    pan(cx, Started, 0., 0.);
    pan(cx, Moved, -130., 0.);
    view.update(cx, |app, cx| {
        assert_eq!(app.tab_order.len(), 3, "must wait for lift");
        app.session.session_list[1].updated_at_ms = Some(10);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("drawer-session-two").unwrap().contains(&at));
    pan(cx, Ended, 0., 0.);
    pan(cx, Moved, -140., 0.);
    pan(cx, Ended, -140., 0.);
    view.read_with(cx, |app, _| {
        assert_eq!(app.tab_order, [0, 2]);
        assert_eq!(app.active_tab, 0);
        assert!(app.drawer_open && app.drawer_tab_swipe.is_none());
    });
}

#[gpui::test]
fn docked_tab_swipe_keeps_drafts_and_cannot_close_the_last_tab(cx: &mut TestAppContext) {
    use gpui::TouchPhase::*;
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.device = Some((1024., 844.));
        app.composer.update(cx, |input, cx| input.set_text("Keep me", cx));
        app.new_tab(cx);
        app.composer.update(cx, |input, cx| input.set_text("Close this", cx));
        cx.notify();
    });
    cx.simulate_resize(gpui::size(px(1024.), px(844.)));
    swipe_drawer_tab(cx, "drawer-tab-1");
    let at = cx.debug_bounds("drawer-tab-0").unwrap().center();
    let end = at - gpui::point(px(120.), px(0.));
    touch_at(cx, 91, Started, at);
    touch_at(cx, 91, Moved, end);
    assert!(cx.debug_bounds("drawer-close-cue").is_none());
    touch_at(cx, 91, Ended, end);
    view.read_with(cx, |app, cx| {
        assert_eq!(app.tab_order, [0]);
        assert_eq!(app.composer.read(cx).text(), "Keep me");
        assert!(!app.drawer_open && !app.swipe.active);
    });
}

#[gpui::test]
fn drawer_vertical_scroll_and_history_drag_never_close_a_tab(cx: &mut TestAppContext) {
    use gpui::TouchPhase::*;
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.session_list = (0..24).map(|i| serde_json::from_value(serde_json::json!({
            "session_id":format!("item{i}"), "status":"idle", "updated_at_ms":100-i
        })).unwrap()).collect();
        app.drawer_open_session("item1".into(), cx);
        app.focus_tab(0, cx);
    });
    drawer(&view, cx);
    draw(cx);
    let at = cx.debug_bounds("drawer-session-item1").unwrap().center();
    let end = at - gpui::point(px(20.), px(85.));
    touch_at(cx, 90, Started, at);
    touch_at(cx, 90, Moved, end);
    touch_at(cx, 90, Cancelled, end);
    view.read_with(cx, |app, _| {
        assert!(app.drawer_scroll.offset().y < px(-60.));
        assert!(app.drawer_open && app.drawer_tab_swipe.is_none());
    });
    let at = cx.debug_bounds("drawer-session-item4").unwrap().center();
    let end = at - gpui::point(px(125.), px(0.));
    touch_at(cx, 91, Started, at);
    touch_at(cx, 91, Moved, end);
    touch_at(cx, 91, Ended, end);
    view.read_with(cx, |app, _| {
        assert!(!app.drawer_open, "a history-only row still drags the drawer");
        assert_eq!(app.tab_order, [0, 1]);
        assert_eq!(app.active_tab, 0);
    });
}

#[gpui::test]
fn tab_menu_switch_close_others_and_disabled_fork_hit_test(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.new_tab(cx);
        app.new_tab(cx);
        app.tab_menu = Some(0);
        cx.notify();
    });
    tap(cx, "tm-open");
    view.read_with(cx, |app, _| {
        assert_eq!(app.active_tab, 0);
        assert!(app.tab_menu.is_none());
    });
    view.update(cx, |app, cx| {
        app.tab_menu = Some(0);
        cx.notify();
    });
    tap(cx, "tm-fork");
    view.read_with(cx, |app, _| {
        assert_eq!(app.tab_order.len(), 3);
        assert!(app.tab_menu.is_some());
        assert!(app.connection.is_none());
    });
    tap(cx, "tm-others");
    view.read_with(cx, |app, _| {
        assert_eq!(app.tab_order, [0]);
        assert!(app.tab_menu.is_none());
    });
    view.update(cx, |app, cx| {
        app.tab_menu = Some(0);
        cx.notify();
    });
    tap(cx, "tm-close");
    view.read_with(cx, |app, _| assert_eq!(app.tab_order, [0]));
    tap(cx, "tm-dismiss");
    view.read_with(cx, |app, _| assert!(app.tab_menu.is_none()));
}

fn open_model(view: &Entity<MobileApp>, cx: &mut VisualTestContext) {
    tap(cx, "pill-model");
    draw(cx);
    // Settle presentation only. The model opening and selection still pass
    // through their real hit-tested controls, not direct action invocation.
    view.update(cx, |app, cx| {
        assert!(app.model_picker);
        app.feel.g.sheet_y = 0.;
        app.feel.g.edge_x = 0.;
        cx.notify();
    });
}

#[gpui::test]
fn model_picker_bare_selection_same_selection_and_dismiss_hit_test(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.model_name = Some("fixture-one".into());
        app.session.available_models = vec!["fixture-one".into(), "fixture-two".into()];
        cx.notify();
    });
    open_model(&view, cx);
    let (_, feedback) = haptics::capture(|| tap(cx, "model-row-bare-0"));
    assert!(
        feedback.is_empty(),
        "selecting the current model stays quiet"
    );
    view.read_with(cx, |app, _| assert!(!app.model_picker));
    open_model(&view, cx);
    let (_, feedback) = haptics::capture(|| tap(cx, "model-row-bare-1"));
    assert_eq!(feedback, [Haptic::Selection]);
    view.read_with(cx, |app, _| {
        assert!(!app.model_picker);
        assert!(app.connection.is_none());
    });
    open_model(&view, cx);
    tap(cx, "model-dismiss");
    view.update(cx, |app, cx| {
        // Advance to the dismissal target rather than depending on wall time.
        app.feel.g.sheet_y = app
            .feel
            .g
            .sheet
            .map_or(520., |bounds| f32::from(bounds.size.height))
            .max(1.);
        cx.notify();
    });
    draw(cx);
    view.read_with(cx, |app, _| assert!(!app.model_picker));
}

#[gpui::test]
fn model_picker_unavailable_route_is_inert_and_available_route_selects(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.routes = serde_json::from_value(serde_json::json!([
            {"model":"fixture-model", "provider":"Unavailable", "api_method":"openai-api", "available":false, "detail":"No fixture credential"},
            {"model":"fixture-model", "provider":"Available", "api_method":"openai-api", "available":true, "detail":""}
        ])).unwrap();
        cx.notify();
    });
    open_model(&view, cx);
    let (_, feedback) = haptics::capture(|| tap(cx, "model-row-route-0"));
    assert!(feedback.is_empty());
    view.read_with(cx, |app, _| assert!(app.model_picker));
    let (_, feedback) = haptics::capture(|| tap(cx, "model-row-route-1"));
    assert_eq!(feedback, [Haptic::Selection]);
    view.read_with(cx, |app, _| {
        assert!(!app.model_picker);
        assert!(app.connection.is_none());
    });
}

#[gpui::test]
fn crowded_header_fits_and_switches_all_tabs(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        for id in 1..=11 {
            app.new_tab(cx);
            app.session.session_title = Some(format!("Chat {id}"));
        }
        app.close_tab(0, cx);
    });
    check_crowded_header(&view, cx, false);
}

pub(super) fn check_crowded_header(
    view: &Entity<MobileApp>,
    cx: &mut VisualTestContext,
    positioned: bool,
) {
    for width in [320., 390.] {
        cx.simulate_resize(gpui::size(px(width), px(720.)));
        view.update(cx, |app, cx| {
            app.device = Some((width, 720.));
            cx.notify();
        });
        const TABS: [&str; 11] = ["tab-1", "tab-2", "tab-3", "tab-4", "tab-5", "tab-6",
            "tab-7", "tab-8", "tab-9", "tab-10", "tab-11"];
        const MARKS: [&str; 11] = ["tab-mark-1", "tab-mark-2", "tab-mark-3", "tab-mark-4",
            "tab-mark-5", "tab-mark-6", "tab-mark-7", "tab-mark-8", "tab-mark-9",
            "tab-mark-10", "tab-mark-11"];
        let mut original = None;
        for (focus, neighbor) in [(1, 2), (6, 7), (11, 10)] {
            view.update(cx, |app, cx| app.focus_tab(focus, cx));
            draw(cx);
            cx.executor().advance_clock(crate::tabs::WORKSPACE_SETTLE);
            cx.update(|window, cx| window.simulate_next_frame(cx));
            draw(cx);
            let viewport = cx.debug_bounds("session-tab-viewport").unwrap();
            assert!(cx.debug_bounds("menu").is_none());
            let plus = cx.debug_bounds("new-session").unwrap();
            assert_eq!(plus.size, gpui::size(px(44.), px(44.)));
            assert_eq!(viewport.right(), plus.left());
            assert_eq!(viewport.center().y, plus.center().y);
            assert!(plus.right() <= px(width) && plus.right() >= px(width - 4.));
            let targets = TABS.map(|id| cx.debug_bounds(id).unwrap());
            if !positioned {
                assert_eq!(targets, *original.get_or_insert(targets), "same workspace");
            }
            let underline = cx.debug_bounds("tab-focus").unwrap();
            let first = if positioned { focus as usize - 1 } else { 0 };
            let key = match first {
                0 => "workspace-number-1",
                5 => "workspace-number-6",
                10 => "workspace-number-11",
                _ => unreachable!(),
            };
            let number = cx.debug_bounds(key).unwrap();
            assert_eq!(number.intersect(&viewport), number);
            assert!(number.right() < cx.debug_bounds(MARKS[first]).unwrap().left());
            if first > 0 {
                assert!(number.left() > cx.debug_bounds(MARKS[first - 1]).unwrap().right());
            }
            let mut edge = viewport.left();
            for id in 1..=11 {
                let bounds = targets[id as usize - 1];
                assert_eq!(bounds.intersect(&viewport), bounds, "clipped tab {id} at {width}");
                assert!(bounds.left() >= edge && bounds.size.height >= px(44.),
                    "tab {id} at {width}: {bounds:?} after {edge:?}");
                assert!(bounds.size.width >= px(22.), "tab {id} at {width}: {bounds:?}");
                if id > 1 && !positioned {
                    assert_eq!(bounds.left(), edge, "adjacent targets in a workspace");
                }
                edge = bounds.right();
                let mark = cx.debug_bounds(MARKS[id as usize - 1]).unwrap();
                assert_eq!(mark.intersect(&bounds), mark);
                if positioned || (2..11).contains(&id) {
                    assert!((mark.center().x - bounds.center().x).abs() <= px(1.));
                }
                assert_eq!(mark.size.width, px(if positioned && id != focus { 3. } else { 6. }));
                assert_eq!(mark.size.height, px(24.), "empty chat {id}");
                if id == focus {
                    assert!(mark.bottom() < underline.top());
                    assert!((underline.center().x - mark.center().x).abs() <= px(1.));
                    assert!((number.center().y - mark.center().y).abs() <= px(1.));
                }
            }
            tap(cx, MARKS[neighbor as usize - 1]);
            view.read_with(cx, |app, _| assert_eq!(app.active_tab, neighbor));
            assert_eq!(cx.debug_bounds("session-tab-viewport"), Some(viewport));
        }
    }
}
