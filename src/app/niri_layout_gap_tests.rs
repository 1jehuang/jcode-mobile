//! Desktop map insertions share the shortcut command and inventory paths.
use super::*;
use crate::app::ios_feel::overlay_coverage::session_shortcut_tests::api;
use crate::app::navigation_coverage::input;
use crate::system::settings_fixture;
use gpui::{MouseButton, PlatformInput, point, size};
use std::time::{Duration, Instant};

#[gpui::test]
fn stack_gap_drag_and_click_starts_a_real_computer_neighbor(cx: &mut TestAppContext) {
    let _settings = settings_fixture(1., true, false);
    cx.executor().allow_parking();
    let (view, cx) = mount(cx);
    cx.simulate_resize(size(px(1280.), px(800.)));
    cx.update(|window, _| window.set_emulate_touch_from_mouse(false));
    let (base, server) = api("local_repo", "stack-gap-result", 4);
    view.update(cx, |app, cx| {
        app.device = None;
        let account = app.account.as_mut().unwrap();
        account.api_key = "action-test".into();
        account.api_base = base;
        app.composer
            .update(cx, |i, cx| i.set_text("cloud draft", cx));
        let mut parent = tile("parent", "laptop", [1, 1, 1, 1], "focused");
        parent.context.get_or_insert_default().session_actions = true;
        app.seed_startup_local(&parent, cx);
        app.seed_startup_local(&tile("below", "laptop", [1, 1, 1, 2], ""), cx);
        app.seed_startup_local(&tile("right", "laptop", [1, 1, 2, 1], ""), cx);
        app.map.show_for_test();
        cx.notify();
    });
    draw(cx);
    let start = cx.debug_bounds("map-gap-1-2").unwrap().center();
    let top = cx.debug_bounds("map-card-1").unwrap();
    let below = cx.debug_bounds("map-card-2").unwrap();
    assert!(top.bottom() < start.y && start.y < below.top());
    assert!((start.x - top.center().x).abs() <= px(1.));
    let across = cx.debug_bounds("map-gap-2-3").unwrap().center();
    assert!(below.right() < across.x && across.x < cx.debug_bounds("map-card-3").unwrap().left());
    let end = start + point(px(33.), px(25.));
    input(
        cx,
        PlatformInput::MouseDown(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: start,
            ..Default::default()
        }),
    );
    input(
        cx,
        PlatformInput::MouseMove(gpui::MouseMoveEvent {
            pressed_button: Some(MouseButton::Left),
            position: end,
            ..Default::default()
        }),
    );
    input(
        cx,
        PlatformInput::MouseUp(gpui::MouseUpEvent {
            button: MouseButton::Left,
            position: end,
            ..Default::default()
        }),
    );
    assert_eq!(cx.debug_bounds("map-gap-1-2").unwrap().center(), end);
    view.update(cx, |app, _| {
        assert!(app.map.open() && app.synced.starting_sessions.is_empty());
        app.offline = false;
    });
    tap(cx, "map-gap-1-2");
    draw(cx);
    // The loopback fixture checks the sole POST has kind local_repo and the
    // parked source's ID, then serves the receipt, lookup and transcript.
    cx.dispatcher.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(1));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !view.read_with(cx, |app, _| app.has_local_history(4)) {
        assert!(Instant::now() < deadline, "missing computer result");
        cx.dispatcher.run_until_parked();
        std::thread::sleep(Duration::from_millis(1));
    }
    server.join().unwrap();
    view.update(cx, |app, cx| {
        app.offline = true;
        assert_eq!(app.active_tab, 4);
        assert_eq!(app.session.session_id.as_deref(), Some("stack-gap-result"));
        assert!(app.is_local_chat() && app.connection.is_none());
        assert!(app.laptop_tile(4).is_none());
        assert_eq!(app.tab_neighbors(), (Some(1), Some(2)));
        assert!(app.composer.read(cx).text().is_empty());
        app.focus_tab(0, cx);
        assert_eq!(app.composer.read(cx).text(), "cloud draft");
        app.map.show_for_test();
        cx.notify();
    });
    draw(cx);
    let top = cx.debug_bounds("map-card-1").unwrap();
    let inserted = cx.debug_bounds("map-card-4").unwrap();
    let below = cx.debug_bounds("map-card-2").unwrap();
    assert_eq!(
        (top.left(), below.left()),
        (inserted.left(), inserted.left())
    );
    assert!(top.bottom() < inserted.top() && inserted.bottom() < below.top());
    assert!(cx.debug_bounds("map-gap-1-4").is_some());
    assert!(cx.debug_bounds("map-gap-4-2").is_some());
    cx.executor().forbid_parking();
}

