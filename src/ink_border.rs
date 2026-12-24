//! Chrome uses one calm ink stroke, including the header tabs and composer.
//! Canvases are absolute, non-interactive children. Never change the positioning
//! of their parent: a drawer, menu or map card may itself be absolute.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    rc::Rc,
    sync::Arc,
};

use gpui::{
    AppContext, Bounds, Hsla, IntoElement, ParentElement, Pixels, RenderImage, Styled, Window,
    canvas, div, point, px, size,
};

mod flow;
pub(crate) use flow::inkflow;

/// Logical px from the card edge to the stroke centre.
const STROKE_INSET: f32 = 1.75;
const RULE_WIDTH: f32 = 4.;
const MAX_CACHED: usize = 96;

#[derive(Clone, Copy, PartialEq)]
enum Stroke {
    Frame { radius: u32, focused: bool },
    Horizontal,
    Vertical,
    TabMark { progress: f32 },
    Flow { progress: f32, animated: bool },
    Voice(u8),
}

type Key = (u32, u32, Stroke, [u8; 4], u32);

thread_local! {
    static FRAMES: RefCell<VecDeque<(Key, Arc<RenderImage>)>> = RefCell::default();
}

fn image(w: u32, h: u32, stroke: Stroke, ink: Hsla, window: &mut Window) -> Arc<RenderImage> {
    let scale = window.scale_factor().clamp(1., 2.);
    let color = bgra(ink);
    let key = (w, h, stroke, color, scale.to_bits());
    FRAMES.with(|frames| {
        let mut frames = frames.borrow_mut();
        if let Some(i) = frames.iter().rposition(|(k, _)| *k == key) {
            let hit = frames.remove(i).unwrap();
            let image = hit.1.clone();
            frames.push_back(hit);
            return image;
        }
        let alpha = match stroke {
            Stroke::Frame { radius, focused } => crate::ink::outline(
                w as usize,
                h as usize,
                radius as f32,
                STROKE_INSET * scale,
                if focused { scale } else { 0. },
            ),
            Stroke::TabMark { progress } | Stroke::Flow { progress, .. } => {
                tab_mask(w as usize, h as usize, scale, progress)
            }
            Stroke::Voice(slot) => crate::ink::voice_stroke(w as usize, h as usize, slot),
            Stroke::Horizontal | Stroke::Vertical => {
                crate::ink::rule(w as usize, h as usize, stroke == Stroke::Vertical)
            }
        };
        let image = Arc::new(if let Stroke::Flow { animated, .. } = stroke {
            flow::stamps(w, h, color, &alpha, animated)
        } else {
            let mut buf = image::RgbaImage::new(w, h);
            for (px, a) in buf.pixels_mut().zip(alpha) {
                // GPUI sprites are BGRA, straight alpha.
                *px = image::Rgba([color[0], color[1], color[2], (a * color[3] as f32).round() as u8]);
            }
            RenderImage::new(vec![image::Frame::new(buf)])
        });
        // A resizing control should not evict the entire, still-visible UI.
        if frames.len() >= MAX_CACHED && let Some((_, old)) = frames.pop_front() {
            let _ = window.drop_image(old);
        }
        frames.push_back((key, image.clone()));
        image
    })
}

fn paint(bounds: Bounds<Pixels>, stroke: Stroke, ink: Hsla, window: &mut Window) {
    let scale = window.scale_factor().clamp(1., 2.);
    let w = (f32::from(bounds.size.width) * scale).round().clamp(1., 2048.) as u32;
    let h = (f32::from(bounds.size.height) * scale).round().clamp(1., 2048.) as u32;
    let image = image(w, h, stroke, ink, window);
    let _ = window.paint_image(bounds, bounds, Default::default(), image, 0, false);
}

/// A fixed, small source for changing map bounds and large transcript cards.
/// Paint its corners at native scale and stretch only *along* each straight
/// edge. This neither scales the line weight with zoom nor caches a screenful
/// of transparent pixels for every frame of a pinch.
const TILE: f32 = 144.;

