//! Exercise the same live inventory and GPUI paths as startup, never a cached
//! sidebar list. The one connected test uses only a loopback computer fixture.
#[path = "tab_handoff_tests.rs"]
mod handoff;
#[path = "niri_layout_gap_tests.rs"]
mod gaps;
use super::*;
use crate::app::navigation_coverage::{draw, mount, tap};
use gpui::TestAppContext;
use jcode_mobile_core::{ConnectionPhase, SessionImage, SessionState};
use serde_json::json;

fn tile(
    id: &str,
    host: &str,
    [output, workspace, column, row]: [u16; 4],
    focus: &str,
) -> SyncedSession {
    serde_json::from_value(json!({
        "source":"local", "live":true, "session_id":id, "host":host, "title":id,
        "layout":{"output":output,"workspace":workspace,"column":column,"row":row,
            "focused":focus=="focused","active":focus=="active"}
    }))
    .unwrap()
}

fn legacy() -> SyncedSession {
    serde_json::from_value(json!({"source":"local","live":true,"session_id":"legacy"})).unwrap()
}

fn desktop() -> Vec<SyncedSession> {
    vec![
        tile("other-host", "beta", [1, 1, 1, 1], ""),
        legacy(),
        tile("other-display", "alpha", [2, 1, 1, 1], "active"),
        tile("below", "alpha", [1, 1, 1, 7], ""),
        tile("right", "alpha", [1, 1, 3, 1], ""),
        tile("focused", "alpha", [1, 1, 1, 1], "focused"),
        tile("next", "alpha", [1, 65535, 65535, 65535], ""),
    ]
}

fn begin(app: &mut MobileApp, cx: &mut Context<MobileApp>) {
    app.adopt_account(app.account.clone().unwrap(), cx);
    assert!(app.waiting_for_layout());
}

fn catalog(
    app: &mut MobileApp,
    rows: Vec<SyncedSession>,
    foreground: bool,
    cx: &mut Context<MobileApp>,
) {
    let account = app.account.clone().unwrap();
    assert!(app.apply_synced_catalog(
        &account,
        app.auth_generation,
        app.synced.refresh_epoch,
        foreground,
        Ok(rows),
        cx
    ));
}

fn ids(app: &MobileApp) -> Vec<&str> {
    app.tab_order
        .iter()
        .map(|&id| {
            app.tab_session(id)
                .unwrap()
                .session_id
                .as_deref()
                .unwrap_or("-")
        })
        .collect()
}

#[gpui::test]
fn doom_scroll_ranks_fresh_computer_activity_without_waking_tabs(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let rows = |first_busy: bool, time: i64| {
            let mut first = tile("first", "alpha", [1, 1, 1, 1], "");
            let mut second = tile("second", "alpha", [1, 1, 2, 1], "");
            first.busy = first_busy;
            second.busy = !first_busy;
            first.updated_at_ms = Some(time);
            second.updated_at_ms = Some(time);
            vec![first, second]
        };
        catalog(app, rows(false, 1), false, cx);
        catalog(app, rows(true, 2), false, cx);
        app.set_doom_scroll(true, cx);
        assert_eq!(app.swipe_neighbors(), (Some(2), Some(2)));
        assert!(app.parked.iter().all(|p| p.lazy_startup));
        // Reviewing must not change the parked tabs' delivery state.
        assert!(!app.computer_session(1).unwrap().busy);
        assert!(app.computer_session(2).unwrap().busy);
    });
}

fn review_plan(status: &str) -> serde_json::Value {
    json!([{"id":"1", "content":"Pack", "status":status, "priority":"high"}])
}

#[gpui::test]
fn doom_scroll_prefers_completed_plans_on_unopened_computer_tabs(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let rows = ["idle", "cancelled", "busy", "done"]
            .into_iter()
            .enumerate()
            .map(|(i, name)| {
                let mut row = tile(name, "alpha", [1, 1, i as u16 + 1, 1], "");
                row.busy = name == "busy";
                if name != "idle" {
                    let status = if name == "cancelled" {
                        "cancelled"
                    } else {
                        "completed"
                    };
                    row.todos = Some(review_plan(status));
                    assert!(row.todo_snapshot().is_some());
                }
                row
            })
            .collect();
        catalog(app, rows, false, cx);
        app.set_doom_scroll(true, cx);
        let (previous, next) = app.swipe_neighbors();
        assert_eq!(
            app.computer_session(next.unwrap()).unwrap().session_id,
            "done"
        );
        assert_eq!(
            app.computer_session(previous.unwrap()).unwrap().session_id,
            "cancelled"
        );
        assert!(
            app.parked
                .iter()
                .all(|p| p.lazy_startup && p.session.transcript.is_empty())
        );
    });
}

