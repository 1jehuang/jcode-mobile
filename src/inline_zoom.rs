//! Bounded, center-relative zoom for content fitted inside a fixed viewport.
use gpui::{
    App, Bounds, Entity, Hitbox, PinchEvent, Pixels, Point, ScrollWheelEvent, TouchPhase, Window,
    canvas, prelude::*, px,
};

#[derive(Clone, Copy)]
pub(crate) struct Zoom {
    pub(crate) zoom: f32,
    pub(crate) offset: Point<Pixels>,
    pinch: Option<Point<Pixels>>,
    pan_origin: Option<Point<Pixels>>,
}

impl Default for Zoom {
    fn default() -> Self {
        Self {
            zoom: 1.,
            offset: Point::default(),
            pinch: None,
            pan_origin: None,
        }
    }
}

pub(crate) fn finite(p: Point<Pixels>) -> bool {
    f32::from(p.x).is_finite() && f32::from(p.y).is_finite()
}

impl Zoom {
    pub(crate) fn fit(&mut self) {
        self.zoom = 1.;
        self.offset = Point::default();
        self.pan_origin = None;
    }

    // Clamp against the contained content, not the letterbox. A wide image
    // must not pan vertically into empty space, even at max zoom.
    pub(crate) fn clamp(&mut self, bounds: Bounds<Pixels>, aspect: f32) {
        let width = bounds.size.width;
        let height = bounds.size.height;
        let limit_x = ((width.min(height * aspect) * self.zoom - width) * 0.5).max(px(0.));
        let limit_y = ((height.min(width / aspect) * self.zoom - height) * 0.5).max(px(0.));
        self.offset.x = self.offset.x.clamp(-limit_x, limit_x);
        self.offset.y = self.offset.y.clamp(-limit_y, limit_y);
    }

    fn pinch(&mut self, event: &PinchEvent, bounds: Bounds<Pixels>, aspect: f32, max_zoom: f32) {
        match event.phase {
            TouchPhase::Started => {
                self.pan_origin = None;
                self.pinch = Some(event.position);
            }
            TouchPhase::Moved if event.delta.is_finite() && finite(event.position) => {
                let Some(previous) = self.pinch.replace(event.position) else {
                    return;
                };
                let zoom = (self.zoom * (1. + event.delta)).clamp(1., max_zoom);
                // Keep the pixel under the midpoint under both fingers as
                // they spread and translate. Offsets are relative to center.
                let center = bounds.center();
                self.offset = event.position - center
                    + (self.offset - (previous - center)) * (zoom / self.zoom);
                self.zoom = zoom;
                self.clamp(bounds, aspect);
            }
            TouchPhase::Moved => {}
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.pinch = None;
                if self.zoom == 1. {
                    self.fit();
                }
            }
        }
    }

    // Mobile scroll events keep the initial finger position, even for the
    // momentum steps after lift. A chat scroll must not turn into a pan when
    // a zoomed item slides under the finger.
    fn pan(
        &mut self,
        event: &ScrollWheelEvent,
        hit: bool,
        bounds: Bounds<Pixels>,
        aspect: f32,
    ) -> bool {
        if event.touch_phase == TouchPhase::Started {
            self.pan_origin = hit.then_some(event.position);
        }
        if !hit || (event.delta.precise() && self.pan_origin != Some(event.position)) {
            return false;
        }
        let delta = event.delta.pixel_delta(px(20.));
        if event.touch_phase == TouchPhase::Cancelled {
            self.pan_origin = None;
        } else if finite(delta) {
            self.offset += delta;
            self.clamp(bounds, aspect);
        }
        true
    }
}

/// Let a row keep its transform with the rest of its mounted state.
pub(crate) trait ZoomTarget: 'static {
    fn view(&self) -> &Zoom;
    fn view_mut(&mut self) -> &mut Zoom;
    fn cancel_swipe(&mut self) {}
}

impl ZoomTarget for Zoom {
    fn view(&self) -> &Zoom {
        self
    }

    fn view_mut(&mut self) -> &mut Zoom {
        self
    }
}

/// At fit, leave every single-finger swipe to the enclosing scroller.
pub(crate) fn gestures(state: Entity<Zoom>, aspect: f32, max_zoom: f32) -> impl IntoElement {
    gestures_with_swipe(state, aspect, max_zoom, |_, _, _, _, _| false)
}

