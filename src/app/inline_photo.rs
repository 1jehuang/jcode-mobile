//! Local, bounded zoom for a mounted photo. The transcript's row measurements
//! and the thumbnail cache are independent of the view's current transform.
use super::{DRAFT_PHOTO, MobileApp, THUMB_PX, Thumb, prompt_tile, thumbnail};
use crate::app::a11y::A11yExt as _;
use crate::haptics::{self, Haptic};
use crate::ink_border::paint_sliced;
use crate::inline_zoom::{Zoom, ZoomTarget, finite, gestures_with_swipe};
use crate::platform::PanInput;
use crate::theme::Theme;
use gpui::{
    App, Bounds, DevicePixels, Entity, ObjectFit, Pixels, Point, RenderImage, RenderOnce, Size,
    TouchPhase, Window, canvas, div, prelude::*, px, relative,
};
use std::sync::Arc;

const MAX_ZOOM: f32 = 4.;
const MAX_HEIGHT: f32 = 560.;
const MAX_DETAIL: u32 = 1680;
const PHOTO_RADIUS: f32 = 8.;
const REPLY_DISTANCE: f32 = 56.;
type Reply = (gpui::WeakEntity<MobileApp>, jcode_mobile_core::SessionImage);

// At least the former zoom resolution, up to a full-height 3x phone image.
// A small original is never enlarged by the decoder.
fn detail_limit(bounds: Bounds<Pixels>, scale: f32) -> u32 {
    let side = f32::from(bounds.size.width.max(bounds.size.height));
    (side * scale).ceil().clamp(1024., MAX_DETAIL as f32) as u32
}

#[test]
fn detail_matches_phone_density_with_a_bounded_long_edge() {
    let limit = |w, h, scale| {
        detail_limit(
            Bounds::new(Point::default(), gpui::size(px(w), px(h))),
            scale,
        )
    };
    assert_eq!(limit(362., 200., 2.), 1024);
    assert_eq!(limit(362., 200., 3.), 1086);
    assert_eq!(limit(362., 560., 3.), 1680);
    assert_eq!(limit(1024., 500., 4.), 1680);
}

pub(super) enum Frame {
    Reply,
    Prompt,
    Draft(gpui::WeakEntity<MobileApp>),
    Viewer,
}

#[derive(IntoElement)]
pub(super) struct InlinePhoto {
    pub(super) tab: u64,
    pub(super) id: u64,
    pub(super) reply: Option<Reply>,
    pub(super) detail_bytes: Option<Arc<Vec<u8>>>,
    pub(super) bitmap: Arc<RenderImage>,
    pub(super) frame: Frame,
}

#[derive(Default)]
struct PhotoState {
    view: Zoom,
    reply_pull: Option<f32>,
    detail: Option<Thumb>,
}

impl ZoomTarget for PhotoState {
    fn view(&self) -> &Zoom {
        &self.view
    }

    fn view_mut(&mut self) -> &mut Zoom {
        &mut self.view
    }

    fn cancel_swipe(&mut self) {
        self.reply_pull = None;
    }
}

// Cold transcript measurement mounts even distant rows. Wait for an actual
// visible paint before decoding detail. The row, not the 64-entry thumbnail
// cache, owns this texture until unmount, including while returning to fit.
fn load_detail(state: Entity<PhotoState>, bytes: Arc<Vec<u8>>, viewer: bool) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            if !bounds.intersects(&window.content_mask().bounds) || state.read(cx).detail.is_some()
            {
                return;
            }
            // Keep the draft's full 1440px camera/picker detail even at 1x.
            let limit = if viewer {
                MAX_DETAIL
            } else {
                detail_limit(bounds, window.scale_factor())
            };
            state.update(cx, |s, cx| {
                s.detail = Some(Thumb::Loading);
                let decode = cx.background_spawn(async move { thumbnail(&bytes, limit) });
                cx.spawn(async move |this, cx| {
                    let decoded = decode.await;
                    let _ = this.update(cx, |s, cx| {
                        s.detail = Some(match decoded {
                            Some(image) => Thumb::Ready(Arc::new(image)),
                            None => Thumb::Unavailable,
                        });
                        cx.notify();
                    });
                })
                .detach();
            });
        },
    )
    .absolute()
    .inset_0()
}

// The layout box already includes the zoom and pan. Undo that transform to
// find the photo's viewport, not the scroller's (possibly much smaller) clip.
fn photo_regions(
    image: Bounds<Pixels>,
    bitmap: Size<DevicePixels>,
    zoom: f32,
    offset: Point<Pixels>,
) -> (Bounds<Pixels>, Bounds<Pixels>) {
    let viewport = Bounds::centered_at(image.center() - offset, image.size.map(|side| side / zoom));
    let fitted = ObjectFit::Contain.get_bounds(image, bitmap);
    (fitted, fitted.intersect(&viewport))
}