fn review_touch(cx: &mut gpui::VisualTestContext, phase: gpui::TouchPhase, dy: f32) {
    crate::app::navigation_coverage::touch_at(cx, 7, phase, gpui::point(px(195.), px(360. + dy)));
}

#[gpui::test]
fn doom_scroll_follows_a_new_computer_completion_across_workspaces(cx: &mut TestAppContext) {
    use gpui::TouchPhase::*;
    let (view, cx) = mount(cx);
    let mut first = tile("first", "alpha", [1, 1, 1, 1], "");
    let idle = tile("idle", "alpha", [1, 2, 1, 1], "");
    let mut plan = tile("plan", "alpha", [1, 3, 1, 1], "");
    first.updated_at_ms = Some(1);
    plan.updated_at_ms = Some(1);
    plan.busy = true;
    plan.todos = Some(review_plan("in_progress"));
    view.update(cx, |app, cx| {
        catalog(app, vec![first.clone(), idle.clone(), plan.clone()], false, cx);
        app.set_doom_scroll(true, cx);
        assert_eq!(app.swipe_neighbors(), (Some(2), Some(1)));
    });
    draw(cx);

    // The old next tab started work. The newly finished plan now precedes idle.
    first.updated_at_ms = Some(2);
    first.busy = true;
    plan.updated_at_ms = Some(2);
    plan.busy = false;
    plan.todos = Some(review_plan("completed"));
    view.update(cx, |app, cx| {
        catalog(app, vec![first, idle, plan], false, cx);
        assert!(app.parked.iter().all(|p| p.lazy_startup));
        assert!(app.computer_session(3).unwrap().busy, "still the original seed");
    });
    draw(cx);

    // Activating the stale seed must neither bounce away nor lose the return trip.
    for (dy, to) in [(-170., 3), (-170., 2), (-170., 3), (170., 2)] {
        review_touch(cx, Started, 0.);
        review_touch(cx, Moved, dy);
        view.read_with(cx, |app, _| assert_eq!(app.swipe_target().map(|p| p.0), Some(to)));
        review_touch(cx, Ended, dy);
        draw(cx);
        view.read_with(cx, |app, _| assert_eq!(app.active_tab, to));
    }
}

#[gpui::test]
fn doom_scroll_cancels_a_held_page_when_an_open_computer_tab_goes_busy(cx: &mut TestAppContext) {
    use gpui::TouchPhase::*;
    let _settings = crate::system::settings_fixture(1., false, false);
    let (view, cx) = mount(cx);
    let mut target = tile("target", "alpha", [1, 1, 1, 1], "");
    let other = tile("other", "alpha", [1, 1, 2, 1], "");
    target.updated_at_ms = Some(1);
    view.update(cx, |app, cx| {
        catalog(app, vec![target.clone(), other.clone()], false, cx);
        app.focus_tab(1, cx);
        app.focus_tab(0, cx); // Park an opened, idle computer chat, not a lazy seed.
        app.set_doom_scroll(true, cx);
    });
    draw(cx);
    review_touch(cx, Started, 0.);
    review_touch(cx, Moved, -170.);
    assert!(cx.debug_bounds("panel-preview-1").is_some());

    target.updated_at_ms = Some(2);
    target.busy = true;
    view.update(cx, |app, cx| catalog(app, vec![target, other], false, cx));
    draw(cx);
    assert!(cx.debug_bounds("panel-preview-2").is_none());
    review_touch(cx, Moved, -230.);
    view.read_with(cx, |app, _| assert!(app.swipe_target().is_none()));
    review_touch(cx, Ended, -230.);
    assert!(cx.debug_bounds("panel-preview-2").is_none(), "no replacement on springback");
    view.read_with(cx, |app, _| {
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.swipe_neighbors(), (Some(2), Some(2)));
    });

    // Only a fresh contact may page to the replacement.
    review_touch(cx, Started, 0.);
    review_touch(cx, Moved, -170.);
    review_touch(cx, Ended, -170.);
    view.read_with(cx, |app, _| assert_eq!(app.active_tab, 2));
}

