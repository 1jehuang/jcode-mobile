//! Raw GPUI touches exercise the same two-finger recognizer and hitboxes as
//! the phone. Draw between events: the map replaces the first hit target.
use super::*;
use crate::app::navigation_coverage::{draw, input, mount, tap, touch_at};
use crate::system::settings_fixture;
use gpui::{PlatformInput, TestAppContext, VisualTestContext, point};

fn touch(cx: &mut VisualTestContext, id: u64, phase: TouchPhase, x: f32) {
    touch_at(cx, id, phase, point(px(x), px(310.)));
}

fn pinch(cx: &mut VisualTestContext, spread: f32, end: TouchPhase) {
    touch(cx, 71, TouchPhase::Started, 120.);
    touch(cx, 72, TouchPhase::Started, 260.);
    touch(cx, 72, TouchPhase::Moved, 260. + spread / 2.);
    touch(cx, 72, TouchPhase::Moved, 260. + spread);
    touch(cx, 72, end, 260. + spread);
    touch(cx, 71, TouchPhase::Ended, 120.);
}

#[gpui::test]
fn map_keeps_the_chat_strip_and_its_tab_and_plus_targets(cx: &mut TestAppContext) {
    let _settings = settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.composer.update(cx, |i, cx| i.set_text("first", cx));
        app.new_tab(cx);
        app.map.set_row(1, 2);
        app.session.stored_transcript_bytes = 256 * 1024;
        app.composer.update(cx, |i, cx| i.set_text("second", cx));
        app.new_tab(cx);
        app.focus_tab(0, cx);
    });
    draw(cx);
    let chat = ["session-tab-viewport", "tab-0", "tab-1", "tab-2", "tab-focus", "new-session",
        "tab-mark-0", "tab-mark-1", "tab-mark-2"]
        .map(|key| cx.debug_bounds(key).unwrap());
    view.update(cx, |app, cx| app.show_session_map(cx));
    draw(cx);
    let map = ["map-tab-viewport", "map-tab-0", "map-tab-1", "map-tab-2", "map-tab-focus", "map-new-session",
        "map-tab-mark-0", "map-tab-mark-1", "map-tab-mark-2"]
        .map(|key| cx.debug_bounds(key).unwrap());
    assert_eq!(chat, map, "opening the overview must not move tab marks or hit targets");
    let number = cx.debug_bounds("map-workspace-number-1").unwrap();
    assert!(number.right() < map[6].left());
    assert!(cx.debug_bounds("map-workspace-number-3").is_none());
    let other = cx.debug_bounds("map-card-2").unwrap();
    cx.update(|window, _| window.set_emulate_touch_from_mouse(false));
    input(cx, PlatformInput::MouseMove(gpui::MouseMoveEvent {
        position: other.center(), ..Default::default()
    }));
    assert!(cx.debug_bounds("map-ring-2").is_some());
    cx.update(|window, _| window.set_emulate_touch_from_mouse(true));
    assert_eq!(cx.debug_bounds("map-tab-focus"), Some(chat[4]), "preview is not activation");
    assert_eq!(cx.debug_bounds("map-workspace-number-1"), Some(number));
    tap(cx, "map-tab-1");
    draw(cx);
    assert!(cx.debug_bounds("workspace-number-1").is_none());
    let number = cx.debug_bounds("workspace-number-3").unwrap();
    assert!(number.right() < cx.debug_bounds("tab-mark-1").unwrap().left());
    assert!(number.left() > cx.debug_bounds("tab-mark-0").unwrap().right());
    view.read_with(cx, |app, cx| {
        assert_eq!(app.active_tab, 1);
        assert!(!app.map.visible());
        assert_eq!(app.composer.read(cx).text(), "second");
    });
    assert!(cx.debug_bounds("map-minimap").is_none());
    view.update(cx, |app, cx| app.show_session_map(cx));
    tap(cx, "map-new-session");
    draw(cx);
    view.update(cx, |app, cx| {
        assert!(!app.map.visible());
        assert_eq!(app.tab_order.len(), 4);
        assert_eq!(app.map.row(app.active_tab), 2);
        assert!(app.composer.read(cx).text().is_empty());
        app.focus_tab(0, cx);
        assert_eq!(app.composer.read(cx).text(), "first");
        app.show_session_map(cx);
    });
    tap(cx, "map-tab-0");
    draw(cx);
    view.read_with(cx, |app, _| assert!(!app.map.visible() && app.active_tab == 0));
}

