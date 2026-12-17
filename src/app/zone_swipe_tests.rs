//! Where a horizontal pan starts decides what it does: the left 30% of the
//! chat pulls the session drawer open, the rest pages between tabs, and the
//! composer's input line opens the inline camera.
use super::navigation_coverage::{draw, mount, tap};
use super::*;
use gpui::{Modifiers, Pixels, Point, ScrollDelta, ScrollWheelEvent, TestAppContext, TouchPhase, VisualTestContext, point};

fn wheel(cx: &mut VisualTestContext, phase: TouchPhase, at: Point<Pixels>, dx: f32) {
    cx.simulate_event(ScrollWheelEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(dx), px(0.))),
        modifiers: Modifiers::default(),
        touch_phase: phase,
    });
    draw(cx);
}

fn two_tabs(view: &gpui::Entity<MobileApp>, cx: &mut VisualTestContext) -> (u64, u64) {
    let first = view.read_with(cx, |app, _| app.active_tab);
    view.update(cx, |app, cx| {
        app.new_tab(cx);
        cx.notify();
    });
    draw(cx);
    let second = view.read_with(cx, |app, _| app.active_tab);
    assert_ne!(first, second, "tab fixture not created");
    (first, second)
}

#[test]
fn pull_zone_is_the_left_thirty_percent() {
    use super::sidebar::in_pull_zone;
    assert!(in_pull_zone(0., 390.));
    assert!(in_pull_zone(116., 390.));
    assert!(!in_pull_zone(118., 390.));
    assert!(in_pull_zone(29., 100.) && !in_pull_zone(31., 100.));
    assert!(!in_pull_zone(389., 390.));
    assert!(!in_pull_zone(-1., 390.));
    assert!(!in_pull_zone(10., 0.));
}

#[gpui::test]
fn rightward_pan_from_left_zone_pulls_drawer_open_without_switching_tabs(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let (_, second) = two_tabs(&view, cx);
    let at = point(px(60.), px(300.));
    wheel(cx, TouchPhase::Started, at, 0.);
    wheel(cx, TouchPhase::Moved, at, 60.);
    view.read_with(cx, |app, _| {
        assert_eq!(app.drawer_pull, Some(60.), "pull did not take the travel that recognized it");
        assert!(!app.swipe.active, "left-zone pan also started a tab swipe");
        assert!(!app.drawer_open, "drawer committed before the lift");
    });
    assert!(cx.debug_bounds("drawer-scrim").is_some(), "drawer does not follow the finger");
    // The drawer now sits under the finger. The same pan keeps driving it.
    wheel(cx, TouchPhase::Moved, at, 100.);
    view.read_with(cx, |app, _| assert_eq!(app.drawer_pull, Some(160.)));
    wheel(cx, TouchPhase::Ended, at, 0.);
    view.read_with(cx, |app, _| {
        assert!(app.drawer_open, "released pull past the threshold did not open the drawer");
        assert!(app.drawer_pull.is_none() && app.pan_origin.is_none());
        assert!(app.drawer_t > 0., "drawer restarted from closed instead of the finger position");
        assert_eq!(app.active_tab, second, "drawer pull switched tabs");
    });
}

#[gpui::test]
fn short_pull_from_left_zone_slides_back_closed(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let at = point(px(40.), px(300.));
    wheel(cx, TouchPhase::Started, at, 0.);
    wheel(cx, TouchPhase::Moved, at, 40.);
    view.read_with(cx, |app, _| assert_eq!(app.drawer_pull, Some(40.)));
    wheel(cx, TouchPhase::Ended, at, 0.);
    view.read_with(cx, |app, _| {
        assert!(!app.drawer_open, "short pull opened the drawer");
        assert!(app.drawer_pull.is_none());
    });
}

#[gpui::test]
fn cancelled_pull_never_opens_the_drawer(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let at = point(px(60.), px(300.));
    wheel(cx, TouchPhase::Started, at, 0.);
    wheel(cx, TouchPhase::Moved, at, 300.);
    view.read_with(cx, |app, _| assert!(app.drawer_pull.is_some()));
    wheel(cx, TouchPhase::Cancelled, at, 0.);
    view.read_with(cx, |app, _| {
        assert!(!app.drawer_open, "cancelled pull opened the drawer");
        assert!(app.drawer_pull.is_none());
    });
}

#[gpui::test]
fn rightward_pan_from_right_zone_still_switches_tabs(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let (first, _) = two_tabs(&view, cx);
    let at = point(px(250.), px(300.));
    wheel(cx, TouchPhase::Started, at, 0.);
    wheel(cx, TouchPhase::Moved, at, 200.);
    view.read_with(cx, |app, _| {
        assert!(app.swipe.active, "right-zone pan did not start a tab swipe");
        assert!(app.drawer_pull.is_none(), "right-zone pan pulled the drawer");
    });
    wheel(cx, TouchPhase::Ended, at, 0.);
    view.read_with(cx, |app, _| {
        assert_eq!(app.active_tab, first, "right-zone swipe did not go to the previous tab");
        assert!(!app.drawer_open);
    });
}