#[gpui::test]
fn crowded_header_keeps_all_workspaces_visible(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        let rows = (1..=11)
            .map(|i| tile(&format!("Chat {i}"), "alpha", [1, i, 1, 1], ""))
            .collect();
        catalog(app, rows, false, cx);
        app.close_tab(0, cx);
    });
    crate::app::navigation_coverage::check_crowded_header(&view, cx, true);
}

#[gpui::test]
fn workspace_number_matches_the_map_across_hosts_and_sparse_ids(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1.6, true, false);
    let (view, cx) = mount(cx);
    cx.simulate_resize(gpui::size(gpui::px(320.), gpui::px(720.)));
    view.update(cx, |app, cx| {
        app.device = Some((320., 720.));
        begin(app, cx);
        catalog(app, desktop(), false, cx);
    });
    draw(cx);
    let initial = cx.debug_bounds("workspace-number-1").unwrap();
    assert!(initial.right() < cx.debug_bounds("tab-mark-5").unwrap().left());
    tap(cx, "tab-mark-6");
    draw(cx);
    let number = cx.debug_bounds("workspace-number-65535").unwrap();
    assert!(cx.debug_bounds("workspace-number-1").is_none());
    assert!(number.left() > cx.debug_bounds("tab-mark-4").unwrap().right());
    assert!(number.right() < cx.debug_bounds("tab-mark-6").unwrap().left());
    assert!(number.size.width >= gpui::px(5. * 7.));
    tap(cx, "tab-mark-1");
    draw(cx);
    let other_host = cx.debug_bounds("workspace-number-1").unwrap();
    assert!(cx.debug_bounds("workspace-number-65535").is_none());
    assert!(other_host.left() > cx.debug_bounds("tab-mark-2").unwrap().right());
    assert!(other_host.right() < cx.debug_bounds("tab-mark-1").unwrap().left());
}

#[gpui::test]
fn live_tabs_follow_computer_display_workspace_column_row_and_map_hits(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        catalog(app, desktop(), false, cx);
        assert_eq!(
            ids(app),
            [
                "focused",
                "below",
                "right",
                "next",
                "other-display",
                "other-host",
                "legacy",
                "-"
            ]
        );
        assert_eq!(app.active_tab, 5);
        assert_eq!(app.tab_neighbors(), (None, Some(3)));
        assert!(app.is_local_chat() && app.connection.is_none());
        assert!(
            app.parked
                .iter()
                .all(|p| p.lazy_startup && p.connection.is_none())
        );
        assert_eq!(
            app.tab_session(0).unwrap().session_title.as_deref(),
            Some("Cloud")
        );
        assert_eq!(app.laptop_tile(2).unwrap().workspace_title(), "Workspace 1 · Display 2 · alpha");
        assert_eq!(
            app.laptop_tile(5).unwrap().description(),
            "alpha, display 1, workspace 1, column 1, row 1"
        );
    });
    draw(cx);
    assert!(cx.debug_bounds("tab-mark-5").is_some());
    assert!(cx.debug_bounds("tab-title-5").is_none());
    assert!(cx.debug_bounds("tab-workspace-5").is_none());
    assert!(cx.debug_bounds("tab-workspace-7").is_none());
    tap(cx, "tab-3");
    view.update(cx, |app, cx| {
        assert_eq!(app.active_tab, 3);
        assert_eq!(app.tab_neighbors(), (Some(5), Some(4)));
        app.composer
            .update(cx, |i, cx| i.set_text("unsubmitted", cx));
        app.map.show_for_test();
        cx.notify();
    });
    draw(cx);
    let mut card = |selector| {
        cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("absent {selector}"))
    };
    let (top, below, right) = (card("map-card-5"), card("map-card-3"), card("map-card-4"));
    assert_eq!(top.origin.x, below.origin.x);
    assert!(top.bottom() < below.top());
    assert!(top.right() < right.left());
    assert_eq!(top.top(), right.top());
    // GPUI rounds each stacked origin and height separately to device pixels.
    assert!((below.bottom() - right.bottom()).abs() <= px(0.5));
    assert!(card("map-workspace-0").bottom() <= top.top());
    // Stacking must not stretch the two smaller chat windows or turn them
    // into summary labels. The same native layout fits both sizes.
    let aspect = |b: gpui::Bounds<gpui::Pixels>| b.size.width / b.size.height;
    assert!((aspect(top) - aspect(right)).abs() < 0.025);
    assert_eq!(card("map-window-3"), card("map-window-4"));
    assert!(card("map-card-6").top() > below.bottom());
    assert!(card("map-card-2").top() > card("map-card-6").bottom());
    assert!(card("map-card-1").top() > card("map-card-2").bottom());
    assert!(card("map-card-7").top() > card("map-card-1").bottom());
    let inset = cx.debug_bounds("map-minimap").unwrap();
    assert!(inset.contains(&cx.debug_bounds("map-minimap-viewport").unwrap().center()));
    assert!(inset.contains(&cx.debug_bounds("map-mini-card-4").unwrap().center()));
    tap(cx, "map-card-4");
    view.update(cx, |app, cx| {
        assert_eq!(app.active_tab, 4);
        assert!(!app.map.open());
        app.focus_tab(3, cx);
        assert_eq!(app.composer.read(cx).text(), "unsubmitted");
        app.focus_tab(0, cx);
        assert!(!app.is_local_chat());
        assert_eq!(app.session.phase, ConnectionPhase::Connecting);
    });
}