#[gpui::test]
fn gap_placement_follows_real_windows_but_never_provides_focus(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let left = tile("left", "alpha", [1, 1, 1, 1], "focused");
    let right = tile("right", "alpha", [1, 1, 2, 1], "");
    let mut child = legacy();
    child.session_id = "child".into();
    child.host = Some("alpha".into());
    view.update(cx, |app, cx| {
        for session in [&left, &right, &child] {
            app.seed_startup_local(session, cx);
        }
        app.place_computer_tab_after(1, 3);
        app.focus_tab(3, cx);
        app.composer
            .update(cx, |i, cx| i.set_text("headless draft", cx));
        app.refresh_laptop_tiles(&[right.clone(), left.clone(), child.clone()]);
        assert_eq!(app.tab_neighbors(), (Some(1), Some(2)));
        assert!(app.laptop_tile(3).is_none());
        app.map.show_for_test();
        cx.notify();
    });
    draw(cx);
    let a = cx.debug_bounds("map-card-1").unwrap();
    let b = cx.debug_bounds("map-card-3").unwrap();
    let c = cx.debug_bounds("map-card-2").unwrap();
    assert!(a.right() < b.left() && b.right() < c.left());
    assert_eq!((a.top(), c.top()), (b.top(), b.top()));
    view.update(cx, |app, cx| {
        let below = tile("right", "alpha", [1, 1, 1, 2], "");
        app.refresh_laptop_tiles(&[left.clone(), below, child.clone()]);
        assert_eq!(app.tab_neighbors(), (Some(1), Some(2)));
        cx.notify();
    });
    draw(cx);
    let a = cx.debug_bounds("map-card-1").unwrap();
    let b = cx.debug_bounds("map-card-3").unwrap();
    let c = cx.debug_bounds("map-card-2").unwrap();
    assert!(a.bottom() < b.top() && b.bottom() < c.top());
    view.update(cx, |app, cx| {
        let moved = tile("left", "alpha", [1, 2, 1, 1], "focused");
        app.refresh_laptop_tiles(&[moved, right.clone(), child.clone()]);
        assert_eq!(app.tab_neighbors(), (Some(1), None));
        app.map.set_open(false);
        app.swipe.touch_phase(gpui::TouchPhase::Started);
        assert!(app.swipe.feed(-280., 0., Instant::now()));
        app.finish_panel_lift(cx);
        assert_eq!(app.tab_order.len(), 4, "desktop edge opened a Cloud tab");
        assert_eq!(app.active_tab, 3);
        // The child acquires a real window elsewhere. Its subsequent loss
        // must not resurrect the old placement or transfer a focus signal.
        let real = tile("child", "alpha", [2, 3, 3, 1], "");
        app.refresh_laptop_tiles(&[left.clone(), right.clone(), real]);
        assert_eq!(app.tab_neighbors(), (None, None));
        assert_eq!(app.laptop_tile(3).unwrap().workspace(), ("alpha", 2, 3));
        app.refresh_laptop_tiles(&[left, right, child]);
        assert!(app.workspace_anchor(3).is_none());
        assert_eq!(app.tab_neighbors(), (Some(0), None));
        assert!(app.can_overscroll_to_new_session());
        assert_eq!(app.active_tab, 3);
        assert_eq!(app.composer.read(cx).text(), "headless draft");
    });
}

#[gpui::test]
fn unsupported_gaps_do_not_cross_workspaces_or_fall_back_to_cloud(cx: &mut TestAppContext) {
    let _settings = settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        catalog(app, desktop(), false, cx);
        app.composer
            .update(cx, |i, cx| i.set_text("still local", cx));
    });
    for selector in ["map-gap-5-3", "map-gap-3-4", "map-gap-7-0"] {
        view.update(cx, |app, cx| app.show_session_map(cx));
        draw(cx);
        for boundary in ["map-gap-4-6", "map-gap-6-2", "map-gap-2-1", "map-gap-1-7"] {
            assert!(cx.debug_bounds(boundary).is_none(), "{boundary}");
        }
        tap(cx, selector);
        draw(cx);
        view.read_with(cx, |app, cx| {
            assert_eq!(app.tab_order, [5, 3, 4, 6, 2, 1, 7, 0]);
            assert_eq!(app.active_tab, 5);
            assert!(app.synced.starting_sessions.is_empty());
            assert!(app.synced.shortcut_sheet.is_none());
            assert_eq!(app.composer.read(cx).text(), "still local");
        });
    }
    // The opposite direction has a real Cloud source. A parked Cloud tab
    // between two computer sessions should still insert beside itself.
    cx.simulate_resize(size(px(320.), px(568.)));
    view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        let mut another = legacy();
        another.session_id = "unpositioned".into();
        app.seed_startup_local(&another, cx);
        app.map.show_for_test();
        cx.notify();
    });
    tap(cx, "map-gap-0-8");
    view.update(cx, |app, cx| {
        assert!(!app.is_local_chat());
        assert_eq!(app.active_tab, 9);
        assert_eq!(app.tab_neighbors(), (Some(0), Some(8)));
        assert!(app.synced.shortcut_sheet.is_none());
        app.focus_tab(5, cx);
        assert_eq!(app.composer.read(cx).text(), "still local");
    });
}