#[gpui::test]
fn leftward_pan_from_left_zone_still_switches_tabs(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let (first, second) = two_tabs(&view, cx);
    view.update(cx, |app, cx| {
        app.focus_tab(first, cx);
        cx.notify();
    });
    draw(cx);
    let at = point(px(60.), px(300.));
    wheel(cx, TouchPhase::Started, at, 0.);
    wheel(cx, TouchPhase::Moved, at, -200.);
    view.read_with(cx, |app, _| {
        assert!(app.swipe.active && app.drawer_pull.is_none());
    });
    wheel(cx, TouchPhase::Ended, at, 0.);
    view.read_with(cx, |app, _| {
        assert_eq!(app.active_tab, second);
        assert!(!app.drawer_open);
    });
}

#[gpui::test]
fn zone_is_decided_where_the_pan_began_not_where_it_is_now(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    two_tabs(&view, cx);
    // Began on the right, drifted over the left zone before being recognized.
    wheel(cx, TouchPhase::Started, point(px(250.), px(300.)), 0.);
    wheel(cx, TouchPhase::Moved, point(px(60.), px(300.)), 200.);
    view.read_with(cx, |app, _| {
        assert!(app.swipe.active && app.drawer_pull.is_none());
    });
    wheel(cx, TouchPhase::Cancelled, point(px(60.), px(300.)), 0.);
}

#[gpui::test]
fn rightward_pan_on_input_line_opens_inline_camera_beside_the_chat(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let (_, second) = two_tabs(&view, cx);
    draw(cx);
    let at = cx.debug_bounds("composer-input").expect("composer input").center();
    wheel(cx, TouchPhase::Started, at, 0.);
    wheel(cx, TouchPhase::Moved, at, 60.);
    view.read_with(cx, |app, _| {
        assert!(app.attach.camera, "input-line swipe did not open the camera");
        assert!(!app.attach.menu, "camera swipe should skip the source menu");
        assert!(!app.swipe.active && app.drawer_pull.is_none());
    });
    wheel(cx, TouchPhase::Moved, at, 200.);
    wheel(cx, TouchPhase::Ended, at, 0.);
    view.read_with(cx, |app, _| {
        assert_eq!(app.active_tab, second, "camera swipe also switched tabs");
        assert!(!app.drawer_open);
    });
    // The viewfinder shares the screen: composer below it, transcript above.
    let pane = cx.debug_bounds("camera-pane").expect("camera pane");
    let composer = cx.debug_bounds("chat-composer").expect("composer stays visible");
    assert!(pane.size.height > px(100.) && pane.size.height < px(844. / 2.));
    assert!(pane.bottom() <= composer.top() + px(0.5), "camera covers the composer");
    assert!(pane.top() > px(100.), "camera leaves no room for the chat");
    tap(cx, "camera-close");
    view.read_with(cx, |app, _| assert!(!app.attach.camera));
    draw(cx);
    assert!(cx.debug_bounds("camera-pane").is_none());
}

#[gpui::test]
fn leaving_the_tab_closes_the_inline_camera(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let (first, _) = two_tabs(&view, cx);
    view.update(cx, |app, cx| {
        app.open_camera(cx);
        assert!(app.attach.camera);
        app.focus_tab(first, cx);
        assert!(!app.attach.camera, "camera followed the user to another tab");
        // A fresh capture is possible again.
        app.open_camera(cx);
        assert!(app.attach.camera);
    });
}

#[gpui::test]
fn keyboard_up_keeps_repository_and_compacts_route_details(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    draw(cx);
    assert!(cx.debug_bounds("chat-metadata").is_some(), "metadata row missing with the keyboard down");
    tap(cx, "composer-input");
    draw(cx);
    view.read_with(cx, |app, _| assert!(app.keyboard_up, "focusing the input did not raise the keyboard"));
    for visible in ["chat-metadata", "pill-runtime", "pill-machine", "location"] {
        assert!(cx.debug_bounds(visible).is_some(), "{visible} missing while typing");
    }
    for hidden in ["pill-model", "pill-account"] {
        assert!(cx.debug_bounds(hidden).is_none(), "{hidden} still shows under the input with the keyboard up");
    }
    assert!(cx.debug_bounds("composer-input").is_some());
    // Dismissing the keyboard brings all route details back.
    cx.update(|window, cx| window.blur(cx));
    draw(cx);
    draw(cx);
    assert!(cx.debug_bounds("pill-account").is_some(), "route row did not return");
}