#[gpui::test]
fn header_plus_stays_beside_the_active_window_in_chat_and_map(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    let rows = vec![
        tile("left", "laptop", [1, 2, 1, 1], ""),
        tile("middle", "laptop", [1, 2, 2, 1], "focused"),
        tile("right", "laptop", [1, 2, 3, 1], ""),
        tile("other", "laptop", [1, 3, 1, 1], ""),
    ];
    view.update(cx, |app, cx| {
        begin(app, cx);
        catalog(app, rows.clone(), false, cx);
        assert_eq!(app.active_tab, 2);
        app.composer.update(cx, |i, cx| i.set_text("keep me", cx));
    });
    tap(cx, "new-session");
    draw(cx);
    view.update(cx, |app, cx| {
        assert_eq!(app.active_tab, 5);
        assert_eq!(app.tab_neighbors(), (Some(2), Some(3)));
        assert!(app.composer.read(cx).text().is_empty());
        assert!(app.laptop_tile(5).is_none() && !app.is_local_chat());
        app.session.session_id = Some("session_exec-fresh".into());
        app.show_session_map(cx);
    });
    draw(cx);
    let number = cx.debug_bounds("map-workspace-number-2").unwrap();
    assert!(number.right() < cx.debug_bounds("map-tab-mark-1").unwrap().left());
    assert!(cx.debug_bounds("map-workspace-number-3").is_none());
    let middle = cx.debug_bounds("map-card-2").unwrap();
    let new = cx.debug_bounds("map-card-5").unwrap();
    let right = cx.debug_bounds("map-card-3").unwrap();
    assert!(middle.right() < new.left() && new.right() < right.left());
    assert_eq!(middle.top(), new.top());
    // Preview a different card without changing the insertion point.
    cx.update(|window, _| window.set_emulate_touch_from_mouse(false));
    crate::app::navigation_coverage::input(cx, gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
        position: right.center(), ..Default::default()
    }));
    assert!(cx.debug_bounds("map-ring-3").is_some());
    cx.update(|window, _| window.set_emulate_touch_from_mouse(true));
    tap(cx, "map-new-session");
    draw(cx);
    assert!(cx.debug_bounds("workspace-number-2").unwrap().right() < cx.debug_bounds("tab-mark-1").unwrap().left());
    view.update(cx, |app, cx| {
        assert!(!app.map.visible());
        assert_eq!(app.active_tab, 6);
        assert_eq!(app.session.requested_workspace, crate::app::Workspace::Execution);
        app.refresh_laptop_tiles(&rows);
        assert_eq!(app.tab_neighbors(), (Some(5), Some(3)));
        assert_eq!(app.workspace_tabs(2).collect::<Vec<_>>(), [1, 2, 5, 6, 3]);
        app.close_tab(5, cx);
        assert_eq!(app.tab_neighbors(), (Some(2), Some(3)));
        app.focus_tab(2, cx);
        assert_eq!(app.composer.read(cx).text(), "keep me");
        app.show_session_map(cx);
    });
    tap(cx, "map-add-0"); // A specific phone strip is still an explicit destination.
    view.read_with(cx, |app, _| {
        assert_eq!(app.active_tab, 7);
        assert_eq!(app.tab_neighbors(), (None, Some(0)));
    });
}

