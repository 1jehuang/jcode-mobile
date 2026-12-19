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
        let live = tab == self.active_tab;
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

    fn pair(cx: &mut VisualTestContext) -> [Bounds<Pixels>; 2] {
        ["tab-5", "tab-6"].map(|id| cx.debug_bounds(id).unwrap())
    }

    fn advance(cx: &mut VisualTestContext, elapsed: Duration) {
        cx.executor().advance_clock(elapsed);
        cx.update(|window, cx| window.simulate_next_frame(cx));
        draw(cx);
    }

    #[gpui::test]
    fn drag_exchanges_only_the_neighbor_width_and_lands_without_a_jump(cx: &mut TestAppContext) {
        let (view, cx) = crowded(cx);
        let panel = point(px(195.), px(260.));
        let [a, b] = pair(cx);
        assert!(a.size.width > b.size.width);
        let edges = ["tab-0", "tab-10"].map(|id| cx.debug_bounds(id).unwrap());
        wheel(cx, panel, Started, 0.);
        for i in 0..=4 {
            wheel(cx, panel, Moved, -24.);
            let [left, right] = pair(cx);
            assert_eq!(left.left(), a.left());
            assert_eq!(right.right(), b.right());
            assert_eq!(left.right(), right.left());
            let target = a.size.width + (b.size.width - a.size.width) * (i as f32 / 4.);
            assert!((left.size.width - target).abs() <= px(1.));
            assert_eq!(
                edges,
                ["tab-0", "tab-10"].map(|id| cx.debug_bounds(id).unwrap())
            );
        }
        let landed = pair(cx);
        view.read_with(cx, |app, _| assert_eq!(app.active_tab, 5));
        for (phase, dx) in [(Ended, 0.), (Moved, -48.), (Moved, -12.), (Ended, 0.)] {
            wheel(cx, panel, phase, dx);
            assert_eq!(pair(cx), landed, "lift or momentum moved the fitted strip");
            view.read_with(cx, |app, _| assert_eq!(app.active_tab, 6));
        }
    }

    #[gpui::test]
    fn raw_touch_reversal_returns_to_the_same_pixel_on_panel_and_header(cx: &mut TestAppContext) {
        let (view, cx) = crowded(cx);
        let initial = pair(cx);
        let header = cx.debug_bounds("session-tab-viewport").unwrap().center();
        for (id, start) in [(1, point(px(195.), px(260.))), (2, header)] {
            touch_at(cx, id, Started, start);
            touch_at(cx, id, Moved, start - point(px(72.), px(0.)));
            let mid = pair(cx);
            if id == 1 {
                assert!((mid[0].size.width - mid[1].size.width).abs() <= px(1.));
            } else {
                assert_eq!(mid, initial, "header cannot scroll away");
            }
            touch_at(cx, id, Moved, start);
            touch_at(cx, id, Cancelled, start);
            assert_eq!(pair(cx), initial);
        }
        view.read_with(cx, |app, _| assert_eq!(app.active_tab, 5));
    }

    #[gpui::test]
    fn tap_retargets_from_last_paint_and_header_cannot_fling_out_of_view(cx: &mut TestAppContext) {
        let (view, cx) = crowded(cx);
        let at = cx.debug_bounds("session-tab-viewport").unwrap().center();
        let initial = pair(cx);
        tap(cx, "tab-6");
        draw(cx);
        assert_eq!(pair(cx), initial);
        advance(cx, Duration::from_millis(40));
        let mid = pair(cx);
        assert!(
            mid[1].size.width > initial[1].size.width && mid[1].size.width < initial[0].size.width
        );
        tap(cx, "tab-5");
        assert_eq!(pair(cx), mid);
        advance(cx, crate::swipe::SETTLE);
        for (phase, dx) in [
            (Started, 11.),
            (Moved, 180.),
            (Ended, 2.),
            (Moved, 12.),
            (Ended, 1.),
        ] {
            wheel(cx, at, phase, dx);
            assert_eq!(pair(cx), initial);
        }
        view.read_with(cx, |app, _| assert_eq!(app.active_tab, 5));
    }
}