fn bands(start: Pixels, length: Pixels, cap: f32) -> [(Pixels, Pixels, Pixels, Pixels); 3] {
    let edge = (length / 2.).min(px(cap));
    let end = start + length;
    let dst = [start, start + edge, end - edge, end];
    let src = [0., cap, TILE - cap, TILE];
    std::array::from_fn(|i| {
        let span = dst[i + 1] - dst[i];
        let factor = span / (src[i + 1] - src[i]);
        // Visible strip, then the full image positioned behind that clip.
        (dst[i], span, dst[i] - factor * src[i], factor * TILE)
    })
}

pub(crate) fn paint_sliced(bounds: Bounds<Pixels>, radius: f32, focused: bool, ink: Hsla, window: &mut Window) {
    let scale = window.scale_factor().clamp(1., 2.);
    let radius = ((radius - STROKE_INSET).max(0.) * scale).round() as u32;
    let n = (TILE * scale).round() as u32;
    let image = image(n, n, Stroke::Frame { radius, focused }, ink, window);
    let cap = ((radius as f32 + STROKE_INSET * scale + 3.).ceil() / scale).min(TILE / 3.);
    let cols = bands(bounds.left(), bounds.size.width, cap);
    let rows = bands(bounds.top(), bounds.size.height, cap);
    for (i, (x, w, sx, sw)) in cols.into_iter().enumerate() {
        for (j, (y, h, sy, sh)) in rows.into_iter().enumerate() {
            if (i == 1 && j == 1) || w <= px(0.) || h <= px(0.) {
                continue; // No centre, including when two corners meet.
            }
            let clip = Bounds::new(point(x, y), size(w, h));
            let full = Bounds::new(point(sx, sy), size(sw, sh));
            let _ = window.paint_image(clip, full, Default::default(), image.clone(), 0, false);
        }
    }
}

/// Non-interactive overlay for live windows and strip outlines.
pub fn map_frame(radius: f32, ink: Hsla, focused: bool) -> impl IntoElement {
    canvas(|_, _, _| {}, move |bounds, _, window, _| {
        paint_sliced(bounds, radius, focused, ink, window)
    })
    .absolute()
    .inset_0()
}

/// Keep the original pixel-for-pixel pen on controls like the tabs and input.
pub fn ink_frame(radius: f32, ink: Hsla) -> impl IntoElement {
    canvas(|_, _, _| {}, move |bounds, _, window, _| {
        let w = f32::from(bounds.size.width);
        let h = f32::from(bounds.size.height);
        if w * h > 65_536. && radius <= TILE / 4. {
            paint_sliced(bounds, radius, false, ink, window);
        } else {
            let scale = window.scale_factor().clamp(1., 2.);
            let radius = ((radius - STROKE_INSET).max(0.) * scale).round() as u32;
            paint(bounds, Stroke::Frame { radius, focused: false }, ink, window);
        }
    })
    .absolute()
    .inset_0()
}

fn horizontal(ink: Hsla) -> impl IntoElement + Styled {
    canvas(|_, _, _| {}, move |bounds, _, window, _| paint(bounds, Stroke::Horizontal, ink, window))
        .absolute()
        .left_0()
        .right_0()
        .h(px(RULE_WIDTH))
}

fn vertical(ink: Hsla) -> impl IntoElement + Styled {
    canvas(|_, _, _| {}, move |bounds, _, window, _| paint(bounds, Stroke::Vertical, ink, window))
        .absolute()
        .top_0()
        .bottom_0()
        .w(px(RULE_WIDTH))
}

/// The vertical tabs and horizontal focus stroke use the same round pen.
fn tab_mask(w: usize, h: usize, scale: f32, progress: f32) -> Vec<f32> {
    let radius = w.min(h) as f32 / 2.;
    let offset = |i: usize, len: usize| (radius - (i.min(len - 1 - i) as f32 + 0.5)).max(0.);
    let mut mask = vec![0.; w * h];
    for (y, row) in mask.chunks_exact_mut(w).enumerate() {
        let dy = offset(y, h);
        for (x, alpha) in row.iter_mut().enumerate() {
            *alpha = (radius + 0.5 - offset(x, w).hypot(dy)).clamp(0., 1.);
        }
    }
    // Shade the finished pen stroke, not two separately capped segments.
    // Only the boundary row can be partially filled. Flow stretches rows
    // horizontally, so the fill line stays put while the pressure travels.
    const TRACK: f32 = 0.44;
    let mut ink = crate::ink::pen(&mask, w, h, 0.35 * scale);
    let filled = progress * h as f32;
    for (y, row) in ink.chunks_exact_mut(w).enumerate() {
        let coverage = (filled - y as f32).clamp(0., 1.);
        for alpha in row {
            *alpha *= TRACK + (1. - TRACK) * coverage;
        }
    }
    ink
}