#[gpui::test]
fn paging_stops_at_workspace_edges_and_skips_interleaved_cloud_tabs(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollWheelEvent, TouchPhase::*, point};
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        catalog(app, desktop(), false, cx);
        app.new_cloud_tab(crate::app::Workspace::Discover, cx);
        assert_eq!(app.tab_order, [5, 8, 3, 4, 6, 2, 1, 7, 0]);
        assert_eq!(app.tab_neighbors(), (None, Some(7)));
        app.focus_tab(5, cx);
        assert_eq!(app.tab_neighbors(), (None, Some(3)));
    });
    draw(cx);
    for (from, dx, destination) in [
        (5, -146., Some(3)), (3, -146., Some(4)), (4, -320., None),
        (4, 156., Some(3)), (3, 151., Some(5)), (5, 230., None),
    ] {
        let event = |touch_phase, x| ScrollWheelEvent {
            position: point(px(244.), px(300.)),
            touch_phase,
            delta: ScrollDelta::Pixels(point(px(x), px(0.))),
            modifiers: Default::default(),
        };
        cx.simulate_event(event(Started, 0.));
        cx.simulate_event(event(Moved, dx));
        draw(cx);
        view.read_with(cx, |app, _| {
            assert_eq!(app.active_tab, from);
            assert_eq!(app.swipe_target().map(|p| p.0), destination);
            for &id in &app.tab_order {
                assert_eq!(app.history_preview_visible(id), Some(id) == destination);
            }
        });
        assert!(cx.debug_bounds("new-session-overscroll").is_none());
        assert!(cx.debug_bounds("panel-preview-6").is_none());
        cx.simulate_event(event(Ended, 0.));
        draw(cx);
        view.read_with(cx, |app, _| {
            assert_eq!(app.active_tab, destination.unwrap_or(from));
            assert_eq!(app.tab_order.len(), 9);
        });
    }
    view.update(cx, |app, cx| {
        app.map.show_for_test();
        cx.notify();
    });
    draw(cx);
    tap(cx, "map-card-6");
    view.update(cx, |app, cx| {
        assert_eq!(app.active_tab, 6);
        for id in [6, 2, 1] {
            app.focus_tab(id, cx);
            assert_eq!(app.tab_neighbors(), (None, None), "crossed host, display or workspace");
        }
        app.focus_tab(4, cx);
        app.close_tab(4, cx);
        assert_eq!(app.active_tab, 3, "close should stay on the same row when possible");
    });
}

#[gpui::test]
fn holding_another_workspace_for_options_does_not_focus_it(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::touch_at;
    use gpui::{TouchPhase::*, point};
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.new_tab(cx);
        app.map.set_row(1, 1);
        app.focus_tab(0, cx);
    });
    draw(cx);
    let at = cx.debug_bounds("tab-1").unwrap().center();
    touch_at(cx, 1, Started, at);
    cx.run_until_parked();
    cx.executor().advance_clock(std::time::Duration::from_millis(501));
    cx.run_until_parked();
    draw(cx);
    let jitter = at + point(px(1.), px(2.));
    touch_at(cx, 1, Moved, jitter);
    view.read_with(cx, |app, _| {
        assert!(app.feel.g.tab_options_ready());
        assert_eq!(app.active_tab, 0);
    });
    touch_at(cx, 1, Ended, jitter);
    view.read_with(cx, |app, _| {
        assert_eq!(app.tab_menu, Some(1));
        assert_eq!(app.active_tab, 0);
    });
}

#[gpui::test]
fn phone_strips_keep_their_own_order_and_add_on_the_same_row(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        for row in [2, 0, 2, 1] {
            app.new_tab(cx);
            app.map.set_row(app.active_tab, row);
        }
        assert_eq!(app.tab_neighbors(), (None, None));
        app.focus_tab(0, cx);
        assert_eq!(app.tab_neighbors(), (None, Some(2)));
        app.focus_tab(3, cx);
        assert_eq!(app.tab_neighbors(), (Some(1), None));
        app.swipe.touch_phase(gpui::TouchPhase::Started);
        assert!(app.swipe.feed(-280., 0., std::time::Instant::now()));
        app.finish_panel_lift(cx);
        assert_eq!(app.active_tab, 5);
        assert_eq!(app.map.row(5), 2);
        assert_eq!(app.tab_neighbors(), (Some(3), None));
    });
}