#[gpui::test]
fn map_inset_tracks_pinch_pan_and_cancel_without_moving_the_tabs(cx: &mut TestAppContext) {
    use TouchPhase::*;
    let _settings = settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        for _ in 0..6 { app.new_tab(cx); }
        app.focus_tab(2, cx);
    });
    draw(cx);
    pinch(cx, -70., Ended);
    let viewport = |cx: &mut VisualTestContext| cx.debug_bounds("map-minimap-viewport").unwrap();
    let first = viewport(cx);
    let inset = cx.debug_bounds("map-minimap").unwrap();
    let map = cx.debug_bounds("session-map").unwrap();
    let tabs = cx.debug_bounds("map-tabs").unwrap();
    assert!((inset.right() - map.right() + px(12.)).abs() < px(1.));
    assert!((inset.top() - tabs.bottom() - px(12.)).abs() < px(1.));
    assert!(cx.debug_bounds("map-controls").is_none());
    assert!(cx.debug_bounds("map-card-6").is_none());
    assert!(inset.contains(&cx.debug_bounds("map-mini-card-6").unwrap().center()));
    let start = map.center();
    let end = start - point(px(105.), px(84.));
    touch_at(cx, 28, Started, start);
    touch_at(cx, 28, Moved, end);
    let moved = viewport(cx);
    assert!(moved.left() > first.left() && moved.bottom() > first.bottom(), "{first:?} -> {moved:?}");
    touch_at(cx, 28, Cancelled, end);
    assert_eq!(viewport(cx), first);
    pinch(cx, -70., Ended);
    let zoomed = viewport(cx);
    assert!(zoomed.size.width > first.size.width && zoomed.size.height > first.size.height);
    assert_eq!(cx.debug_bounds("map-minimap"), Some(inset));
    assert_eq!(cx.debug_bounds("map-tabs"), Some(tabs));
    view.read_with(cx, |app, _| assert_eq!(app.active_tab, 2));
}

#[gpui::test]
fn spreading_on_a_parked_card_previews_then_opens_that_card(cx: &mut TestAppContext) {
    use TouchPhase::*;
    let _settings = settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.composer.update(cx, |i, cx| i.set_text("original", cx));
        app.new_tab(cx);
        app.map.set_row(1, 2);
        app.composer.update(cx, |i, cx| i.set_text("destination", cx));
        app.focus_tab(0, cx);
        app.show_session_map(cx);
    });
    draw(cx);
    let card = cx.debug_bounds("map-card-1").unwrap();
    let at = card.center();
    let gap = point(px(8.), px(0.));
    for phase in [Cancelled, Ended] {
        // Snap back on cancel, then exercise a real motion-enabled landing.
        let _motion = settings_fixture(1., phase == Cancelled, false);
        touch_at(cx, 41, Started, at - gap);
        touch_at(cx, 42, Started, at + gap);
        let ring = cx.debug_bounds("map-ring-1").expect("the pinch owns the ring");
        assert!(ring.contains(&at) && ring.size.width > card.size.width);
        assert_eq!(cx.debug_bounds("map-card-1"), Some(card));
        touch_at(cx, 41, Moved, at - gap * 7.);
        touch_at(cx, 42, Moved, at + gap * 7.);
        let full = cx.debug_bounds("session-map").unwrap();
        assert_eq!(cx.debug_bounds("map-card-1"), Some(full), "wrong landing preview");
        view.read_with(cx, |app, cx| {
            assert_eq!(app.active_tab, 0, "a pinch must not switch before release");
            assert_eq!(app.composer.read(cx).text(), "original");
        });
        touch_at(cx, 42, phase, at + gap * 7.);
        touch_at(cx, 41, Ended, at - gap * 7.);
        if phase == Cancelled {
            assert_eq!(cx.debug_bounds("map-card-1"), Some(card));
            assert!(cx.debug_bounds("map-ring-0").is_some());
            assert!(cx.debug_bounds("map-workspace-number-1").is_some());
            view.read_with(cx, |app, _| assert!(app.map.open() && app.active_tab == 0));
        } else {
            let mark = cx.debug_bounds("tab-mark-1").unwrap();
            assert_eq!(cx.debug_bounds("tab-focus").unwrap().center().x, mark.center().x);
            assert!(cx.debug_bounds("workspace-number-3").unwrap().right() < mark.left());
        }
    }
    view.update(cx, |app, cx| {
        assert!(!app.map.visible());
        assert_eq!(app.active_tab, 1);
        assert_eq!(app.composer.read(cx).text(), "destination");
        app.focus_tab(0, cx);
        assert_eq!(app.composer.read(cx).text(), "original");
    });
}