pub fn tab_mark(width: f32, height: f32, ink: Hsla, progress: f32) -> gpui::Div {
    div().flex_none().w(px(width)).h(px(height)).child(
        canvas(|_, _, _| {}, move |bounds, _, window, _| {
            paint(bounds, Stroke::TabMark { progress }, ink, window)
        }).size_full(),
    )
}

/// Stretch just the length of the same stroke as the signal changes. Two
/// stamps per slot (dot and line) keep the frame cache independent of RMS.
pub fn voice_mark(slot: u8, width: f32, height: f32, ink: Hsla) -> gpui::Div {
    div().flex_none().w(px(width)).h(px(height)).child(
        canvas(|_, _, _| {}, move |bounds, _, window, _| {
            if bounds.size.height <= px(0.) { return; }
            // A tiny sound is a slightly elongated dot, not a squashed curve.
            let h = if bounds.size.height <= px(4.) { 6 } else { 48 };
            let stamp = image(12, h, Stroke::Voice(slot), ink, window);
            let area = Bounds::centered_at(bounds.center(), size(px(4.), bounds.size.height));
            let _ = window.paint_image(area, area, Default::default(), stamp, 0, false);
        }).size_full(),
    )
}

/// Centre the stroke on the old one-pixel layout slot without clipping the wobble.
pub fn ink_divider(ink: Hsla) -> gpui::Div {
    div().h(px(1.)).child(horizontal(ink).top(px((1. - RULE_WIDTH) / 2.)))
}

pub trait InkBorder: ParentElement + Styled + Sized {
    fn ink_border(self, radius: f32, ink: Hsla) -> Self {
        self.child(ink_frame(radius, ink))
    }
    fn ink_top(self, ink: Hsla) -> Self {
        self.child(horizontal(ink).top_0())
    }
    fn ink_bottom(self, ink: Hsla) -> Self {
        self.child(horizontal(ink).bottom_0())
    }
    fn ink_left(self, ink: Hsla) -> Self {
        self.child(vertical(ink).left_0())
    }
    fn ink_right(self, ink: Hsla) -> Self {
        self.child(vertical(ink).right_0())
    }
}

impl<T: ParentElement + Styled> InkBorder for T {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    Svg(&'static str),
    Kernel { active: bool },
}

impl From<&'static str> for Icon {
    fn from(path: &'static str) -> Self {
        Self::Svg(path)
    }
}

type IconKey = (Icon, u32, u32, [u8; 4]);

thread_local! {
    static ICONS: RefCell<HashMap<IconKey, Option<Arc<RenderImage>>>> = RefCell::default();
}

/// Static ink stamps share a tint and size cache. Neither kind ticks a spinner.
pub fn ink_icon(icon: impl Into<Icon>, w: f32, h: f32, ink: Hsla) -> impl IntoElement {
    let icon = icon.into();
    canvas(|_, _, _| {}, move |bounds, _, window, _| {
        let scale = window.scale_factor().clamp(1., 3.);
        let pw = (f32::from(bounds.size.width) * scale).round().clamp(1., 512.) as u32;
        let ph = (f32::from(bounds.size.height) * scale).round().clamp(1., 512.) as u32;
        let color = bgra(ink);
        let image = ICONS.with(|icons| {
            icons
                .borrow_mut()
                .entry((icon, pw, ph, color))
                .or_insert_with(|| match icon {
                    Icon::Svg(path) => render_icon(path, pw, ph, scale, color),
                    Icon::Kernel { active } => {
                        let n = pw.min(ph);
                        Some(tint(&kernel_mask(active, n), n, color))
                    }
                })
                .clone()
        });
        if let Some(image) = image {
            let _ = window.paint_image(bounds, bounds, Default::default(), image, 0, false);
        }
    })
    .flex_none()
    .w(px(w))
    .h(px(h))
}

