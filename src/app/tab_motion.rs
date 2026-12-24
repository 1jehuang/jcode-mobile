//! Drive the fitted strip from the exposed panel. Only the top-level header
//! advances the animation. Projected map panels are settled snapshots.

use super::MobileApp;
use crate::tabs::{self, Input, Slot};
use gpui::{Context, Window};

impl MobileApp {
    pub(super) fn tab_strip_slots(
        &mut self,
        tab: u64,
        viewport: f32,
        number_width: f32,
        overview: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Vec<Slot> {
        // Keep the same animator through a map landing. Never let a card or
        // the preview cursor drive the stationary header.
        let live = tab == self.active_tab && (overview || !self.map.visible());
        let reduce = crate::system::reduce_motion();
        let input = if !live || overview || reduce {
            Input::Idle
        } else if self.swipe.dragging() {
            // Crossing zero during a reversal isn't a release.
            let (target, progress) = self.swipe_target().unwrap_or((tab, 0.));
            Input::Swipe { target, progress }
        } else if self.pressing_tab(cx) {
            Input::Press
        } else {
            Input::Idle
        };
        let rows = self
            .tab_order
            .iter()
            .map(|&id| (id, self.tab_workspace(id)))
            .collect();
        let mut slots = tabs::layout(viewport, rows, tab, number_width);
        if live
            && self.tab_motion.animate(
                &mut slots,
                viewport,
                tab,
                input,
                cx.background_executor().now(),
                reduce,
            )
        {
            window.request_animation_frame();
        }
        slots
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::navigation_coverage::{draw, mount, tap, touch_at};
    use gpui::TouchPhase::{Cancelled, Ended, Moved, Started};
    use gpui::{
        Bounds, Entity, Pixels, Point, ScrollDelta, ScrollWheelEvent, TestAppContext, TouchPhase,
        VisualTestContext, point, px,
    };
    use std::time::Duration;

    fn crowded(cx: &mut TestAppContext) -> (Entity<MobileApp>, &mut VisualTestContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            for id in 1..=10 {
                app.new_tab(cx);
                app.session.session_title = Some(format!("A long session title {id}"));
                if id == 6 {
                    app.session.stored_transcript_bytes = 128 * 1024;
                }
            }
            app.focus_tab(5, cx);
        });
        draw(cx);
        (view, cx)
    }

    fn wheel(
        cx: &mut VisualTestContext,
        position: Point<Pixels>,
        touch_phase: TouchPhase,
        dx: f32,
    ) {
        cx.simulate_event(ScrollWheelEvent {
            position,
            touch_phase,
            delta: ScrollDelta::Pixels(point(px(dx), px(0.))),
            modifiers: Default::default(),
        });
        draw(cx);
    }

    fn hits(cx: &mut VisualTestContext) -> [Bounds<Pixels>; 2] {
        ["tab-5", "tab-6"].map(|id| cx.debug_bounds(id).unwrap())
    }

    fn marks(cx: &mut VisualTestContext) -> [Bounds<Pixels>; 2] {
        ["tab-mark-5", "tab-mark-6"].map(|id| cx.debug_bounds(id).unwrap())
    }

    fn focus_x(cx: &mut VisualTestContext) -> Pixels {
        cx.debug_bounds("tab-focus").unwrap().center().x
    }

    fn advance(cx: &mut VisualTestContext, elapsed: Duration) {
        cx.executor().advance_clock(elapsed);
        cx.update(|window, cx| window.simulate_next_frame(cx));
        draw(cx);
    }

