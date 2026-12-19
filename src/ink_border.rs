//! Chrome uses one calm ink stroke, including the header tabs and composer.
//! Canvases are absolute, non-interactive children. Never change the positioning
//! of their parent: a drawer, menu or map card may itself be absolute.

use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    sync::Arc,
};

use gpui::{
    Bounds, Hsla, IntoElement, ParentElement, Pixels, RenderImage, Styled, Window, canvas, div,
    point, px, size,
};

/// Logical px from the card edge to the stroke centre.
const STROKE_INSET: f32 = 1.75;
const RULE_WIDTH: f32 = 4.;
const MAX_CACHED: usize = 96;

#[derive(Clone, Copy, PartialEq)]
enum Stroke {
    Frame { radius: u32, focused: bool },
    Horizontal,
    Vertical,
    TabMark,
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
            Stroke::TabMark => tab_mask(w as usize, h as usize, scale),
            Stroke::Horizontal | Stroke::Vertical => {
                crate::ink::rule(w as usize, h as usize, stroke == Stroke::Vertical)
            }
        };
        let mut buf = image::RgbaImage::new(w, h);
        for (px, a) in buf.pixels_mut().zip(alpha) {
            // GPUI sprites are BGRA, straight alpha.
            *px = image::Rgba([color[0], color[1], color[2], (a * color[3] as f32).round() as u8]);
        }
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buf)]));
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