fn kernel_mask(active: bool, side: u32) -> image::GrayImage {
    use crate::ink::KERNEL_SIDE;
    let alpha: &[u8; KERNEL_SIDE * KERNEL_SIDE] = if active {
        include_bytes!(concat!(env!("OUT_DIR"), "/kernel-active.alpha"))
    } else {
        include_bytes!(concat!(env!("OUT_DIR"), "/kernel-empty.alpha"))
    };
    let n = KERNEL_SIDE as u32;
    let mask = image::ImageBuffer::<image::Luma<u8>, _>::from_raw(n, n, &alpha[..]).unwrap();
    image::imageops::resize(&mask, side, side, image::imageops::FilterType::Lanczos3)
}

fn bgra(ink: Hsla) -> [u8; 4] {
    let rgb = ink.to_rgb();
    [
        (rgb.b * 255.) as u8,
        (rgb.g * 255.) as u8,
        (rgb.r * 255.) as u8,
        (ink.a * 255.) as u8,
    ]
}

fn render_icon(path: &str, w: u32, h: u32, scale: f32, color: [u8; 4]) -> Option<Arc<RenderImage>> {
    use gpui::AssetSource;
    let data = crate::Assets.load(path).ok()??;
    let tree = resvg::usvg::Tree::from_data(&data, &Default::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
    let size = tree.size();
    let fit = (w as f32 / size.width()).min(h as f32 / size.height());
    let dx = (w as f32 - size.width() * fit) / 2.;
    let dy = (h as f32 - size.height() * fit) / 2.;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(fit, fit).post_translate(dx, dy),
        &mut pixmap.as_mut(),
    );
    let mask: Vec<f32> = pixmap.pixels().iter().map(|p| p.alpha() as f32 / 255.).collect();
    let alpha = crate::ink::pen(&mask, w as usize, h as usize, 0.35 * scale);
    let mut buf = image::RgbaImage::new(w, h);
    for (px, a) in buf.pixels_mut().zip(alpha) {
        *px = image::Rgba([color[0], color[1], color[2], (a * color[3] as f32).round() as u8]);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}

/// GPUI refreshes on activation, but not when an occluded window is revealed.
/// Share one observer per window, only while it contains visible ink elements.
pub(crate) fn window_visible(window: &mut Window) -> bool {
    struct WakeOnReveal {
        _subscription: gpui::Subscription,
    }
    window.with_element_state(
        &Default::default(),
        |state: Option<WakeOnReveal>, window| {
            let state = state.unwrap_or_else(|| WakeOnReveal {
                _subscription: window.observe_window_visibility(|visibility, window, _| {
                    if visibility.is_visible() {
                        window.refresh();
                    }
                }),
            });
            (window.is_visible(), state)
        },
    )
}

/// Keep a stable child view without use_state's parent notification. GPUI can
/// splice a fixed-size canvas into the retained layout when only it changes.
/// As with use_state, repeated items need their own enclosing element IDs.
pub(crate) fn retained_ink<T: Clone + PartialEq + gpui::Render + 'static>(
    props: T,
    window: &mut Window,
    cx: &mut gpui::App,
) -> gpui::Entity<T> {
    window.with_global_id("ink-view".into(), |id, window| {
        window.with_element_state(id, |old: Option<(T, gpui::Entity<T>)>, _| {
            let state = old
                .filter(|(previous, _)| *previous == props)
                .unwrap_or_else(|| (props.clone(), cx.new(|_| props)));
            (state.1.clone(), state)
        })
    })
}

const SPIN_FRAMES: usize = crate::spin_math::FRAMES as usize;

/// Coverage is shared across colours. Static spinners need only frame zero.
#[derive(Default)]
struct Alpha {
    frames: Vec<Vec<u8>>,
    waiting: HashMap<gpui::AnyWindowHandle, HashSet<gpui::EntityId>>,
}

type SpinKey = (crate::ink::Shape, u32, [u8; 4], usize);

#[derive(Default)]
struct Spinners {
    alpha: HashMap<(crate::ink::Shape, u32), Alpha>,
    /// Coloured frames, built lazily from `alpha` as each one is shown.
    images: HashMap<SpinKey, Arc<RenderImage>>,
}

thread_local! {
    static SPINNERS: RefCell<Spinners> = RefCell::default();
}

/// A tiny turning ink donut: the hero's pen as a busy indicator.
#[track_caller]
pub fn ink_spinner(side: f32, ink: Hsla) -> impl IntoElement {
    ink_object_spinner(crate::ink::Shape::Donut, side, ink)
}

