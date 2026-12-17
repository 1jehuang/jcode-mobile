//! Local, bounded zoom for a mounted photo. The transcript's row measurements
//! and the thumbnail cache are independent of the view's current transform.
use super::{THUMB_PX, Thumb, thumbnail};
use crate::app::a11y::A11yExt as _;
use crate::theme::Theme;
use gpui::{
    App, Bounds, Div, Entity, PinchEvent, Pixels, Point, RenderImage, RenderOnce, ScrollWheelEvent,
    Stateful, TouchPhase, Window, canvas, div, prelude::*, px, relative,
};
use jcode_mobile_core::SessionImage;
use std::sync::Arc;

const MAX_ZOOM: f32 = 4.;

fn finite(p: Point<Pixels>) -> bool {
    f32::from(p.x).is_finite() && f32::from(p.y).is_finite()
}

#[derive(IntoElement)]
pub(super) struct InlinePhoto {
    pub(super) tab: u64,
    pub(super) image: SessionImage,
    pub(super) bitmap: Arc<RenderImage>,
    pub(super) side: f32,
    pub(super) open: Stateful<Div>,
    pub(super) reuse: Option<Stateful<Div>>,
}

struct Transform {
    zoom: f32,
    offset: Point<Pixels>,
    pinch: Option<Point<Pixels>>,
    pan_origin: Option<Point<Pixels>>,
    detail: Option<Thumb>,
}

impl Transform {
    fn fit(&mut self, window: &mut Window, cx: &mut App) {
        self.zoom = 1.;
        self.offset = Point::default();
        self.pan_origin = None;
        // Leave an in-flight decode marked Loading, so a second zoom can
        // reuse that job rather than racing two large decodes.
        if let Some(Thumb::Ready(image)) = &self.detail {
            cx.drop_image(image.clone(), Some(window));
            self.detail = None;
        }
    }

    // Clamp against the *contained image*, not the square letterbox. A wide
    // screenshot must not pan vertically into empty space, even at max zoom.
    fn clamp(&mut self, bounds: Bounds<Pixels>, aspect: f32) {
        let width = bounds.size.width;
        let height = bounds.size.height;
        let limit_x = ((width.min(height * aspect) * self.zoom - width) * 0.5).max(px(0.));
        let limit_y = ((height.min(width / aspect) * self.zoom - height) * 0.5).max(px(0.));
        self.offset.x = self.offset.x.clamp(-limit_x, limit_x);
        self.offset.y = self.offset.y.clamp(-limit_y, limit_y);
    }

    fn pinch(&mut self, event: &PinchEvent, bounds: Bounds<Pixels>, aspect: f32) {
        match event.phase {
            TouchPhase::Started => {
                self.pan_origin = None;
                self.pinch = Some(event.position);
            }
            TouchPhase::Moved if event.delta.is_finite() && finite(event.position) => {
                let Some(previous) = self.pinch.replace(event.position) else {
                    return;
                };
                let zoom = (self.zoom * (1. + event.delta)).clamp(1., MAX_ZOOM);
                // Keep the pixel under the midpoint under both fingers as
                // they spread and translate. Offsets are relative to center.
                let center = bounds.center();
                self.offset = event.position - center
                    + (self.offset - (previous - center)) * (zoom / self.zoom);
                self.zoom = zoom;
                self.clamp(bounds, aspect);
            }
            TouchPhase::Moved => {}
            TouchPhase::Ended | TouchPhase::Cancelled => self.pinch = None,
        }
    }
}

/// GPUI's pan bubbles as scroll, but chat also recognizes pulls in capture.
/// Claim only our own starts, through the normal hitbox (clipping and overlays
/// included), before those handlers run. Never claim a raw drag or long press:
/// those must remain eligible for taps, text selection and a second finger.
fn gestures(state: Entity<Transform>, aspect: f32) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, Default::default()),
        move |bounds, hitbox, window, _| {
            let pinch = state.clone();
            let target = hitbox.clone();
            window.on_mouse_event(move |event: &PinchEvent, phase, window, cx| {
                if !phase.capture() {
                    return;
                }
                // A pinch crossing an image stays with its original owner,
                // including when its terminal event lands outside the row.
                let ours = if event.phase == TouchPhase::Started {
                    finite(event.position) && target.is_hovered(window)
                } else {
                    pinch.read(cx).pinch.is_some()
                };
                if !ours {
                    return;
                }
                pinch.update(cx, |state, cx| {
                    state.pinch(event, bounds, aspect);
                    if state.zoom == 1. && state.pinch.is_none() {
                        state.fit(window, cx);
                    }
                    cx.notify();
                });
                window.prevent_default();
                cx.stop_propagation();
            });
            window.on_mouse_event(move |event: &ScrollWheelEvent, phase, window, cx| {
                if !phase.capture() || state.read(cx).zoom <= 1. {
                    return;
                }
                // Mobile scroll events keep the initial finger position, even
                // for the momentum steps after lift. A chat scroll must not
                // turn into a pan when a zoomed photo slides under the finger.
                let hit = hitbox.should_handle_scroll(window);
                if event.touch_phase == TouchPhase::Started {
                    state.update(cx, |s, _| s.pan_origin = hit.then_some(event.position));
                }
                if !hit
                    || (event.delta.precise() && state.read(cx).pan_origin != Some(event.position))
                {
                    return;
                }
                state.update(cx, |state, cx| {
                    let delta = event.delta.pixel_delta(px(20.));
                    if event.touch_phase == TouchPhase::Cancelled {
                        state.pan_origin = None;
                    } else if finite(delta) {
                        let before = state.offset;
                        state.offset += delta;
                        state.clamp(bounds, aspect);
                        if state.offset != before {
                            cx.notify();
                        }
                    }
                });
                window.prevent_default();
                cx.stop_propagation();
            });
        },
    )
    .absolute()
    .inset_0()
}