#[gpui::test]
fn panning_a_session_to_center_moves_the_ring_not_the_editor(cx: &mut TestAppContext) {
    use TouchPhase::*;
    let _settings = settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.new_tab(cx);
        app.focus_tab(0, cx);
        app.show_session_map(cx);
    });
    draw(cx);
    let start = cx.debug_bounds("map-card-1").unwrap().center();
    let center = cx.debug_bounds("session-map").unwrap().center() + point(px(0.), px(TOOLBAR / 2.));
    touch_at(cx, 26, Started, start);
    touch_at(cx, 26, Moved, center);
    assert!(cx.debug_bounds("map-ring-1").is_some());
    touch_at(cx, 26, Cancelled, center);
    assert!(cx.debug_bounds("map-ring-0").is_some());
    assert_eq!(cx.debug_bounds("map-card-1").unwrap().center(), start);
    touch_at(cx, 27, Started, start);
    touch_at(cx, 27, Moved, center);
    touch_at(cx, 27, Ended, center);
    let ring = cx.debug_bounds("map-ring-1").unwrap();
    assert!((ring.center() - center).magnitude() <= 1.5, "ring {ring:?} vs {center:?}");
    assert!(cx.debug_bounds("map-ring-0").is_none());
    view.read_with(cx, |app, _| assert_eq!(app.active_tab, 0));
    tap(cx, "map-card-1");
    view.read_with(cx, |app, _| assert_eq!(app.active_tab, 1));
}

#[gpui::test]
fn pointer_ring_follows_card_and_tapping_active_tab_keeps_focus(cx: &mut TestAppContext) {
    let _settings = settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    cx.update(|window, _| window.set_emulate_touch_from_mouse(false));
    view.update(cx, |app, cx| {
        app.new_tab(cx);
        app.focus_tab(0, cx);
        app.show_session_map(cx);
    });
    draw(cx);
    let card = cx.debug_bounds("map-card-1").unwrap();
    input(cx, PlatformInput::MouseMove(gpui::MouseMoveEvent {
        position: card.center(), ..Default::default()
    }));
    assert_eq!(cx.debug_bounds("map-card-1"), Some(card));
    assert!(cx.debug_bounds("map-ring-1").unwrap().contains(&card.center()));
    assert!(cx.debug_bounds("map-ring-0").is_none());
    tap(cx, "map-tab-0");
    view.read_with(cx, |app, _| assert!(!app.map.open() && app.active_tab == 0));
}

#[gpui::test]
fn first_pinch_tracks_both_axes_and_then_the_remaining_finger(cx: &mut TestAppContext) {
    use TouchPhase::*;
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.new_tab(cx);
        app.focus_tab(0, cx);
        app.composer.update(cx, |i, cx| i.set_text("unsent", cx));
    });
    let at = |x, y| point(px(x), px(y));
    let card = |cx: &mut VisualTestContext| cx.debug_bounds("map-card-0").unwrap();
    for (first, last) in [(1, 2), (2, 1)] {
        draw(cx);
        touch_at(cx, 1, Started, at(100., 330.));
        touch_at(cx, 2, Started, at(300., 330.));
        let full = card(cx);
        let focus = at(200., 330.) - full.origin;
        touch_at(cx, 1, Moved, at(116., 371.));
        touch_at(cx, 2, Moved, at(226., 371.));
        let held = card(cx);
        assert!((held.size.width - full.size.width * 0.55).abs() <= px(1.));
        let error = held.origin + focus * 0.55 - at(171., 371.);
        assert!(error.magnitude() <= 1.5, "midpoint drift: {error:?}");
        let bar = cx.debug_bounds("map-tabs").unwrap();
        // Keep both contacts down and pan diagonally at the same scale.
        let left = at(91., 318.);
        let right = at(201., 318.);
        touch_at(cx, 1, Moved, left);
        touch_at(cx, 2, Moved, right);
        let panned = card(cx);
        assert_eq!(panned.size, held.size);
        assert_eq!(panned.origin - held.origin, at(-25., -53.));
        assert_eq!(cx.debug_bounds("map-tabs"), Some(bar));
        let (a, b) = if first == 1 { (left, right) } else { (right, left) };
        touch_at(cx, first, Ended, a);
        assert_eq!(card(cx), panned);
        let drag = at(18., -40.);
        touch_at(cx, last, Moved, b + drag);
        assert_eq!(card(cx).origin - panned.origin, drag);
        touch_at(cx, last, Ended, b + drag);
        assert_eq!(card(cx).origin - panned.origin, drag);
        view.update(cx, |app, cx| {
            assert!(app.map.interactive() && !app.swipe_engaged());
            assert_eq!(app.active_tab, 0);
            assert_eq!(app.tab_order, [0, 1]);
            assert_eq!(app.composer.read(cx).text(), "unsent");
            app.map.set_open(false);
            app.map.step(1., true);
        });
    }
}

