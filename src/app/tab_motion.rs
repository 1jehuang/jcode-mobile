//! Drive the header from the same gesture as the session panel. The native
//! horizontal scroll view continues to own direct pans and their momentum.

use super::MobileApp;
use crate::tabs::{Frame, Strip};
use gpui::{Context, Window, point, px};

impl MobileApp {
    pub(super) fn tab_strip_frame(
        &mut self,
        slots: Strip,
        selected: usize,
        window: &Window,
        cx: &Context<Self>,
    ) -> Frame {
        let preview = self
            .swipe
            .preview(selected > 0, selected + 1 < self.tab_order.len())
            .map(|(direction, progress)| {
                (selected.saturating_add_signed(direction as isize), progress)
            })
            // Crossing zero during a reversal is not a release. Keep the
            // original scroll anchor until the finger actually lifts.
            .or_else(|| self.swipe.active.then_some((selected, 0.)));
        let native = -f32::from(self.tab_strip_scroll.offset().x);
        let frame = slots.frame(
            &mut self.tab_strip_anchor,
            selected,
            preview,
            native,
            cx.background_executor().now(),
            crate::system::reduce_motion(),
        );
        if frame.offset != native {
            self.tab_strip_scroll
                .set_offset(point(px(-frame.offset), px(0.)));
        }
        if frame.moving {
            window.request_animation_frame();
        }
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::navigation_coverage::{draw, mount, tap};
    use gpui::TouchPhase::{Ended, Moved, Started};
    use gpui::{
        Bounds, Entity, Pixels, Point, ScrollDelta, ScrollWheelEvent, TestAppContext, TouchPhase,
        VisualTestContext,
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
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
        });
        draw(cx);
    }

    /// Measure rendered bounds, not the desired scroll handle. No slot should
    /// resize, move vertically, or move relative to the one next to it.
    fn displacement(cx: &mut VisualTestContext, initial: [Bounds<Pixels>; 2]) -> f32 {
        let current = pair(cx);
        let dx = current[0].left() - initial[0].left();
        for (before, after) in initial.into_iter().zip(current) {
            assert_eq!(before.size, after.size);
            assert_eq!(before.top(), after.top());
            assert_eq!(after.left() - before.left(), dx);
            assert_eq!(after.size.height, px(44.));
        }
        f32::from(dx)
    }

    #[gpui::test]
    fn panel_drag_moves_the_strip_continuously_through_commit_and_fling(cx: &mut TestAppContext) {
        let (view, cx) = crowded(cx);
        let panel = point(px(195.), px(260.));
        let initial = pair(cx);
        let slot = f32::from(initial[1].left() - initial[0].left());
        let mut samples = Vec::new();
        wheel(cx, panel, Started, 0.);
        for i in 0..=4 {
            wheel(cx, panel, Moved, -24.);
            let dx = displacement(cx, initial);
            samples.push(dx);
            assert!((dx + slot * i as f32 / 4.).abs() <= 0.5, "{samples:?}");
        }
        view.read_with(cx, |app, _| assert_eq!(app.active_tab, 5));
        for (phase, dx) in [(Ended, 0.), (Moved, -48.), (Moved, -12.), (Ended, 0.)] {
            wheel(cx, panel, phase, dx);
            let x = displacement(cx, initial);
            samples.push(x);
            assert_eq!(
                x, -slot,
                "focus commit or coast shifted the strip: {samples:?}"
            );
            view.read_with(cx, |app, _| assert_eq!(app.active_tab, 6));
        }
        eprintln!("GPUI tab dx, swipe / commit / momentum: {samples:?}");
    }

    #[gpui::test]
    fn raw_touch_reversal_returns_to_the_same_pixel_on_panel_and_header(cx: &mut TestAppContext) {
        use gpui::{PlatformInput, TouchEvent, TouchId};

        let (view, cx) = crowded(cx);
        let initial = pair(cx);
        let half_slot = f32::from(initial[1].left() - initial[0].left()) / 2.;
        let header = cx.debug_bounds("session-tab-viewport").unwrap().center();
        for (id, start, travel) in [(1, point(px(195.), px(260.)), half_slot), (2, header, 72.)] {
            let mut samples = Vec::new();
            for (phase, direction) in [
                (Started, 0.),
                (Moved, -1.),
                (Moved, 0.),
                (Moved, 1.),
                (Moved, 0.),
                (TouchPhase::Cancelled, 0.),
            ] {
                cx.update(|window, cx| {
                    window.dispatch_event(
                        PlatformInput::Touch(TouchEvent {
                            id: TouchId(id),
                            phase,
                            position: start + point(px(direction * 72.), px(0.)),
                            predicted_position: None,
                            force: Some(0.5),
                        }),
                        cx,
                    );
                    window.draw(cx).clear(cx);
                });
                let dx = displacement(cx, initial);
                samples.push(dx);
                assert_eq!(dx, direction * travel, "contact {id}: {samples:?}");
            }
            eprintln!("GPUI raw touch {id} tab dx: {samples:?}");
        }
        view.read_with(cx, |app, _| assert_eq!(app.active_tab, 5));
    }

    #[gpui::test]
    fn manual_pan_and_momentum_interrupt_a_tap_reveal_without_recentring(cx: &mut TestAppContext) {
        let (view, cx) = crowded(cx);
        let at = cx.debug_bounds("session-tab-viewport").unwrap().center();
        let initial = pair(cx);
        tap(cx, "tab-6");
        draw(cx);
        assert_eq!(displacement(cx, initial), 0.);
        advance(cx, Duration::from_millis(40));
        let mut expected = displacement(cx, initial);
        let slot = f32::from(initial[1].left() - initial[0].left());
        assert!(
            expected < 0. && expected > -slot,
            "tap did not glide: {expected}"
        );
        let mut samples = vec![expected];
        for (phase, dx) in [
            (Started, 11.),
            (Moved, 18.),
            (Ended, 2.),
            (Moved, 12.),
            (Moved, 5.),
            (Ended, 1.),
        ] {
            wheel(cx, at, phase, dx);
            expected += dx;
            samples.push(displacement(cx, initial));
            assert!(
                (samples.last().unwrap() - expected).abs() <= 0.5,
                "{samples:?}"
            );
            advance(cx, Duration::from_millis(16));
            assert_eq!(displacement(cx, initial), *samples.last().unwrap());
        }
        advance(cx, crate::swipe::SETTLE);
        assert_eq!(displacement(cx, initial), *samples.last().unwrap());
        view.read_with(cx, |app, _| assert_eq!(app.active_tab, 6));
        eprintln!("GPUI tab dx, tap / interrupt / momentum: {samples:?}");
    }
}