#[test]
fn outline_follows_the_visible_bitmap_not_the_touch_target() {
    use gpui::{point, size};

    let rect = |x, y, w, h| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
    let tall = size(DevicePixels(96), DevicePixels(384));
    let wide = size(DevicePixels(384), DevicePixels(96));
    let fit = |viewport, bitmap| photo_regions(viewport, bitmap, 1., Point::default()).1;
    let reply = rect(10., 24., 360., MAX_HEIGHT);
    assert_eq!(fit(reply, tall), rect(120., 24., 140., 560.));
    assert_eq!(
        fit(rect(10., 24., 44., 96.), tall),
        rect(20., 24., 24., 96.)
    );
    assert_eq!(
        fit(rect(10., 24., 96., 44.), wide),
        rect(10., 34., 96., 24.)
    );

    // Zoom can fill just one axis, or both. Clip after fitting and panning.
    let zoomed = |zoom: f32, dx, dy| {
        let offset = point(px(dx), px(dy));
        let image = Bounds::centered_at(reply.center() + offset, reply.size.map(|side| side * zoom));
        let (fitted, visible) = photo_regions(image, tall, zoom, offset);
        assert_eq!(fitted.size, size(px(140. * zoom), px(560. * zoom)));
        visible
    };
    assert_eq!(zoomed(1.5, 0., 90.), rect(85., 24., 210., 560.));
    assert_eq!(zoomed(3., 30., -60.), reply);
    // A detail decode can be slightly narrower than the thumbnail used to clamp pan.
    assert_eq!(zoomed(3., 32., -60.), rect(12., 24., 358., 560.));
}

fn framed_photo(bitmap: Arc<RenderImage>, zoom: f32, offset: Point<Pixels>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |image, _, window, cx| {
            let (fitted, visible) = photo_regions(image, bitmap.size(0), zoom, offset);
            if !visible.intersects(&window.content_mask().bounds) {
                return;
            }
            // Parent overflow clips to a rectangle. Round the sprite itself at
            // the same visible edge as the ink, even halfway through a pan.
            let radius = PHOTO_RADIUS.min(f32::from(visible.size.width.min(visible.size.height)) / 2.);
            let _ = window.paint_image(visible, fitted, px(radius).into(), bitmap, 0, false);
            // Move the pen one point out from its usual inset on controls.
            paint_sliced(visible.dilate(px(1.)), radius + 1., true, Theme::get(cx).text_secondary, window);
        },
    )
    .size_full()
}

fn gestures(state: Entity<PhotoState>, aspect: f32, tab: u64, reply: Option<Reply>) -> impl IntoElement {
    gestures_with_swipe(state, aspect, MAX_ZOOM, move |state, event, hitbox, window, cx| {
        let Some((owner, image)) = &reply else { return false };
        let delta = event.delta.pixel_delta(px(20.));
        let previous = if event.touch_phase == TouchPhase::Started {
            let Some(app) = owner.upgrade() else { return false };
            let app = app.read(cx);
            if !event.delta.precise() || !hitbox.should_handle_scroll(window)
                || !finite(delta) || delta.x <= delta.y.abs() * 1.5
                || !app.can_reply_to_photo(tab) || app.pull_opens_drawer(event.position)
            {
                return false;
            }
            0.
        } else if let Some(distance) = state.read(cx).reply_pull {
            distance
        } else {
            return false;
        };
        // Use the real finger on lift, never predicted movement or a fling.
        let (phase, distance) = match cx.try_global::<PanInput>().and_then(PanInput::free_pan) {
            Some((phase @ (TouchPhase::Moved | TouchPhase::Ended), at)) if finite(at) => {
                (phase, f32::from(at.x - event.position.x))
            }
            Some(_) => (TouchPhase::Cancelled, 0.),
            None => (event.touch_phase, previous + f32::from(delta.x)),
        };
        let held = matches!(phase, TouchPhase::Started | TouchPhase::Moved);
        state.update(cx, |s, cx| {
            s.reply_pull = held.then_some(distance);
            cx.notify();
        });
        if distance >= REPLY_DISTANCE && previous < REPLY_DISTANCE {
            haptics::play(Haptic::Selection);
        }
        if phase == TouchPhase::Ended && distance >= REPLY_DISTANCE {
            let _ = owner.update(cx, |app, cx| app.reply_to_photo(tab, image, window, cx));
        }
        true
    })
}