#[gpui::test]
fn card_drag_changes_direction_and_hands_off_to_pinch(cx: &mut TestAppContext) {
    use TouchPhase::*;
    let _settings = settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.new_tab(cx);
        app.focus_tab(0, cx);
        app.composer.update(cx, |i, cx| i.set_text("unsent", cx));
    });
    draw(cx);
    pinch(cx, -70., Ended);
    let card = |cx: &mut VisualTestContext| cx.debug_bounds("map-card-0").unwrap();
    let initial = card(cx);
    let start = initial.center();
    touch_at(cx, 8, Started, start);
    for delta in [point(px(-55.), px(-10.)), point(px(-25.), px(-64.))] {
        touch_at(cx, 8, Moved, start + delta);
        assert_eq!(card(cx).origin - initial.origin, delta);
    }
    let held = card(cx);
    // Adding a second finger must not roll back the pan. Cancelling just
    // the zoom should leave the user exactly where they were looking.
    let second = start + point(px(120.), px(-64.));
    touch_at(cx, 9, Started, second);
    assert_eq!(card(cx), held);
    touch_at(cx, 9, Moved, second - point(px(34.), px(0.)));
    assert!(card(cx).size.width < held.size.width);
    touch_at(cx, 9, Cancelled, second);
    touch_at(cx, 8, Ended, start);
    assert_eq!(card(cx), held);
    view.read_with(cx, |app, cx| {
        assert!(app.map.interactive() && !app.swipe_engaged());
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.composer.read(cx).text(), "unsent");
    });
    assert_eq!(held.size, initial.size);
}

#[gpui::test]
fn dragging_add_tile_at_fit_never_creates_a_tab(cx: &mut TestAppContext) {
    let _settings = settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    for emulate in [false, true] {
        cx.update(|window, _| window.set_emulate_touch_from_mouse(emulate));
        view.update(cx, |app, cx| app.show_session_map(cx));
        draw(cx);
        let tile = cx.debug_bounds("map-add-1").unwrap();
        let delta = point(px(27.), px(42.));
        let position = tile.center() + delta;
        input(cx, PlatformInput::MouseDown(gpui::MouseDownEvent {
            button: MouseButton::Left, position: tile.center(), ..Default::default()
        }));
        input(cx, PlatformInput::MouseMove(gpui::MouseMoveEvent {
            pressed_button: Some(MouseButton::Left), position, ..Default::default()
        }));
        input(cx, PlatformInput::MouseUp(gpui::MouseUpEvent {
            button: MouseButton::Left, position, ..Default::default()
        }));
        draw(cx);
        assert_eq!(cx.debug_bounds("map-add-1").unwrap().center(), position);
        view.read_with(cx, |app, _| assert_eq!(app.tab_order, [0]));
        tap(cx, "map-tab-0");
        draw(cx);
        view.read_with(cx, |app, _| assert!(!app.map.visible()));
    }
}

