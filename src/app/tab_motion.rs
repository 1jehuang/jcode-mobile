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
        assert!(a.size.height > b.size.height);
        wheel(cx, panel, Started, 0.);
        for i in 0..=4 {
            wheel(cx, panel, Moved, -24.);
            assert_eq!(hits(cx), targets);
            let [left, right] = marks(cx);
            let lerp = |a: Pixels, b: Pixels| a + (b - a) * (i as f32 / 4.);
            assert!((focus_x(cx) - lerp(a.center().x, b.center().x)).abs() <= px(1.));
            assert!((left.size.height - lerp(a.size.height, b.size.height)).abs() <= px(1.));
            assert!((right.size.height - lerp(b.size.height, a.size.height)).abs() <= px(1.));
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
                assert!((mid[0].size.height - mid[1].size.height).abs() <= px(1.));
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
            app.new_tab(cx);
        });
        draw(cx);
        let target = cx.debug_bounds("tab-0").unwrap();
        let busy = cx.debug_bounds("tab-mark-0").unwrap();
        let selected = cx.debug_bounds("tab-mark-1").unwrap();
        assert!(busy.size.height < selected.size.height);
        assert!(selected.size.width < target.size.width / 4.);
        assert_eq!(focus_x(cx), selected.center().x);
        tap(cx, "tab-0");
        draw(cx);
        assert_eq!(cx.debug_bounds("tab-0"), Some(target));
        assert_eq!(focus_x(cx), target.center().x);
        assert_eq!(cx.debug_bounds("tab-mark-0").unwrap().size, selected.size);
        assert!(cx.debug_bounds("tab-mark-1").unwrap().size.height < busy.size.height);
    }
}