#[gpui::test]
fn dragging_workspace_background_reveals_other_tabs_at_the_same_zoom(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::touch_at;
    use gpui::{TouchPhase::*, point};
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        let mut rows = desktop();
        for i in 8..=36 {
            let mut row = legacy();
            row.session_id = format!("other-{i}");
            rows.push(row);
        }
        catalog(app, rows, false, cx);
        app.focus_tab(1, cx); // The last workspace has just one card above Other tabs.
    });
    draw(cx);
    // Pinch to 32% rather than fitting all 37 tabs.
    let at = |x| point(px(x), px(310.));
    touch_at(cx, 1, Started, at(100.));
    touch_at(cx, 2, Started, at(300.));
    touch_at(cx, 2, Moved, at(164.));
    touch_at(cx, 2, Ended, at(164.));
    touch_at(cx, 1, Ended, at(100.));

    let toolbar = cx.debug_bounds("map-tabs").unwrap();
    let workspace = cx.debug_bounds("map-card-1").unwrap();
    let before = cx.debug_bounds("map-card-9").unwrap();
    assert!(cx.debug_bounds("map-card-10").is_none());
    assert!(workspace.right() < px(320.));
    let start = point(px(320.), workspace.center().y);
    let end = start - point(px(220.), px(180.));
    touch_at(cx, 3, Started, start);
    touch_at(cx, 3, Moved, start - point(px(20.), px(15.)));
    touch_at(cx, 3, Moved, end);
    touch_at(cx, 3, Ended, end);

    let after = cx.debug_bounds("map-card-9").unwrap();
    assert_eq!(after.origin - before.origin, end - start);
    assert_eq!(cx.debug_bounds("map-tabs"), Some(toolbar));
    let revealed = cx.debug_bounds("map-card-10").unwrap();
    assert!((revealed.size.width - before.size.width).abs() <= px(1.));
    tap(cx, "map-card-10");
    view.read_with(cx, |app, _| {
        assert_eq!(app.session.session_id.as_deref(), Some("other-10"));
        assert!(!app.map.open());
    });
}

#[gpui::test]
fn touching_the_current_tab_keeps_focus_when_discovery_arrives(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, begin);
    tap(cx, "tab-0");
    view.update(cx, |app, cx| {
        catalog(app, desktop(), false, cx);
        assert_eq!(app.active_tab, 0);
        assert!(!app.is_local_chat());
        assert!(app.laptop_tile(5).is_some());
    });
}

#[gpui::test]
fn active_fallback_foreground_and_late_catalog_respect_user_ownership(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        let a = tile("a", "host", [1, 1, 1, 1], "");
        let b = tile("b", "host", [1, 2, 1, 1], "active");
        catalog(app, vec![a.clone(), b.clone()], false, cx);
        assert_eq!(app.session.session_id.as_deref(), Some("b"));
        catalog(
            app,
            vec![a.clone(), tile("b", "host", [1, 2, 1, 1], "")],
            true,
            cx,
        );
        assert_eq!(
            app.session.session_id.as_deref(),
            Some("b"),
            "no new focus reported"
        );
        let moved = tile("a", "host", [2, 4, 2, 1], "focused");
        app.synced.refresh_epoch += 1;
        catalog(app, vec![moved.clone(), b.clone()], true, cx);
        assert_eq!(ids(app), ["b", "a", "-"]);
        assert_eq!(app.session.session_id.as_deref(), Some("a"));
        assert_eq!(
            app.laptop_tile(app.active_tab).unwrap().workspace(),
            ("host", 2, 4)
        );
        let account = app.account.clone().unwrap();
        assert!(!app.apply_synced_catalog(
            &account,
            app.auth_generation,
            0,
            true,
            Ok(vec![a.clone(), b.clone()]),
            cx
        ));
        assert_eq!(ids(app), ["b", "a", "-"]);
        app.composer
            .update(cx, |i, cx| i.set_text("still typing", cx));
        catalog(app, vec![a.clone(), b.clone()], true, cx);
        assert_eq!(app.session.session_id.as_deref(), Some("a"));
        assert_eq!(app.composer.read(cx).text(), "still typing");
        app.close_tab(2, cx);
        let c = tile("new-client", "host", [1, 2, 1, 2], "focused");
        catalog(app, vec![b.clone(), c, a.clone()], true, cx);
        assert!(!ids(app).contains(&"b"), "closed clients stay closed");
        assert_eq!(ids(app), ["a", "new-client", "-"]);
        assert_eq!(
            app.tab_neighbors().1,
            None,
            "a new client on workspace 2 must not extend workspace 1"
        );
        assert_eq!(app.session.session_id.as_deref(), Some("a"));
        app.new_tab(cx);
        let manual = app.active_tab;
        let slot = app.tab_order.iter().position(|id| *id == manual).unwrap();
        catalog(app, vec![moved, b], true, cx);
        assert_eq!(app.active_tab, manual);
        assert_eq!(app.tab_order[slot], manual);
        assert!(app.laptop_tile(3).is_none(), "vanished layout was retained");
        app.focus_tab(1, cx);
        assert_eq!(app.composer.read(cx).text(), "still typing");
        app.sign_out(cx);
        assert!(app.laptop_tile(1).is_none());
    });
}