#[gpui::test]
fn gap_taps_use_the_parked_source_strip_and_never_borrow_a_draft(cx: &mut TestAppContext) {
    use TouchPhase::*;
    let _settings = settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.map.set_row(0, 2);
        app.composer.update(cx, |i, cx| i.set_text("repo draft", cx));
        for row in [0, 2, 2] {
            app.new_tab(cx);
            app.map.set_row(app.active_tab, row);
        }
        app.focus_tab(1, cx);
        app.composer.update(cx, |i, cx| i.set_text("elsewhere", cx));
        app.show_session_map(cx);
    });
    draw(cx);
    assert!(cx.debug_bounds("map-gap-1-0").is_none());
    let left = cx.debug_bounds("map-card-0").unwrap();
    let right = cx.debug_bounds("map-card-2").unwrap();
    let gap = cx.debug_bounds("map-gap-0-2").unwrap();
    assert!(left.right() < gap.center().x && gap.center().x < right.left());
    assert_eq!(gap.size, size(px(44.), px(44.)));
    // Just inside the card's edge is still in the enlarged + hitbox. The
    // card underneath must not be selected before (or instead of) insertion.
    let at = point(left.right() - px(3.), gap.center().y);
    touch_at(cx, 1, Started, at);
    touch_at(cx, 1, Ended, at);
    view.update(cx, |app, cx| {
        assert_eq!(app.tab_order, [0, 4, 1, 2, 3]);
        assert_eq!(app.active_tab, 4);
        assert_eq!(app.map.row(4), 2);
        assert_eq!(app.tab_neighbors(), (Some(0), Some(2)));
        assert_eq!(app.session.working_dir.as_deref(), Some("/repo"));
        assert!(app.composer.read(cx).text().is_empty());
        app.focus_tab(0, cx);
        assert_eq!(app.composer.read(cx).text(), "repo draft");
        app.focus_tab(1, cx);
        assert_eq!(app.composer.read(cx).text(), "elsewhere");
        app.show_session_map(cx);
    });
    draw(cx);
    assert!(cx.debug_bounds("map-gap-0-2").is_none());
    assert!(cx.debug_bounds("map-gap-0-4").is_some());
    assert!(cx.debug_bounds("map-gap-4-2").is_some());
    assert!(cx.debug_bounds("map-add-2").is_some());
    tap(cx, "map-gap-2-3");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.tab_order, [0, 4, 1, 2, 5, 3]);
        assert_eq!(app.active_tab, 5);
        assert_eq!(app.tab_neighbors(), (Some(2), Some(3)));
        assert!(app.session.requested_home && app.session.working_dir.is_none());
        assert!(app.synced.shortcut_sheet.is_none());
        assert!(app.composer.read(cx).text().is_empty());
    });
}

#[gpui::test]
fn a_held_gap_pans_pinches_and_continues_to_pan_without_inserting(cx: &mut TestAppContext) {
    use TouchPhase::*;
    let _settings = settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.map.set_row(0, 1);
        app.new_tab(cx);
        app.show_session_map(cx);
    });
    draw(cx);
    let gap = |cx: &mut VisualTestContext| cx.debug_bounds("map-gap-0-1").unwrap().center();
    let toolbar = cx.debug_bounds("map-tabs").unwrap();
    let start = gap(cx);
    let held = start + point(px(-27.), px(31.));
    touch_at(cx, 1, Started, start);
    touch_at(cx, 1, Moved, held);
    assert_eq!(gap(cx), held);
    let second = held + point(px(85.), px(0.));
    let spread = second + point(px(30.), px(0.));
    touch_at(cx, 2, Started, second);
    touch_at(cx, 2, Moved, spread);
    let pinched = gap(cx);
    assert!((pinched - held).magnitude() <= 1.5);
    touch_at(cx, 2, Ended, spread);
    let delta = point(px(37.), px(-49.));
    touch_at(cx, 1, Moved, held + delta);
    assert_eq!(gap(cx), pinched + delta);
    touch_at(cx, 1, Ended, held + delta);
    assert_eq!(cx.debug_bounds("map-tabs"), Some(toolbar));
    view.read_with(cx, |app, _| {
        assert_eq!(app.tab_order, [0, 1]);
        assert!(app.map.interactive() && !app.swipe_engaged());
    });
    tap(cx, "map-tab-0");
    view.read_with(cx, |app, _| assert!(!app.map.open() && app.active_tab == 0));
}