/// A product object (donut, gear, form tower) turning in ink.
///
/// Each (object, size) is raymarched off the main thread and tinted on demand.
#[track_caller]
pub fn ink_object_spinner(shape: crate::ink::Shape, side: f32, ink: Hsla) -> impl IntoElement {
    Spinner {
        shape,
        side,
        color: bgra(ink),
        site: std::panic::Location::caller(),
    }
}

#[derive(Clone, Copy, PartialEq, IntoElement)]
struct Spinner {
    shape: crate::ink::Shape,
    side: f32,
    color: [u8; 4],
    site: &'static std::panic::Location<'static>,
}

impl gpui::RenderOnce for Spinner {
    fn render(self, window: &mut Window, cx: &mut gpui::App) -> impl IntoElement {
        window.with_id(self.site, |window| retained_ink(self, window, cx))
    }
}

impl gpui::Render for Spinner {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let spinner = *self;
        canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| spinner.paint(bounds, window, cx),
        )
        .flex_none()
        .size(px(self.side))
    }
}

fn spinner_pixels(side: f32, scale: f32) -> u32 {
    // On low-DPI displays share one texture just above the largest 22pt
    // slot. An odd side samples the axis and keeps the 14pt donut open.
    (side * scale.clamp(1., 3.)).round().clamp(23., 192.) as u32
}

impl Spinner {
    fn paint(self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut gpui::App) {
        let Self { shape, color, .. } = self;
        if color[3] == 0
            || bounds.intersect(&window.content_mask().bounds).is_empty()
            || !window_visible(window)
        {
            return;
        }
        let n = spinner_pixels(bounds.size.width.into(), window.scale_factor());
        let animate = window.is_window_active() && !crate::system::reduce_motion();
        let count = if animate { SPIN_FRAMES } else { 1 };
        SPINNERS.with(|s| {
            let Spinners { alpha, images } = &mut *s.borrow_mut();
            let alpha = alpha.entry((shape, n)).or_default();
            if alpha.frames.len() < count {
                if alpha.waiting.is_empty() {
                    render_alpha(shape, n, alpha.frames.len()..count, cx);
                }
                alpha
                    .waiting
                    .entry(window.window_handle())
                    .or_default()
                    .insert(window.current_view());
                if alpha.frames.is_empty() {
                    return;
                }
            }
            // Keep the static frame during activation. Completion, not a
            // polling timer, wakes the view when the other frames arrive.
            let frame = if animate && alpha.frames.len() == SPIN_FRAMES {
                next_frame(window, cx)
            } else {
                0
            };
            if images.len() > 1024 {
                images.clear();
            }
            let image = images
                .entry((shape, n, color, frame))
                .or_insert_with(|| tint(&alpha.frames[frame], n, color))
                .clone();
            let _ = window.paint_image(bounds, bounds, Default::default(), image, 0, false);
        });
    }
}

/// One timer per window at the existing frame boundaries (~22 Hz). Dropping
/// the last painted spinner or Inkflow mark cancels it with its element state.
fn next_frame(window: &mut Window, cx: &mut gpui::App) -> usize {
    #[derive(Default)]
    struct Tick {
        epoch: Option<std::time::Instant>,
        views: Rc<RefCell<HashSet<gpui::EntityId>>>,
        timer: Option<gpui::Task<()>>,
    }
    window.with_element_state(&Default::default(), |tick: Option<Tick>, window| {
        let mut tick = tick.unwrap_or_default();
        let now = cx.background_executor().now();
        let ms = now
            .duration_since(*tick.epoch.get_or_insert(now))
            .as_millis() as u64;
        if tick.views.borrow().is_empty() {
            let wait = crate::spin_math::wait_ms(ms);
            let handle = window.window_handle();
            let views = tick.views.clone();
            tick.timer = Some(cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(wait))
                    .await;
                let _ = handle.update(cx, |_, window, cx| {
                    let mut views = views.borrow_mut();
                    if window.is_visible() && window.is_window_active() {
                        for view in views.drain() {
                            cx.notify(view);
                        }
                    } else {
                        views.clear();
                    }
                });
            }));
        }
        tick.views.borrow_mut().insert(window.current_view());
        (crate::spin_math::frame_at(ms) as usize, tick)
    })
}