pub(super) fn control(text: &'static str, t: &Theme) -> Div {
    div()
        .absolute()
        .bottom_0()
        .min_w(px(44.))
        .h(px(44.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(
            div()
                .rounded_full()
                .px(px(7.))
                .py(px(4.))
                .bg(t.background.opacity(0.86))
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(t.text_strong)
                .child(text),
        )
}

impl RenderOnce for InlinePhoto {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.image.id;
        // GPUI scopes the key to the enclosing transcript row. The same bytes
        // in a second message or in the draft get an independent transform.
        let key = gpui::SharedString::from(format!("inline-photo-{}-{id}", self.tab));
        let state = window.use_keyed_state(key, cx, |_, cx| {
            cx.on_release(|s: &mut Transform, cx| {
                if let Some(Thumb::Ready(image)) = s.detail.take() {
                    cx.drop_image(image, None);
                }
            })
            .detach();
            Transform {
                zoom: 1.,
                offset: Point::default(),
                pinch: None,
                pan_origin: None,
                detail: None,
            }
        });
        let zoom = state.read(cx).zoom;
        let offset = state.read(cx).offset;
        let size = self.bitmap.size(0);
        let aspect = size.width.0 as f32 / size.height.0 as f32;
        // Decode detail only for an enlarged large preview. Keep showing the
        // cached thumbnail until ready, and release the texture at Fit/unmount.
        if zoom > 1.
            && self.side * MAX_ZOOM > THUMB_PX as f32
            && size.width.0.max(size.height.0) >= THUMB_PX as i32
            && state.read(cx).detail.is_none()
        {
            let bytes = self.image.bytes;
            state.update(cx, |s, cx| {
                s.detail = Some(Thumb::Loading);
                let decode = cx.background_spawn(async move { thumbnail(&bytes, 1024) });
                cx.spawn(async move |this, cx| {
                    let decoded = decode.await;
                    let _ = this.update(cx, |s, cx| {
                        s.detail = (s.zoom > 1.).then(|| {
                            decoded
                                .map(|data| Thumb::Ready(Arc::new(data)))
                                .unwrap_or(Thumb::Unavailable)
                        });
                        if s.detail.is_some() {
                            cx.notify();
                        }
                    });
                })
                .detach();
            });
        }
        let bitmap = match &state.read(cx).detail {
            Some(Thumb::Ready(data)) => data.clone(),
            _ => self.bitmap,
        };
        let t = Theme::get(cx);
        let has_controls = self.reuse.is_some();
        div()
            .relative()
            .size(px(self.side))
            .max_w_full()
            .flex_none()
            .overflow_hidden()
            .rounded(px(8.))
            .child(
                self.open.flex().items_center().justify_center().child(
                    gpui::img(gpui::ImageSource::Render(bitmap))
                        .debug_selector(move || format!("inline-bitmap-{id}"))
                        .relative()
                        .left(offset.x)
                        .top(offset.y)
                        .w(relative(zoom))
                        .h(relative(zoom))
                        .flex_none()
                        .object_fit(gpui::ObjectFit::Contain),
                ),
            )
            .child(gestures(state.clone(), aspect))
            .when(has_controls, |el| {
                el.child(
                    control(if zoom > 1. { "Fit" } else { "2×" }, &t)
                        .id(("zoom-photo", id))
                        .debug_selector(move || format!("zoom-photo-{id}"))
                        .left_0()
                        .a11y_button(if zoom > 1. {
                            "Fit image"
                        } else {
                            "Zoom image in place"
                        })
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            state.update(cx, |s, cx| {
                                if s.zoom > 1. {
                                    s.fit(window, cx);
                                } else {
                                    s.zoom = 2.;
                                }
                                cx.notify();
                            });
                        }),
                )
            })
            .children(self.reuse)
    }
}
