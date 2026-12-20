//! Drive the fitted session strip from the exact panel being exposed. Only the
//! active chat advances the animation. A parked map panel is a settled snapshot.

use super::MobileApp;
use crate::tabs::{self, Slot};
use gpui::{Context, Window};

impl MobileApp {
    pub(super) fn tab_strip_slots(
        &mut self,
        tab: u64,
        viewport: f32,
        window: &Window,
        cx: &Context<Self>,
    ) -> Vec<Slot> {
        // The overview also projects the active header onto a card. Neither
        // copy should tick the chat swipe animator or select the preview cursor.
        let live = tab == self.active_tab && !self.map.visible();
        let reduce = crate::system::reduce_motion();
        let drag = if live && !reduce && self.swipe.dragging() {
            // Crossing zero during a reversal isn't a release.
            Some(self.swipe_target().unwrap_or((tab, 0.)))
        } else {
            None
        };
        let rows = self
            .tab_order
            .iter()
            .map(|&id| (id, self.tab_workspace(id)))
            .collect();
        let mut slots = tabs::layout(viewport, rows, drag.map_or(tab, |(id, _)| id));
        if live
            && self.tab_motion.animate(
                &mut slots,
                viewport,
                tab,
                drag.map(|(_, progress)| progress),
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
        assert!(
            a.size.height < b.size.height,
            "the longer parked chat is taller"
        );
        assert_eq!(a.size.width, b.size.width, "both are in the same workspace");
        wheel(cx, panel, Started, 0.);
        for i in 0..=4 {
            wheel(cx, panel, Moved, -24.);
            assert_eq!(hits(cx), targets);
            let lerp = |a: Pixels, b: Pixels| a + (b - a) * (i as f32 / 4.);
            assert!((focus_x(cx) - lerp(a.center().x, b.center().x)).abs() <= px(1.));
            assert_eq!(marks(cx), [a, b], "only the underline follows focus");
            assert!(cx.debug_bounds("tab-number-5-6").is_some());
            assert!(cx.debug_bounds("tab-number-6-7").is_none());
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
            assert!(cx.debug_bounds("tab-number-6-7").is_some());
            assert!(cx.debug_bounds("tab-number-5-6").is_none());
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
        let dot = cx.debug_bounds("tab-busy-0").unwrap();
        assert!(dot.bottom() < busy.top() && dot.top() >= target.top());
        assert!((dot.center().x - busy.center().x).abs() <= px(1.));
        assert!(cx.debug_bounds("tab-busy-1").is_none());
        assert!(busy.size.height > selected.size.height);
        assert!(selected.size.width < target.size.width / 4.);
        assert_eq!(focus_x(cx), selected.center().x);
        tap(cx, "tab-0");
        draw(cx);
        assert_eq!(cx.debug_bounds("tab-0"), Some(target));
        assert_eq!(focus_x(cx), target.center().x);
        assert_eq!(cx.debug_bounds("tab-mark-0"), Some(busy));
        assert_eq!(cx.debug_bounds("tab-mark-1"), Some(selected));
        assert_eq!(cx.debug_bounds("tab-busy-0"), Some(dot));
        let number = cx.debug_bounds("tab-number-0-1").unwrap();
        assert!(busy.bottom() <= number.top());
        assert!(number.bottom() <= cx.debug_bounds("tab-focus").unwrap().top());
        assert!(cx.debug_bounds("tab-number-1-2").is_none());
    }

    #[gpui::test]
    fn workspace_switch_reweights_the_entire_row_without_reflow(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.session.stored_transcript_bytes = 64 * 1024;
            app.new_tab(cx);
            app.new_tab(cx);
            app.map.set_row(2, 1);
            app.focus_tab(0, cx);
        });
        draw(cx);
        let bars = |cx: &mut VisualTestContext| {
            ["tab-mark-0", "tab-mark-1", "tab-mark-2"].map(|id| cx.debug_bounds(id).unwrap())
        };
        let hits = |cx: &mut VisualTestContext| {
            ["tab-0", "tab-1", "tab-2"].map(|id| cx.debug_bounds(id).unwrap())
        };
        let original = hits(cx);
        let [a, b, c] = bars(cx);
        assert!(cx.debug_bounds("tab-number-0-1").is_some());
        assert!(cx.debug_bounds("tab-number-1-2").is_none());
        assert!(cx.debug_bounds("tab-number-2-1").is_none());
        assert_eq!(a.size.width, b.size.width);
        assert!(a.size.width > c.size.width && a.size.height > b.size.height);
        tap(cx, "tab-2");
        draw(cx);
        assert_eq!(hits(cx), original);
        let [x, y, z] = bars(cx);
        assert!(cx.debug_bounds("tab-number-0-1").is_none());
        assert!(cx.debug_bounds("tab-number-2-1").is_some());
        assert_eq!(x.size.width, y.size.width);
        assert_eq!(x.size.width, c.size.width);
        assert_eq!(z.size.width, a.size.width);
        assert_eq!(
            [x, y, z].map(|r| r.size.height),
            [a, b, c].map(|r| r.size.height)
        );
        tap(cx, "tab-1");
        draw(cx);
        assert!(cx.debug_bounds("tab-number-1-2").is_some());
        assert!(cx.debug_bounds("tab-number-2-1").is_none());
        view.update(cx, |app, cx| app.close_tab(0, cx));
        draw(cx);
        assert!(cx.debug_bounds("tab-number-1-1").is_some());
    }
}