fn paint_sliced(bounds: Bounds<Pixels>, radius: f32, focused: bool, ink: Hsla, window: &mut Window) {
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

/// A collapsed tab is a filled pen mark, not a tiny hollow frame. Use the
/// same pressure variation as the icons and keep its original hit area.
fn tab_mask(w: usize, h: usize, scale: f32) -> Vec<f32> {
    let radius = w as f32 / 2.;
    let mut mask = vec![0.; w * h];
    for (y, row) in mask.chunks_exact_mut(w).enumerate() {
        let end = (radius - (y.min(h - 1 - y) as f32 + 0.5)).max(0.);
        for (x, alpha) in row.iter_mut().enumerate() {
            let offset = x as f32 + 0.5 - radius;
            *alpha = (radius + 0.5 - offset.hypot(end)).clamp(0., 1.);
        }
    }
    crate::ink::pen(&mask, w, h, 0.35 * scale)
}

pub fn tab_mark(width: f32, height: f32, ink: Hsla) -> impl IntoElement {
    canvas(|_, _, _| {}, move |bounds, _, window, _| {
        paint(bounds, Stroke::TabMark, ink, window)
    })
    .flex_none()
    .w(px(width))
    .h(px(height))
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

type IconKey = (&'static str, u32, u32, [u8; 4]);

thread_local! {
    static ICONS: RefCell<HashMap<IconKey, Option<Arc<RenderImage>>>> = RefCell::default();
}

/// An SVG icon (stroke = currentColor) drawn with the ink pen.
pub fn ink_icon(path: &'static str, w: f32, h: f32, ink: Hsla) -> impl IntoElement {
    canvas(|_, _, _| {}, move |bounds, _, window, _| {
        let scale = window.scale_factor().clamp(1., 3.);
        let pw = (f32::from(bounds.size.width) * scale).round().clamp(1., 512.) as u32;
        let ph = (f32::from(bounds.size.height) * scale).round().clamp(1., 512.) as u32;
        let color = bgra(ink);
        let image = ICONS.with(|icons| {
            icons
                .borrow_mut()
                .entry((path, pw, ph, color))
                .or_insert_with(|| render_icon(path, pw, ph, scale, color))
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

const SPIN_FRAMES: usize = crate::spin_math::FRAMES as usize;

/// Ink coverage for every frame of one object at one pixel size. Rendered
/// once on a background thread and shared by every colour.
type Alpha = Arc<Vec<Vec<u8>>>;
type SpinKey = (crate::ink::Shape, u32, [u8; 4], usize);

#[derive(Default)]
struct Spinners {
    /// `None` while a background render is in flight.
    alpha: HashMap<(crate::ink::Shape, u32), Option<Alpha>>,
    /// Coloured frames, built lazily from `alpha` as each one is shown.
    images: HashMap<SpinKey, Arc<RenderImage>>,
    /// A repaint is already scheduled for the next frame boundary.
    tick: bool,
}

thread_local! {
    static SPINNERS: RefCell<Spinners> = RefCell::default();
}

/// A tiny turning ink donut: the hero's pen as a busy indicator.
pub fn ink_spinner(side: f32, ink: Hsla) -> impl IntoElement {
    ink_object_spinner(crate::ink::Shape::Donut, side, ink)
}

/// A product object (donut, gear, kernel, form tower) turning in ink.
///
/// Cost: each (object, size) is raymarched once off the main thread; frames
/// are tinted on demand (a few thousand byte writes) and cached. Instead of
/// requesting every vsync, the window repaints only when the frame index
/// changes (~22 Hz), and one timer serves every spinner on screen.
pub fn ink_object_spinner(shape: crate::ink::Shape, side: f32, ink: Hsla) -> impl IntoElement {
    canvas(|_, _, _| {}, move |bounds, _, window, cx| {
        let scale = window.scale_factor().clamp(1., 3.);
        let n = (f32::from(bounds.size.width) * scale).round().clamp(4., 192.) as u32;
        let color = bgra(ink);
        let reduce = crate::system::reduce_motion();
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let frame = if reduce { 0 } else { crate::spin_math::frame_at(ms) as usize };
        let (image, schedule) = SPINNERS.with(|s| {
            let mut s = s.borrow_mut();
            let alpha = match s.alpha.get(&(shape, n)) {
                Some(Some(a)) => Some(a.clone()),
                Some(None) => None,
                None => {
                    s.alpha.insert((shape, n), None);
                    render_alpha(shape, n, window, cx);
                    None
                }
            };
            let image = alpha.map(|alpha| {
                if s.images.len() > 1024 {
                    s.images.clear();
                }
                s.images
                    .entry((shape, n, color, frame))
                    .or_insert_with(|| tint(&alpha[frame], n, color))
                    .clone()
            });
            let schedule = !reduce && !s.tick;
            if schedule {
                s.tick = true;
            }
            (image, schedule)
        });
        if let Some(image) = image {
            let _ = window.paint_image(bounds, bounds, Default::default(), image, 0, false);
        }
        if schedule {
            let wait = crate::spin_math::wait_ms(ms);
            let handle = window.window_handle();
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(wait))
                    .await;
                SPINNERS.with(|s| s.borrow_mut().tick = false);
                let _ = handle.update(cx, |_, window, _| window.refresh());
            })
            .detach();
        }
    })
    .flex_none()
    .size(px(side))
}

/// Raymarch all frames of `shape` at `n` px on the background executor,
/// then repaint so the spinner appears.
fn render_alpha(shape: crate::ink::Shape, n: u32, window: &mut Window, cx: &mut gpui::App) {
    let handle = window.window_handle();
    let task = cx.background_executor().spawn(async move {
        let n = n as usize;
        (0..SPIN_FRAMES)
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
        let frames = Arc::new(task.await);
        SPINNERS.with(|s| s.borrow_mut().alpha.insert((shape, n), Some(frames)));
        let _ = handle.update(cx, |_, window, _| window.refresh());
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
        for (width, height) in [(1, 11), (3, 11), (3, 16), (5, 22)] {
            for scale in [1, 2] {
                let (w, h) = (width * scale, height * scale);
                let mask = tab_mask(w, h, scale as f32);
                assert_eq!(mask, tab_mask(w, h, scale as f32));
                assert!(mask.chunks_exact(w).all(|row| row[w / 2] > 0.45));
                if width == 5 {
                    assert!(mask[0] < mask[w / 2]); // rounded cap
                    let center = |y: usize| mask[y * w + w / 2];
                    assert!((w..h - w).any(|y| center(y) != center(y - 1)));
                }
            }
        }
    }

    #[test]
    fn converted_control_icons_have_visible_ink() {
        for (name, w, h) in [
            ("icons/arrow-up.svg", 20, 20),
            ("icons/git-branch.svg", 13, 13),
            ("icons/cloud.svg", 13, 13),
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