#[gpui::test]
fn wheel_pan_stops_at_canvas_edges_and_reverses_immediately(cx: &mut TestAppContext) {
    let _settings = settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| app.show_session_map(cx));
    draw(cx);
    let position = cx.debug_bounds("session-map").unwrap().center();
    let wheel = |cx: &mut VisualTestContext, delta| {
        input(cx, PlatformInput::ScrollWheel(ScrollWheelEvent {
            position, delta: gpui::ScrollDelta::Pixels(delta),
            touch_phase: TouchPhase::Moved, ..Default::default()
        }));
        cx.debug_bounds("map-card-0").unwrap()
    };
    let limit = wheel(cx, point(px(20_000.), px(20_000.)));
    assert_eq!(wheel(cx, point(px(80.), px(80.))), limit);
    let reverse = point(px(-14.), px(-31.));
    assert_eq!(wheel(cx, reverse).origin - limit.origin, reverse);
}

#[gpui::test]
fn partial_pinches_keep_the_released_scale_and_compose(cx: &mut TestAppContext) {
    let _settings = settings_fixture(1., false, false);
    let (view, cx) = mount(cx);
    draw(cx);
    touch(cx, 71, TouchPhase::Started, 120.);
    touch(cx, 72, TouchPhase::Started, 260.);
    let full = cx.debug_bounds("map-card-0").unwrap().size.width;
    // 140 points between the fingers becomes 105. No automatic trip to Fit.
    touch(cx, 72, TouchPhase::Moved, 225.);
    let held = cx.debug_bounds("map-card-0").unwrap();
    assert!((held.size.width - full * 0.75).abs() <= px(1.));
    touch(cx, 72, TouchPhase::Ended, 225.);
    touch(cx, 71, TouchPhase::Ended, 120.);
    view.update(cx, |app, _| {
        assert!(app.map.interactive());
        assert!(!app.map.step(1., false));
    });
    draw(cx);
    assert_eq!(cx.debug_bounds("map-card-0"), Some(held));
    assert!(held.top() >= cx.debug_bounds("map-tabs").unwrap().bottom());

    pinch(cx, -70., TouchPhase::Ended);
    let deeper = cx.debug_bounds("map-card-0").unwrap();
    assert!((deeper.size.width - full * 0.375).abs() <= px(1.));
    pinch(cx, 70., TouchPhase::Ended);
    let closer = cx.debug_bounds("map-card-0").unwrap();
    assert!((closer.size.width - full * 0.5625).abs() <= px(1.));
    pinch(cx, -46., TouchPhase::Cancelled);
    view.update(cx, |app, _| assert!(!app.map.step(1., false)));
    draw(cx);
    assert_eq!(cx.debug_bounds("map-card-0"), Some(closer));
    tap(cx, "map-tab-0");
    view.read_with(cx, |app, _| assert!(!app.map.open()));
}

#[gpui::test]
fn panning_partial_overview_reveals_a_chat_without_switching(cx: &mut TestAppContext) {
    let _settings = settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.composer.update(cx, |i, cx| i.set_text("keep this", cx));
        for _ in 0..5 {
            app.new_tab(cx);
        }
        app.focus_tab(0, cx);
    });
    draw(cx);
    let full = view.read_with(cx, |app, _| px(app.content_width()));
    pinch(cx, -70., TouchPhase::Ended);
    let first = cx.debug_bounds("map-card-0").unwrap();
    assert!((first.size.width - full * 0.5).abs() <= px(1.));
    assert!(cx.debug_bounds("map-card-5").is_none());
    let step = cx.debug_bounds("map-card-1").unwrap().center() - first.center();
    let start = point(px(330.), px(310.));
    for id in 1..=5 {
        touch_at(cx, id, TouchPhase::Started, start);
        touch_at(cx, id, TouchPhase::Moved, start - step);
        touch_at(cx, id, TouchPhase::Ended, start - step);
    }
    let last = cx.debug_bounds("map-card-5").unwrap();
    assert!(last.left() >= px(0.) && last.right() <= px(390.));
    assert!((last.size.width - first.size.width).abs() <= px(1.));
    view.read_with(cx, |app, cx| {
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.composer.read(cx).text(), "keep this");
    });
    tap(cx, "map-card-5");
    draw(cx);
    view.read_with(cx, |app, _| {
        assert!(!app.map.visible());
        assert_eq!(app.active_tab, 5);
    });
}