    #[gpui::test]
    fn drag_moves_focus_without_moving_hit_targets_or_jumping_on_lift(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1., false, false);
        let (view, cx) = crowded(cx);
        let panel = point(px(195.), px(260.));
        let targets = hits(cx);
        let [a, b] = marks(cx);
        let number = cx.debug_bounds("workspace-number-1").unwrap();
        assert!(number.right() < cx.debug_bounds("tab-mark-0").unwrap().left());
        let resting = cx.debug_bounds("tab-focus").unwrap().size.width;
        assert_eq!(
            a.size.height, b.size.height,
            "history does not resize a tab"
        );
        assert_eq!(a.size.width, b.size.width, "both are in the same workspace");
        wheel(cx, panel, Started, 0.);
        for i in 0..=4 {
            wheel(cx, panel, Moved, -24.);
            assert_eq!(hits(cx), targets);
            let lerp = |a: Pixels, b: Pixels| a + (b - a) * (i as f32 / 4.);
            assert!((focus_x(cx) - lerp(a.center().x, b.center().x)).abs() <= px(1.));
            assert_eq!(
                marks(cx),
                [a, b],
                "swiping within a group keeps its spacing"
            );
            assert_eq!(cx.debug_bounds("workspace-number-1"), Some(number));
            let width = cx.debug_bounds("tab-focus").unwrap().size.width;
            assert_eq!(width > resting, (1..4).contains(&i));
        }
        let landed = (marks(cx), focus_x(cx));
        view.read_with(cx, |app, _| assert_eq!(app.active_tab, 5));
        for (phase, dx) in [(Ended, 0.), (Moved, -48.), (Moved, -12.), (Ended, 0.)] {
            wheel(cx, panel, phase, dx);
            assert_eq!(hits(cx), targets);
            assert_eq!(
                (marks(cx), focus_x(cx)),
                landed,
                "lift or momentum moved focus"
            );
            view.read_with(cx, |app, _| assert_eq!(app.active_tab, 6));
            assert_eq!(cx.debug_bounds("workspace-number-1"), Some(number));
            assert_eq!(cx.debug_bounds("tab-focus").unwrap().size.width, resting);
        }
    }

    #[gpui::test]
    fn raw_touch_reversal_returns_to_the_same_pixel_on_panel_and_header(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1., false, false);
        let (view, cx) = crowded(cx);
        let initial = (marks(cx), focus_x(cx));
        let header = cx.debug_bounds("session-tab-viewport").unwrap().center();
        for (id, start) in [(1, point(px(195.), px(260.))), (2, header)] {
            touch_at(cx, id, Started, start);
            touch_at(cx, id, Moved, start - point(px(72.), px(0.)));
            let mid = marks(cx);
            if id == 1 {
                assert_eq!(mid, initial.0);
                assert!(focus_x(cx) > initial.1);
            } else {
                assert_eq!((mid, focus_x(cx)), initial, "header cannot scroll away");
            }
            touch_at(cx, id, Moved, start);
            touch_at(cx, id, Cancelled, start);
            assert_eq!((marks(cx), focus_x(cx)), initial);
        }
        view.read_with(cx, |app, _| assert_eq!(app.active_tab, 5));
    }

    #[gpui::test]
    fn tap_retargets_from_last_paint_and_header_cannot_fling_out_of_view(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1., false, false);
        let (view, cx) = crowded(cx);
        let at = cx.debug_bounds("session-tab-viewport").unwrap().center();
        let targets = hits(cx);
        let initial = focus_x(cx);
        tap(cx, "tab-6");
        draw(cx);
        assert_eq!(focus_x(cx), initial);
        advance(cx, Duration::from_millis(40));
        let mid = focus_x(cx);
        assert!(initial < mid && mid < targets[1].center().x);
        assert_eq!(hits(cx), targets);
        tap(cx, "tab-5");
        draw(cx);
        assert_eq!(focus_x(cx), mid);
        advance(cx, crate::swipe::SETTLE);
        for (phase, dx) in [
            (Started, 11.),
            (Moved, 180.),
            (Ended, 2.),
            (Moved, 12.),
            (Ended, 1.),
        ] {
            wheel(cx, at, phase, dx);
            assert_eq!(hits(cx), targets);
            assert_eq!(focus_x(cx), initial);
        }
        view.read_with(cx, |app, _| assert_eq!(app.active_tab, 5));
    }

    #[gpui::test]
    fn busy_tabs_stay_compact_and_focus_snaps_with_reduced_motion(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1.6, true, true);
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.session.session_title = Some("A long session name that would truncate".into());
            app.session.phase = jcode_mobile_core::ConnectionPhase::Connected;
            app.session.is_processing = true;
            app.session.stored_transcript_bytes = u64::MAX;
            app.new_tab(cx);
        });
        draw(cx);
        let target = cx.debug_bounds("tab-0").unwrap();
        let busy = cx.debug_bounds("tab-mark-0").unwrap();
        let selected = cx.debug_bounds("tab-mark-1").unwrap();
        assert_eq!(cx.debug_bounds("tab-flow-0"), Some(busy));
        assert!(cx.debug_bounds("tab-busy-0").is_none());
        assert!(cx.debug_bounds("tab-flow-1").is_none());
        assert_eq!(busy.size.height, selected.size.height);
        assert_eq!(busy.top(), selected.top());
        assert!(selected.size.width < target.size.width / 4.);
        assert_eq!(focus_x(cx), selected.center().x);
        tap(cx, "tab-0");
        draw(cx);
        assert_eq!(cx.debug_bounds("tab-0"), Some(target));
        assert_eq!(focus_x(cx), busy.center().x);
        assert_eq!(cx.debug_bounds("tab-mark-0"), Some(busy));
        assert_eq!(cx.debug_bounds("tab-mark-1"), Some(selected));
        assert_eq!(cx.debug_bounds("tab-flow-0"), Some(busy));
        let number = cx.debug_bounds("workspace-number-1").unwrap();
        assert!(number.right() < busy.left());
        assert!((number.center().y - busy.center().y).abs() <= px(1.));
        assert!(busy.bottom() < cx.debug_bounds("tab-focus").unwrap().top());
    }

    #[gpui::test]
    fn only_connected_processing_tabs_have_flow_in_chat_and_overview(cx: &mut TestAppContext) {
        use jcode_mobile_core::ConnectionPhase;
        let _settings = crate::system::settings_fixture(1., true, false);
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.session.phase = ConnectionPhase::Connected;
            app.session.is_processing = true;
            app.new_tab(cx);
            app.session.phase = ConnectionPhase::Disconnected;
            app.session.is_processing = true;
            app.new_tab(cx);
            app.session.phase = ConnectionPhase::Connected;
            app.session.is_processing = true;
            app.map.set_row(2, 1);
        });
        draw(cx);
        let hits = ["tab-0", "tab-1", "tab-2"].map(|id| cx.debug_bounds(id).unwrap());
        let marks =
            ["tab-mark-0", "tab-mark-1", "tab-mark-2"].map(|id| cx.debug_bounds(id).unwrap());
        assert_eq!(cx.debug_bounds("tab-flow-0"), Some(marks[0]));
        assert_eq!(cx.debug_bounds("tab-flow-2"), Some(marks[2]));
        assert!(cx.debug_bounds("tab-flow-1").is_none());
        view.update(cx, |app, cx| app.show_session_map(cx));
        draw(cx);
        assert_eq!(cx.debug_bounds("map-tab-flow-0"), Some(marks[0]));
        assert_eq!(cx.debug_bounds("map-tab-flow-2"), Some(marks[2]));
        assert!(cx.debug_bounds("map-tab-flow-1").is_none());
        tap(cx, "map-tab-2");
        view.update(cx, |app, cx| {
            app.session.is_processing = false;
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("tab-flow-2").is_none());
        assert_eq!(cx.debug_bounds("tab-mark-2"), Some(marks[2]));
        assert_eq!(
            ["tab-0", "tab-1", "tab-2"].map(|id| cx.debug_bounds(id).unwrap()),
            hits
        );
    }

    #[gpui::test]
    fn touch_during_workspace_switch_keeps_the_mark_under_the_finger(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1., false, false);
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            for _ in 1..9 {
                app.new_tab(cx);
            }
            for id in 0..9 {
                app.map.set_row(id, id as usize / 4);
            }
            app.focus_tab(0, cx);
        });
        draw(cx);
        tap(cx, "tab-mark-6");
        draw(cx);
        advance(cx, Duration::from_millis(32));
        let at = cx.debug_bounds("tab-mark-1").unwrap().center();
        touch_at(cx, 91, Started, at);
        advance(cx, Duration::from_millis(80));
        touch_at(cx, 91, Ended, at);
        view.read_with(cx, |app, _| assert_eq!(app.active_tab, 1));
        advance(cx, tabs::WORKSPACE_SETTLE);
        assert_eq!(
            focus_x(cx),
            cx.debug_bounds("tab-mark-1").unwrap().center().x
        );
    }

    #[gpui::test]
    fn workspace_switch_animates_groups_and_labels_only_the_active_one(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1., false, false);
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.session.stored_transcript_bytes = 64 * 1024;
            for _ in 0..3 {
                app.new_tab(cx);
            }
            app.map.set_row(2, 2);
            app.map.set_row(3, 2);
            app.focus_tab(1, cx);
        });
        draw(cx);
        let bars = |cx: &mut VisualTestContext| {
            ["tab-mark-0", "tab-mark-1", "tab-mark-2", "tab-mark-3"]
                .map(|id| cx.debug_bounds(id).unwrap())
        };
        let hits = |cx: &mut VisualTestContext| {
            ["tab-0", "tab-1", "tab-2", "tab-3"].map(|id| cx.debug_bounds(id).unwrap())
        };
        let original = hits(cx);
        let [a, b, c, d] = bars(cx);
        let open = b.center().x - a.center().x;
        let compact = d.center().x - c.center().x;
        assert!(open < px(44.) && compact <= open / 2.);
        assert!(c.center().x - b.center().x > open);
        assert!(cx.debug_bounds("workspace-number-1").unwrap().right() < a.left());
        assert!(cx.debug_bounds("workspace-number-3").is_none());
        assert_eq!(a.size.width, b.size.width);
        assert!(a.size.width > c.size.width);
        assert_eq!([a, b, c, d].map(|r| r.size.height), [a.size.height; 4]);
        tap(cx, "tab-mark-3");
        draw(cx);
        view.read_with(cx, |app, _| assert_eq!(app.active_tab, 3));
        assert_eq!(hits(cx), original);
        assert_eq!(
            bars(cx),
            [a, b, c, d],
            "switch starts at the previous paint"
        );
        advance(cx, Duration::from_millis(48));
        let mid = bars(cx);
        for pair in [&mid[..2], &mid[2..]] {
            let pitch = pair[1].center().x - pair[0].center().x;
            assert!(compact < pitch && pitch < open);
        }
        assert!(c.size.width < mid[0].size.width && mid[0].size.width < a.size.width);
        for (mark, hit) in mid.into_iter().zip(hits(cx)) {
            assert_eq!(mark.size.height, a.size.height);
            assert_eq!(mark.intersect(&hit), mark);
        }
        assert!(cx.debug_bounds("workspace-number-1").is_none());
        assert!(cx.debug_bounds("workspace-number-3").unwrap().right() < mid[2].left());
        advance(cx, tabs::WORKSPACE_SETTLE);
        let [x, y, z, w] = bars(cx);
        let label = cx.debug_bounds("workspace-number-3").unwrap();
        assert!(label.left() > y.right() && label.right() < z.left());
        assert_eq!(y.center().x - x.center().x, compact);
        assert_eq!(w.center().x - z.center().x, open);
        assert_eq!(focus_x(cx), w.center().x);
        assert_eq!(x.size.width, c.size.width);
        assert_eq!(z.size.width, a.size.width);
        assert_eq!([x, y, z, w].map(|r| r.size.height), [a.size.height; 4]);
        tap(cx, "tab-mark-2");
        draw(cx);
        assert_eq!(cx.debug_bounds("workspace-number-3"), Some(label));
        view.update(cx, |app, cx| app.close_tab(3, cx));
        draw(cx);
        assert!(
            cx.debug_bounds("workspace-number-3").unwrap().right()
                < cx.debug_bounds("tab-mark-2").unwrap().left()
        );
    }
}