impl RenderOnce for InlinePhoto {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        // GPUI scopes the key to the enclosing transcript row. The same bytes
        // in a second message or in the draft get an independent transform.
        let tab = self.tab;
        let viewer = matches!(self.frame, Frame::Viewer);
        let key = gpui::SharedString::from(format!("inline-photo-{tab}-{id}-{viewer}"));
        let state = window.use_keyed_state(key, cx, |_, cx| {
            cx.on_release(|s: &mut PhotoState, cx| {
                if let Some(Thumb::Ready(image)) = s.detail.take() {
                    cx.drop_image(image, None);
                }
            })
            .detach();
            PhotoState::default()
        });
        let zoom = state.read(cx).view.zoom;
        let offset = state.read(cx).view.offset;
        let pull = state.read(cx).reply_pull.unwrap_or(0.).clamp(0., REPLY_DISTANCE + 12.);
        let size = self.bitmap.size(0);
        let detail = self.detail_bytes.filter(|_| {
            size.width.0.max(size.height.0) >= THUMB_PX as i32 && state.read(cx).detail.is_none()
        });
        let bitmap = match &state.read(cx).detail {
            Some(Thumb::Ready(data)) => data.clone(),
            _ => self.bitmap,
        };
        // Use the true aspect for a full-screen shot, but never let a delayed
        // detail decode resize a measured transcript row.
        let bitmap_size = bitmap.size(0);
        let dimensions = if viewer { bitmap_size } else { size };
        let aspect = dimensions.width.0 as f32 / dimensions.height.0 as f32;
        let frame = div()
            .id(("open-photo", id))
            .debug_selector(move || format!("open-photo-{id}"))
            .relative()
            .max_w_full()
            .flex_none()
            .overflow_hidden()
            .when(!viewer, |frame| frame.rounded(px(PHOTO_RADIUS)));
        let frame = match &self.frame {
            Frame::Draft(_) => frame.size(px(DRAFT_PHOTO)),
            Frame::Prompt => {
                let tile = prompt_tile(&bitmap);
                frame.w(tile.width).h(tile.height)
            }
            Frame::Viewer => frame.size_full(),
            // Size from the column (not the screen) and keep tall screenshots
            // contained. Zoom affects only the bitmap, never row measurements.
            Frame::Reply => frame
                .w_full()
                .aspect_ratio(aspect)
                .min_h(px(44.))
                .max_h(px(MAX_HEIGHT)),
        };
        // A waking chat still owns the photo in the draft. Give it the same
        // visible edge as the prompt, including a black image on a dark canvas.
        let framed = !viewer;
        frame
            .cursor_pointer()
            .a11y_button(if zoom > 1. {
                "Fit image"
            } else if matches!(self.frame, Frame::Draft(_)) {
                "Preview full photo"
            } else if self.reply.is_some() {
                "Zoom image in place. Swipe right to reply."
            } else {
                "Zoom image in place"
            })
            .when(pull > 0., |frame| {
                let t = Theme::get(cx);
                let color = if pull >= REPLY_DISTANCE { t.text_strong } else { t.text_muted };
                frame.child(div().absolute().left_0().top_0().bottom_0().w(px(pull))
                    .overflow_hidden().flex().items_center().justify_center()
                    .child(crate::app::label("Reply", color, 12.).whitespace_nowrap()
                        .debug_selector(|| "photo-reply-swipe".into())))
            })
            .child(
                div()
                    .debug_selector({
                        let size = bitmap_size;
                        move || format!("photo-source-{id}-{}x{}", size.width.0, size.height.0)
                    })
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .debug_selector(move || format!("inline-bitmap-{id}"))
                            .relative()
                            .left(offset.x + px(pull))
                            .top(offset.y)
                            .w(relative(zoom))
                            .h(relative(zoom))
                            .flex_none()
                            .child(if framed {
                                framed_photo(bitmap, zoom, offset).into_any_element()
                            } else {
                                gpui::img(gpui::ImageSource::Render(bitmap))
                                    .size_full()
                                    .object_fit(ObjectFit::Contain)
                                    .into_any_element()
                            }),
                    ),
            )
            .when_some(detail, |d, bytes| {
                d.child(load_detail(state.clone(), bytes, viewer))
            })
            .child(gestures(state.clone(), aspect, tab, self.reply))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                if let Frame::Draft(owner) = &self.frame
                    && state.read(cx).view.zoom == 1.
                {
                    let _ = owner.update(cx, |app, cx| app.open_draft_photo(tab, id, window, cx));
                    return;
                }
                state.update(cx, |s, cx| {
                    if s.view.zoom > 1. {
                        s.view.fit();
                    } else {
                        s.view.zoom = 2.;
                    }
                    cx.notify();
                });
            })
    }
}