#[gpui::test]
fn raw_expand_and_contract_from_one_chat_cancel_or_return_without_a_tap(cx: &mut TestAppContext) {
    let _settings = settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    draw(cx);
    for spread in [70., -70.] {
        pinch(cx, spread, TouchPhase::Cancelled);
        view.read_with(cx, |app, _| assert!(!app.map.visible()));
        pinch(cx, spread, TouchPhase::Ended);
        let held = view.read_with(cx, |app, _| {
            assert!(app.map.interactive());
            assert!((MAP_START..1.).contains(&app.map.progress));
            app.map.progress
        });
        assert!(cx.debug_bounds("map-card-0").is_some());
        pinch(cx, -spread, TouchPhase::Cancelled);
        view.read_with(cx, |app, _| {
            assert!(app.map.interactive());
            assert_eq!(app.map.progress, held, "cancel must restore the chosen zoom");
        });
        pinch(cx, 126., TouchPhase::Ended);
        view.read_with(cx, |app, _| {
            assert!(!app.map.visible());
            assert_eq!(app.tab_order, [0]);
            assert_eq!(app.active_tab, 0);
            assert!(!app.swipe_engaged());
        });
        assert!(cx.debug_bounds("session-map").is_none());
    }
}

#[gpui::test]
fn normal_motion_follows_both_fingers_across_the_overlay_boundary(cx: &mut TestAppContext) {
    let _settings = settings_fixture(1., false, false);
    let (view, cx) = mount(cx);
    draw(cx);
    touch(cx, 71, TouchPhase::Started, 120.);
    touch(cx, 72, TouchPhase::Started, 260.);
    let full = cx.debug_bounds("map-card-0").unwrap();
    touch(cx, 72, TouchPhase::Moved, 290.);
    let midway = cx.debug_bounds("map-card-0").unwrap();
    assert!(midway.size.width < full.size.width && midway.size.height < full.size.height);
    touch(cx, 72, TouchPhase::Moved, 330.);
    touch(cx, 72, TouchPhase::Ended, 330.);
    touch(cx, 71, TouchPhase::Ended, 120.);
    let mini = cx.debug_bounds("map-card-0").unwrap();
    assert!(mini.size.width < midway.size.width && mini.size.height < midway.size.height);
    view.read_with(cx, |app, _| assert!(app.map.interactive()));
    pinch(cx, 70., TouchPhase::Ended);
    view.read_with(cx, |app, _| assert!(!app.map.visible()));
}

#[gpui::test]
fn dense_small_screen_fits_below_minimap_without_bottom_controls(cx: &mut TestAppContext) {
    let _settings = settings_fixture(1.6, true, true);
    let (view, cx) = mount(cx);
    cx.simulate_resize(gpui::size(px(320.), px(568.)));
    view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        for _ in 0..10 {
            app.new_tab(cx);
        }
        app.show_session_map(cx);
    });
    draw(cx);
    let map = cx.debug_bounds("session-map").unwrap();
    let inset = cx.debug_bounds("map-minimap").unwrap();
    assert_eq!(inset.top(), cx.debug_bounds("map-tabs").unwrap().bottom() + px(12.));
    assert_eq!(inset.right(), map.right() - px(12.));
    assert!(cx.debug_bounds("map-card-10").unwrap().top() > inset.bottom());
    assert!(cx.debug_bounds("map-add-3").unwrap().bottom() <= map.bottom());
    for key in ["map-controls", "map-prev", "map-open", "map-next", "map-done"] {
        assert!(cx.debug_bounds(key).is_none(), "unexpected {key}");
    }
    tap(cx, "map-tab-0");
    view.read_with(cx, |app, _| assert!(!app.map.open() && app.active_tab == 0));
}

#[gpui::test]
fn single_session_menu_entry_tab_card_and_add_are_hit_testable(cx: &mut TestAppContext) {
    let _settings = settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    for selector in ["map-tab-0", "map-card-0", "map-add-3"] {
        view.update(cx, |app, cx| {
            app.show_session_map(cx);
            assert!(app.map.open() && app.map.visible());
        });
        draw(cx);
        assert!(cx.debug_bounds("map-controls").is_none());
        tap(cx, selector);
        draw(cx);
        view.read_with(cx, |app, _| {
            assert!(!app.map.visible(), "{selector}");
            if selector == "map-add-3" {
                assert_eq!(app.tab_order, [0, 1]);
                assert_eq!(app.map.row(app.active_tab), 3);
            } else {
                assert_eq!(app.tab_order, [0]);
            }
        });
    }
}