/// GPUI's pan bubbles as scroll, but chat also recognizes pulls in capture.
/// Claim only our own starts, through the normal hitbox (clipping and overlays
/// included), before those handlers run. Never claim a raw drag or long press:
/// those must remain eligible for taps, text selection and a second finger.
pub(crate) fn gestures_with_swipe<T: ZoomTarget>(
    state: Entity<T>,
    aspect: f32,
    max_zoom: f32,
    swipe: impl Fn(&Entity<T>, &ScrollWheelEvent, &Hitbox, &mut Window, &mut App) -> bool + 'static,
) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, Default::default()),
        move |bounds, hitbox, window, _| {
            let pinch = state.clone();
            let target = hitbox.clone();
            window.on_mouse_event(move |event: &PinchEvent, phase, window, cx| {
                if !phase.capture() {
                    return;
                }
                // A pinch crossing an item stays with its original owner,
                // including when its terminal event lands outside the row.
                let started = event.phase == TouchPhase::Started;
                let ours = if started {
                    finite(event.position) && target.is_hovered(window)
                } else {
                    pinch.read(cx).view().pinch.is_some()
                };
                if !ours {
                    return;
                }
                pinch.update(cx, |state, cx| {
                    if started {
                        state.cancel_swipe();
                    }
                    state.view_mut().pinch(event, bounds, aspect, max_zoom);
                    cx.notify();
                });
                window.prevent_default();
                cx.stop_propagation();
            });
            window.on_mouse_event(move |event: &ScrollWheelEvent, phase, window, cx| {
                if !phase.capture() {
                    return;
                }
                let handled = if state.read(cx).view().zoom == 1. {
                    swipe(&state, event, &hitbox, window, cx)
                } else {
                    let hit = hitbox.should_handle_scroll(window);
                    state.update(cx, |state, cx| {
                        let view = state.view_mut();
                        let before = view.offset;
                        let handled = view.pan(event, hit, bounds, aspect);
                        if view.offset != before {
                            cx.notify();
                        }
                        handled
                    })
                };
                if handled {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{ScrollDelta, point, size};

    fn viewport() -> Bounds<Pixels> {
        Bounds::new(point(px(15.), px(25.)), size(px(200.), px(100.)))
    }

    #[test]
    fn clamp_uses_contained_content_on_each_axis() {
        let limit = |aspect| {
            let mut view = Zoom {
                zoom: 2.,
                offset: point(px(300.), px(-300.)),
                ..Zoom::default()
            };
            view.clamp(viewport(), aspect);
            view.offset
        };
        assert_eq!(limit(8.), point(px(100.), px(0.)));
        assert_eq!(limit(0.5), point(px(0.), px(-50.)));
        assert_eq!(limit(2.), point(px(100.), px(-50.)));
    }

    #[test]
    fn pinch_tracks_a_moving_midpoint_at_the_callers_limit() {
        let bounds = viewport();
        let event = |phase, x, y, delta| PinchEvent {
            phase,
            position: bounds.center() + point(px(x), px(y)),
            delta,
            ..Default::default()
        };
        let mut view = Zoom::default();
        view.pinch(&event(TouchPhase::Started, 10., -5., 0.), bounds, 2., 6.);
        view.pinch(&event(TouchPhase::Moved, 0., 0., f32::NAN), bounds, 2., 6.);
        view.pinch(&event(TouchPhase::Moved, 16., 3., 9.), bounds, 2., 6.);
        assert_eq!(view.zoom, 6.);
        assert_eq!(view.offset, point(px(-44.), px(33.)));
        view.pinch(&event(TouchPhase::Moved, 16., 3., -1.), bounds, 2., 6.);
        view.pinch(&event(TouchPhase::Ended, 16., 3., 0.), bounds, 2., 6.);
        assert_eq!(view.zoom, 1.);
        assert_eq!(view.offset, Point::default());
        assert!(view.pinch.is_none());
    }

    #[test]
    fn precise_pan_requires_its_own_start_and_releases_on_cancel_or_fit() {
        let bounds = viewport();
        let mut view = Zoom {
            zoom: 2.,
            ..Zoom::default()
        };
        let event = |touch_phase| ScrollWheelEvent {
            position: bounds.center(),
            delta: ScrollDelta::Pixels(point(px(70.), px(10.))),
            touch_phase,
            ..Default::default()
        };
        let start = event(TouchPhase::Started);
        let moved = event(TouchPhase::Moved);
        assert!(!view.pan(&start, false, bounds, 2.));
        assert!(!view.pan(&moved, true, bounds, 2.));
        assert!(view.pan(&start, true, bounds, 2.));
        assert!(view.pan(&moved, true, bounds, 2.));
        assert!(view.pan(&event(TouchPhase::Cancelled), true, bounds, 2.));
        assert!(!view.pan(&moved, true, bounds, 2.));
        assert_eq!(view.offset, point(px(100.), px(20.)));
        assert!(view.pan(&start, true, bounds, 2.));
        view.fit();
        assert_eq!(view.offset, Point::default());
        view.zoom = 2.;
        assert!(!view.pan(&moved, true, bounds, 2.));
    }
}
