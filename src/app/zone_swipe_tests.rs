//! Where a horizontal pan starts decides what it does: the left 10% of the
//! chat pulls the session drawer open, the rest pages between tabs, and the
//! composer's input line opens the inline camera.
use super::navigation_coverage::{draw, drawer, mount, tap, touch_at};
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

fn phone(cx: &mut TestAppContext) -> (gpui::Entity<MobileApp>, &mut VisualTestContext) {
    let (view, cx) = mount(cx);
    // Use the native viewport, not the preview's inset 388pt screen.
    view.update(cx, |app, cx| {
        app.device = None;
        cx.notify();
    });
    draw(cx);
    view.read_with(cx, |app, _| assert_eq!(app.screen_span(), Some((0., 390.))));
    (view, cx)
}

#[test]
fn pull_zone_is_the_left_ten_percent() {
    use super::sidebar::in_pull_zone;
    assert!(in_pull_zone(0., 390.));
    assert!(in_pull_zone(38., 390.));
    assert!(!in_pull_zone(39., 390.));
    assert!(in_pull_zone(9., 100.) && !in_pull_zone(10., 100.));
    assert!(!in_pull_zone(389., 390.));
    assert!(!in_pull_zone(-1., 390.));
    assert!(!in_pull_zone(10., 0.));
}

#[gpui::test]
fn rightward_pan_from_left_zone_pulls_drawer_open_without_switching_tabs(cx: &mut TestAppContext) {
    let (view, cx) = phone(cx);
    let (_, second) = two_tabs(&view, cx);
    touch_at(cx, 1, TouchPhase::Started, point(px(38.), px(300.)));
    touch_at(cx, 1, TouchPhase::Moved, point(px(98.), px(300.)));
    view.read_with(cx, |app, _| {
        assert_eq!(app.drawer_pull, Some(60.), "pull did not take the travel that recognized it");
        assert!(!app.swipe.active, "left-zone pan also started a tab swipe");
        assert!(!app.drawer_open, "drawer committed before the lift");
    });
    assert!(cx.debug_bounds("drawer-scrim").is_some(), "drawer does not follow the finger");
    // The drawer now sits under the finger. The same pan keeps driving it.
    touch_at(cx, 1, TouchPhase::Moved, point(px(198.), px(300.)));
    view.read_with(cx, |app, _| assert_eq!(app.drawer_pull, Some(160.)));
    touch_at(cx, 1, TouchPhase::Ended, point(px(198.), px(300.)));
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
    let at = point(px(20.), px(300.));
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
    let at = point(px(20.), px(300.));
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
fn rightward_pan_at_ten_percent_switches_tabs(cx: &mut TestAppContext) {
    let (view, cx) = phone(cx);
    let (first, _) = two_tabs(&view, cx);
    touch_at(cx, 1, TouchPhase::Started, point(px(39.), px(300.)));
    touch_at(cx, 1, TouchPhase::Moved, point(px(239.), px(300.)));
    view.read_with(cx, |app, _| {
        assert!(app.swipe.active, "pan at the boundary did not start a tab swipe");
        assert!(app.drawer_pull.is_none(), "right-zone pan pulled the drawer");
    });
    touch_at(cx, 1, TouchPhase::Ended, point(px(239.), px(300.)));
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
    let at = point(px(20.), px(300.));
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
    wheel(cx, TouchPhase::Moved, point(px(20.), px(300.)), 200.);
    view.read_with(cx, |app, _| {
        assert!(app.swipe.active && app.drawer_pull.is_none());
    });
    wheel(cx, TouchPhase::Cancelled, point(px(20.), px(300.)), 0.);
}

fn drag_drawer_past_touch_origin(cx: &mut VisualTestContext) {
    draw(cx);
    // GPUI keeps hit testing at x=310 even after the first move slides the
    // panel past it. The next move and the lift land on the exposed scrim.
    touch_at(cx, 1, TouchPhase::Started, point(px(310.), px(300.)));
    touch_at(cx, 1, TouchPhase::Moved, point(px(270.), px(300.)));
    touch_at(cx, 1, TouchPhase::Moved, point(px(140.), px(300.)));
}

#[gpui::test]
fn drawer_drag_finishes_on_scrim_and_removes_overlay(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    drawer(&view, cx);
    drag_drawer_past_touch_origin(cx);
    view.read_with(cx, |app, _| assert_eq!(app.drawer_drag, -170.));
    touch_at(cx, 1, TouchPhase::Ended, point(px(140.), px(300.)));
    view.read_with(cx, |app, _| {
        assert!(!app.drawer_open && !app.drawer_finger);
        assert!(app.drawer_drag_last.is_none());
        assert_eq!(app.drawer_drag, 0.);
    });
    // Advance the animation clock, not the drawer position.
    for _ in 0..12 {
        view.update(cx, |app, cx| {
            app.drawer_last -= std::time::Duration::from_millis(50);
            cx.notify();
        });
        draw(cx);
    }
    view.read_with(cx, |app, _| assert_eq!(app.drawer_t, 0.));
    assert!(cx.debug_bounds("drawer-scrim").is_none());
    assert!(cx.debug_bounds("drawer-sessions").is_none());
}

#[gpui::test]
fn drawer_drag_cancelled_on_scrim_releases_without_closing(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    drawer(&view, cx);
    drag_drawer_past_touch_origin(cx);
    touch_at(cx, 1, TouchPhase::Cancelled, point(px(140.), px(300.)));
    view.read_with(cx, |app, _| {
        assert!(app.drawer_open && !app.drawer_finger);
        assert!(app.drawer_drag_last.is_none());
        assert_eq!(app.drawer_drag, 0.);
    });
}

#[gpui::test]
fn drawer_scrim_tap_discards_an_unfinished_pull(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let at = point(px(20.), px(300.));
    wheel(cx, TouchPhase::Started, at, 0.);
    wheel(cx, TouchPhase::Moved, at, 130.);
    view.read_with(cx, |app, _| assert_eq!(app.drawer_pull, Some(130.)));
    // A tap can dismiss a pending trackpad pull before its wheel end arrives.
    tap(cx, "drawer-scrim");
    wheel(cx, TouchPhase::Ended, at, 0.);
    view.read_with(cx, |app, _| {
        assert!(!app.drawer_open && !app.swipe.finger_down());
        assert!(app.drawer_pull.is_none() && app.drawer_pull_last.is_none());
        assert!(app.pan_origin.is_none());
    });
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
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("vm".into());
        app.session.auth_method = Some("oauth".into());
        cx.notify();
    });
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