fn render_alpha(
    shape: crate::ink::Shape,
    n: u32,
    range: std::ops::Range<usize>,
    cx: &mut gpui::App,
) {
    let task = cx.background_executor().spawn(async move {
        let n = n as usize;
        range
            .map(|i| {
                let a = i as f32 / SPIN_FRAMES as f32 * std::f32::consts::TAU;
                crate::ink::draw_shape(shape, shape.spin(a), n, n)
                    .into_iter()
                    .map(crate::spin_math::quantize)
                    .collect()
            })
            .collect::<Vec<Vec<u8>>>()
    });
    cx.spawn(async move |cx| {
        let frames = task.await;
        let waiting = SPINNERS.with(|s| {
            let mut s = s.borrow_mut();
            let alpha = s.alpha.entry((shape, n)).or_default();
            alpha.frames.extend(frames);
            std::mem::take(&mut alpha.waiting)
        });
        for (handle, views) in waiting {
            let _ = handle.update(cx, |_, window, cx| {
                if window.is_visible() {
                    for view in views {
                        cx.notify(view);
                    }
                }
            });
        }
    })
    .detach();
}

fn tint(alpha: &[u8], n: u32, color: [u8; 4]) -> Arc<RenderImage> {
    let mut buf = image::RgbaImage::new(n, n);
    for (px, &a) in buf.pixels_mut().zip(alpha) {
        *px = image::Rgba([color[0], color[1], color[2], crate::spin_math::tint(a, color[3])]);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(buf)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_icons_share_a_frame_and_read_without_color() {
        let (frame, kernel) = crate::ink::kernel_icons();
        let n = crate::ink::KERNEL_SIDE as u32;
        assert_eq!(kernel_mask(false, n).into_raw(), frame);
        assert_eq!(kernel_mask(true, n).into_raw(), kernel);
        for side in [16, 20, 22, 32, 40, 60, 66] {
            let empty = kernel_mask(false, side);
            let full = kernel_mask(true, side);
            let center = side / 2;
            assert!(empty[(center, center)][0] < 8);
            assert!(full[(center, center)][0] > 145);
            let mut rim = 0;
            for (x, y, p) in empty.enumerate_pixels() {
                if p[0] > 76 {
                    rim += 1;
                }
                if x.abs_diff(center).max(y.abs_diff(center)) > side / 3 {
                    assert!(p[0].abs_diff(full[(x, y)][0]) < 6);
                }
            }
            assert!(rim > side * side / 8, "faint {side}px kernel frame");
        }
    }

    #[test]
    fn spinner_frames_leave_clear_margins_and_an_open_resting_donut() {
        assert_eq!(spinner_pixels(14., 1.), 23);
        assert_eq!(spinner_pixels(20., 1.), 23);
        assert_eq!(spinner_pixels(16., 2.), 32);
        assert_eq!(spinner_pixels(20., 3.), 60);
        assert_eq!(spinner_pixels(22., 4.), 66);
        for n in [spinner_pixels(14., 1.), spinner_pixels(14., 2.)] {
            check_spinner_cycle(n as usize);
        }
    }

    fn check_spinner_cycle(n: usize) {
        use crate::ink::{Shape, draw_shape};
        for shape in Shape::ALL {
            for frame in 0..SPIN_FRAMES {
                let a = frame as f32 / SPIN_FRAMES as f32 * std::f32::consts::TAU;
                let alpha = draw_shape(shape, shape.spin(a), n, n);
                let coverage = alpha.iter().sum::<f32>() / alpha.len() as f32;
                assert!(
                    (0.04..0.22).contains(&coverage),
                    "{shape:?} {n}px frame {frame}: {coverage}"
                );
                for row in alpha.chunks_exact(n) {
                    assert_eq!((row[0], row[n - 1]), (0., 0.), "{shape:?} {frame}");
                }
                assert!(
                    alpha[..n]
                        .iter()
                        .chain(&alpha[n * (n - 1)..])
                        .all(|&a| a == 0.)
                );
                if shape == Shape::Donut && frame == 0 {
                    let center = (n / 2) * n + n / 2;
                    assert_eq!(alpha[center], 0.);
                    assert!(alpha[center + n / 4] > 0.);
                }
            }
        }
    }

    struct SpinnerRow(f32);

    impl gpui::Render for SpinnerRow {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div().relative().size(px(12.)).overflow_hidden().child(
                div()
                    .absolute()
                    .top(px(self.0))
                    .flex()
                    .child(ink_spinner(4., gpui::black()))
                    .child(ink_spinner(4., gpui::black())),
            )
        }
    }

    #[gpui::test]
    fn spinner_only_ticks_visible_ready_views(cx: &mut gpui::TestAppContext) {
        use gpui::WindowVisibility::{Hidden, Visible};
        let _settings = crate::system::settings_fixture(1., false, false);
        let (row, cx) = cx.add_window_view(|window, _| {
            window.set_view_retention(true);
            SpinnerRow(12.)
        });
        let frames = || {
            SPINNERS.with(|s| {
                s.borrow()
                    .alpha
                    .values()
                    .map(|a| a.frames.len())
                    .sum::<usize>()
            })
        };
        let advance = |cx: &mut gpui::VisualTestContext, ms| {
            cx.update(|window, _| window.reset_layout_stats());
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(ms));
            cx.run_until_parked();
            cx.update(|window, _| window.layout_stats())
        };
        assert_eq!(frames(), 0, "fully clipped");
        cx.simulate_visibility_change(Hidden);
        row.update(cx, |row, cx| {
            row.0 = 10.; // Two pixels now inside the content mask.
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(frames(), 0, "hidden window");
        cx.simulate_visibility_change(Visible);
        cx.run_until_parked();
        assert_eq!(frames(), 1, "inactive window shares one static frame");
        assert_eq!(advance(cx, 1000).frames, 0);

        let reduce = crate::system::settings_fixture(1., true, false);
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert_eq!(frames(), 1, "Reduce Motion");
        assert_eq!(advance(cx, 1000).frames, 0);
        drop(reduce);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert_eq!(frames(), SPIN_FRAMES);
        assert_eq!(advance(cx, 44).frames, 0);
        let stats = advance(cx, 1);
        assert_eq!(stats.frames, 1, "shared frame boundary");
        assert_eq!(stats.views_built, 2, "two independently retained siblings");
        assert_eq!(stats.views_reused, 1, "no parent layout rebuild");
        assert!(SPINNERS.with(|s| s.borrow().images.keys().any(|key| key.3 == 1)));

        cx.simulate_visibility_change(Hidden);
        assert_eq!(advance(cx, 1000).frames, 0);
        cx.simulate_visibility_change(Visible);
        cx.run_until_parked();
        assert_eq!(advance(cx, 45).frames, 1, "resumed on reveal");
        row.update(cx, |row, cx| {
            row.0 = 12.;
            cx.notify();
        });
        assert_eq!(advance(cx, 1000).frames, 0, "scrolled out of sight");
    }

    #[gpui::test]
    fn spinner_alpha_survives_closing_the_first_window(cx: &mut gpui::TestAppContext) {
        let first = cx.add_window(|_, _| SpinnerRow(0.));
        let _second = cx.add_window(|_, _| SpinnerRow(0.));
        SPINNERS.with(|s| {
            let s = s.borrow();
            assert_eq!(s.alpha.len(), 1);
            assert_eq!(s.alpha.values().next().unwrap().waiting.len(), 2);
        });
        first
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert!(SPINNERS.with(|s| !s.borrow().images.is_empty()));
    }

    #[test]
    fn rules_have_the_same_steady_pen_in_both_directions() {
        for width in [4, 8] {
            let horizontal = crate::ink::rule(192, width, false);
            let vertical = crate::ink::rule(width, 192, true);
            assert_eq!(vertical, crate::ink::rule(width, 192, true));
            let mut min = 1f32;
            let mut max = -1f32;
            for (i, row) in vertical.chunks_exact(width).enumerate() {
                let mut moment = 0.;
                for (j, &a) in row.iter().enumerate() {
                    assert_eq!(a, horizontal[j * 192 + i]);
                    moment += (j as f32 + 0.5 - width as f32 / 2.) * a;
                }
                let mass = row.iter().sum::<f32>();
                assert!((0.95..1.9).contains(&mass), "no gaps or double lines");
                min = min.min(moment / mass);
                max = max.max(moment / mass);
            }
            assert!(min >= -0.6 && max <= 0.6 && max - min > 0.25);
        }
    }

    #[test]
    fn map_cursor_has_more_ink_without_filling_the_panel() {
        for scale in [1., 2.] {
            let side = (TILE * scale) as usize;
            let mask = |emphasis| crate::ink::outline(side, side, 5. * scale, STROKE_INSET * scale, emphasis);
            let thin = mask(0.);
            let bold = mask(scale);
            assert!(thin.iter().zip(&bold).all(|(a, b)| a <= b));
            assert!(bold.iter().sum::<f32>() > 1.3 * thin.iter().sum::<f32>());
            for row in bold.chunks_exact(side).skip(20).take(side - 40) {
                assert!(row[20..side - 20].iter().all(|&a| a == 0.));
            }
        }
    }

    #[test]
    fn zoom_strips_join_at_tiny_and_offscreen_panel_bounds() {
        for width in [0.5, 7., 36., 43.25, 389., 4096.] {
            let start = px(-34.125);
            let slices = bands(start, px(width), 18.);
            let mut edge = start;
            for (pos, len, origin, total) in slices {
                assert_eq!(pos, edge);
                assert!(len >= px(0.) && origin <= pos && pos + len <= origin + total);
                edge += len;
            }
            assert_eq!(edge, start + px(width));
            assert_eq!(slices[0].1, px(18f32.min(width / 2.)));
            assert_eq!(slices[0].1, slices[2].1);
        }
    }

    #[test]
    fn collapsed_tab_marks_stay_filled_at_phone_widths() {
        for (width, height) in [(1, 10), (3, 14), (4, 18), (5, 20), (6, 24), (8, 2), (14, 2)] {
            for scale in [1, 2] {
                let (w, h) = (width * scale, height * scale);
                let mask = tab_mask(w, h, scale as f32, 1.);
                assert_eq!(mask, tab_mask(w, h, scale as f32, 1.));
                assert!(mask.chunks_exact(w).all(|row| row[w / 2] > 0.45));
                assert!(mask.chunks_exact(w).nth(h / 2).unwrap().iter().all(|&a| a > 0.45));
                if width == 6 {
                    assert!(mask[0] < mask[w / 2]); // rounded cap
                    let center = |y: usize| mask[y * w + w / 2];
                    assert!((w..h - w).any(|y| center(y) != center(y - 1)));
                }
            }
        }
    }

    #[test]
    fn tab_progress_fills_from_the_top_over_a_visible_track() {
        for (w, h, scale) in [(1, 24, 1.), (6, 48, 2.), (12, 48, 2.)] {
            let mask = |progress| tab_mask(w, h, scale, progress);
            let empty = mask(0.);
            let full = mask(1.);
            for y in 0..h {
                let center = y * w + w / 2;
                assert!(empty[center] > 0. && empty[center] < full[center] / 2.);
            }
            for quarters in 1..=3 {
                let partial = mask(quarters as f32 / 4.);
                let split = quarters * h / 4 * w;
                assert_eq!(partial[..split], full[..split]);
                assert_eq!(partial[split..], empty[split..]);
            }
            let fractional = mask(0.5 + 0.5 / h as f32);
            let edge = h / 2 * w + w / 2;
            assert!(empty[edge] < fractional[edge] && fractional[edge] < full[edge]);
        }
    }

    #[test]
    fn converted_control_icons_have_visible_ink() {
        for (name, w, h) in [
            ("icons/arrow-up.svg", 20, 20),
            ("icons/camera.svg", 24, 24),
            ("icons/gallery.svg", 24, 24),
            ("icons/file.svg", 24, 24),
            ("icons/play.svg", 24, 24),
            ("icons/git-branch.svg", 13, 13),
            ("icons/cloud.svg", 13, 13),
            ("icons/laptop.svg", 14, 11),
            ("icons/refresh.svg", 17, 17),
            ("icons/microphone.svg", 20, 26),
        ] {
            let icon = render_icon(name, w, h, 1., [255; 4]).expect(name);
            let bytes = icon.as_bytes(0).unwrap();
            assert!(bytes.chunks_exact(4).any(|px| px[3] > 128), "{name}");
            assert!(bytes.chunks_exact(4).any(|px| px[3] == 0), "{name}");
        }
    }
}