#[gpui::test]
fn pinch_fits_every_window_below_the_minimap_and_card_taps_open_it(cx: &mut TestAppContext) {
    let _settings = settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.composer.update(cx, |i, cx| i.set_text("my draft", cx));
        for _ in 0..8 {
            app.new_tab(cx);
        }
        app.focus_tab(0, cx);
    });
    draw(cx);
    // Bring the fingers close enough to reach the fit limit, even with nine tabs.
    pinch(cx, -133., TouchPhase::Ended);
    assert!(cx.debug_bounds("map-fit").is_none());
    assert!(cx.debug_bounds("map-minimap-viewport").is_some());
    let first = cx.debug_bounds("map-card-0").unwrap();
    let last = cx.debug_bounds("map-card-8").unwrap();
    assert!(first.left() >= px(0.) && last.right() <= px(390.));
    assert!(last.left() > first.right());
    let inset = cx.debug_bounds("map-minimap").unwrap();
    let full = cx.debug_bounds("map-window-0").unwrap();
    macro_rules! selectors {
        ($($id:literal),*) => { [$( (concat!("map-card-", $id), concat!("map-window-", $id)) ),*] };
    }
    for (card, window) in selectors!(0, 1, 2, 3, 4, 5, 6, 7, 8) {
        let bounds = cx.debug_bounds(card).unwrap();
        let source = cx.debug_bounds(window).unwrap();
        assert_eq!(source, full);
        assert!(bounds.left() >= px(0.) && bounds.right() <= px(390.));
        assert!(bounds.top() > inset.bottom() && bounds.bottom() <= px(844.));
        assert!(bounds.size.width < full.size.width);
    }
    // The last finger left down after a pinch must not magnify the map.
    touch(cx, 84, TouchPhase::Started, 310.);
    touch(cx, 84, TouchPhase::Moved, 220.);
    touch(cx, 84, TouchPhase::Moved, 100.);
    touch(cx, 84, TouchPhase::Cancelled, 100.);
    view.read_with(cx, |app, _| {
        assert!(!app.swipe_engaged());
        assert_eq!(app.active_tab, 0);
    });
    draw(cx);
    assert_eq!(cx.debug_bounds("map-card-0"), Some(first));
    assert_eq!(cx.debug_bounds("map-card-8"), Some(last));
    view.read_with(cx, |app, cx| {
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.composer.read(cx).text(), "my draft");
    });
    tap(cx, "map-card-8");
    draw(cx);
    view.update(cx, |app, cx| {
        assert!(!app.map.visible());
        assert_eq!(app.active_tab, 8);
        app.focus_tab(0, cx);
        assert_eq!(app.composer.read(cx).text(), "my draft");
    });
}

#[test]
fn overview_eases_through_halfway_and_reverses_without_a_snap() {
    let mut state = State::default();
    for open in [true, false] {
        state.set_open(open);
        let mut frames = 0;
        loop {
            let before = state.progress;
            let more = state.step(1. / 60., false);
            let change = state.progress - before;
            assert_eq!(change > 0., open);
            assert!(change.abs() < 0.1, "abrupt jump from {before}");
            frames += 1;
            if !more {
                break;
            }
            assert!(frames < 60, "transition never settles");
        }
        assert!(frames > 8);
        assert_eq!(state.visible(), open);
    }
}

#[test]
fn cancelling_an_interrupted_transition_respects_the_original_destination() {
    let mut state = State::default();
    let ev = |phase, delta| PinchEvent {
        phase,
        delta,
        ..Default::default()
    };
    for open in [true, false] {
        state.set_open(open);
        assert!(state.step(0.01, false));
        state.pinch(&ev(TouchPhase::Started, 0.));
        state.pinch(&ev(TouchPhase::Moved, 0.4));
        state.pinch(&ev(TouchPhase::Cancelled, 0.));
        assert!(!state.step(0., true));
        assert_eq!(state.open(), open);
        assert_eq!(state.visible(), open);
        state.pinch(&ev(TouchPhase::Started, 0.));
        state.pinch(&ev(TouchPhase::Moved, -0.2));
        state.pinch(&ev(TouchPhase::Moved, 0.25));
        state.pinch(&ev(TouchPhase::Ended, 0.));
        assert_eq!(state.open(), open, "a reversal must disarm the transition");
    }
}