#[gpui::test]
fn pending_launch_never_replaces_a_draft_attachment_link_or_cloud_identity(
    cx: &mut TestAppContext,
) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        for scenario in [
            "text",
            "attachment",
            "voice",
            "send",
            "share",
            "push",
            "restored",
            "timeout",
        ] {
            begin(app, cx);
            match scenario {
                "text" => app.composer.update(cx, |i, cx| i.set_text("draft", cx)),
                "voice" => app.voice.starting = true,
                "attachment" => app
                    .attach
                    .pending
                    .push(SessionImage::new("image/jpeg", vec![1])),
                "send" => app.auto_send = Some("explicit prompt".into()),
                "share" => app.on_deep_link(
                    crate::ios_ext::DeepLink::NewDraft {
                        text: "shared draft".into(),
                    },
                    cx,
                ),
                "push" => app.open_external_session(
                    "specific-session".into(),
                    Some("explicit reply".into()),
                    cx,
                ),
                "restored" => app.session.session_id = Some("cloud-in-use".into()),
                "timeout" => app.fallback_startup_cloud(cx),
                _ => unreachable!(),
            }
            let tab = app.active_tab;
            let text = app.composer.read(cx).text().to_owned();
            let sid = app.session.session_id.clone();
            let prompt = app.auto_send.clone();
            let photos = app.attach.pending.clone();
            catalog(app, desktop(), false, cx);
            assert_eq!(app.active_tab, tab, "{scenario}");
            assert_eq!(app.session.session_id, sid, "{scenario}");
            assert_eq!(app.composer.read(cx).text(), text, "{scenario}");
            assert_eq!(app.auto_send, prompt, "{scenario}");
            assert_eq!(app.attach.pending, photos, "{scenario}");
            assert_eq!(app.voice.starting, scenario == "voice", "{scenario}");
            assert!(!app.waiting_for_layout());
        }
    });
}

#[gpui::test]
fn no_positions_keep_cloud_restore_and_manual_map_strips(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        let mut remote = tile("remote", "host", [1, 1, 1, 1], "focused");
        remote.source = "cloud".into();
        let mut expired = tile("expired", "host", [1, 1, 1, 1], "focused");
        expired.live = false;
        catalog(app, vec![legacy(), remote, expired], false, cx);
        assert!(!app.waiting_for_layout());
        assert!(!app.is_local_chat());
        assert_eq!(ids(app), ["-", "legacy"]);
        let mut cloud = SessionState::default();
        cloud.session_id = Some("restored".into());
        let restored = app.seed_startup_tab(cloud, cx).unwrap();
        app.map.set_row(restored, 3);
        app.map.show_for_test();
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("map-workspace-0").is_none());
    assert!(cx.debug_bounds("map-add-3").is_some());
    assert!(
        cx.debug_bounds("map-card-2").unwrap().top()
            > cx.debug_bounds("map-card-0").unwrap().bottom()
    );
}

#[gpui::test]
fn connected_launch_only_gets_inventory_receipts_and_focused_transcript(cx: &mut TestAppContext) {
    use std::io::{BufRead, BufReader, Write};
    use std::time::{Duration, Instant};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut seen = std::collections::HashSet::new();
        while seen.len() < 3 {
            assert!(Instant::now() < deadline, "missing sync requests: {seen:?}");
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut headers = BufReader::new(&stream).lines();
            let request = headers.next().unwrap().unwrap();
            for line in headers {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            let answer = if request.starts_with("GET /v1/mobile/sessions?limit=500&include_live=1 ") {
                json!({"sessions":[
                    {"source":"local","live":true,"session_id":"lazy","layout":{"output":1,"workspace":1,"column":1,"row":1,"active":true,"focused":false}},
                    {"source":"local","live":true,"session_id":"chosen","layout":{"output":1,"workspace":1,"column":2,"row":1,"active":false,"focused":true}}
                ]})
            } else if request.starts_with("GET /v1/mobile/sessions/chosen?") {
                json!({"session":{"source":"local","live":true,"session_id":"chosen"},
                    "messages":[{"seq":1,"role":"assistant","text":"From the computer"}],"more":false})
            } else {
                assert!(request.starts_with("GET /v1/mobile/commands?receipt=1 "), "unexpected request: {request}");
                json!({"commands":[]})
            }.to_string();
            assert!(seen.insert(request));
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len()).unwrap();
        }
    });
    cx.executor().allow_parking();
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.account.as_mut().unwrap().api_base = base;
        app.offline = false;
        app.begin_startup_local(cx);
        assert!(app.waiting_for_layout() && app.connection.is_none());
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        // Run real requests but not the two-second polling timer.
        cx.dispatcher.run_until_parked();
        if view.read_with(cx, |app, _| {
            !app.session.transcript.is_empty() && !app.synced.loading
        }) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "focused transcript never arrived"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    server.join().unwrap();
    view.update(cx, |app, _| {
        assert_eq!(app.session.session_id.as_deref(), Some("chosen"));
        assert_eq!(app.session.transcript[0].text, "From the computer");
        assert_eq!(
            app.laptop_tile(app.active_tab)
                .unwrap()
                .position
                .column
                .get(),
            2
        );
        assert!(app.connection.is_none());
        assert!(
            app.parked
                .iter()
                .all(|p| p.lazy_startup && p.connection.is_none())
        );
        app.offline = true;
        app.synced = State::default();
    });
    cx.executor().advance_clock(Duration::from_secs(4));
    cx.dispatcher.run_until_parked();
    cx.executor().forbid_parking();
}

#[gpui::test]
fn lazy_neighbour_board_is_visible_and_inert_before_focus(cx: &mut TestAppContext) {
    use gpui::{Modifiers, point};
    let (view, cx) = mount(cx);
    let mut session: SyncedSession = serde_json::from_value(json!({
        "session_id":"lazy-board", "source":"local", "live":true, "title":"Review",
        "todos":[{"id":"1","content":"Review the change","status":"in_progress","priority":"high"}]
    }))
    .unwrap();
    view.update(cx, |app, cx| {
        app.seed_startup_local(&session, cx);
        assert!(app.parked[0].session.transcript.is_empty());
        assert!(app.swipe.feed(-116., 0., std::time::Instant::now()));
        cx.notify();
    });
    draw(cx);
    let preview = cx
        .debug_bounds("preview-pinned-todos")
        .expect("next tab before history");
    assert!(cx.debug_bounds("pinned-todos").is_none());
    let spot = point(preview.left() + px(20.), preview.center().y);
    assert!(spot.x > px(0.) && spot.x < px(390.));
    cx.simulate_click(spot, Modifiers::default());
    view.update(cx, |app, cx| {
        assert!(!app.todos_expanded);
        assert_eq!(app.active_tab, 0);
        app.swipe.cancel(390., std::time::Instant::now());
        app.swipe.finish_settle();
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("preview-pinned-todos").is_none());
    assert!(cx.debug_bounds("pinned-todos").is_none());
    view.update(cx, |app, cx| {
        app.focus_tab(1, cx);
        assert_eq!(
            app.session.todo_state.as_ref().unwrap().todos[0].content,
            "Review the change"
        );
    });
    draw(cx);
    let focused = cx.debug_bounds("pinned-todos").unwrap();
    assert_eq!(preview.top(), focused.top());
    assert_eq!(preview.size, focused.size);
    view.update(cx, |app, cx| {
        app.focus_tab(0, cx);
        session.todos = Some(json!([]));
        app.refresh_laptop_tiles(&[session]);
        app.swipe = Default::default();
        assert!(app.swipe.feed(-116., 0., std::time::Instant::now()));
        cx.notify();
    });
    draw(cx);
    assert!(
        cx.debug_bounds("preview-pinned-todos").is_none(),
        "cleared board stayed in preview"
    );
}
