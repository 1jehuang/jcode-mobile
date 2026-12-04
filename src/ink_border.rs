//! Card borders drawn by the jcode.sh ink engine (`ink::outline`), so cards
//! share the hero donut's pen: tremor, pressure, contour and hairlines.

use std::{cell::RefCell, collections::HashMap, sync::Arc};

use gpui::{Bounds, Hsla, IntoElement, Pixels, RenderImage, Styled, Window, canvas, px};

/// Logical px from the card edge to the stroke centre.
const STROKE_INSET: f32 = 1.75;
const MAX_CACHED: usize = 96;

/// (w, h, radius or u32::MAX for a rule, color)
type Key = (u32, u32, u32, [u8; 4]);

thread_local! {
    static FRAMES: RefCell<HashMap<Key, Arc<RenderImage>>> = RefCell::default();
}

/// An absolutely positioned ink outline filling its parent. Add it as the
/// first child of a `relative()` card so content paints above it.
pub fn ink_frame(radius: f32, ink: Hsla) -> impl IntoElement {
    let radius = (radius - STROKE_INSET).max(0.);
    canvas(|_, _, _| {}, move |bounds, _, window, _| paint(bounds, radius, ink, window))
        .absolute()
        .inset_0()
}

fn paint(bounds: Bounds<Pixels>, radius: f32, ink: Hsla, window: &mut Window) {
    let scale = window.scale_factor().clamp(1., 2.);
    let w = (f32::from(bounds.size.width) * scale).round().clamp(1., 2048.) as u32;
    let h = (f32::from(bounds.size.height) * scale).round().clamp(1., 2048.) as u32;
    let rgb = ink.to_rgb();
    let color = [
        (rgb.b * 255.) as u8,
        (rgb.g * 255.) as u8,
        (rgb.r * 255.) as u8,
        (ink.a * 255.) as u8,
    ];
    let r = if radius < 0. { u32::MAX } else { (radius * scale).round() as u32 };
    let key = (w, h, r, color);
    let image = FRAMES.with(|frames| {
        let mut frames = frames.borrow_mut();
        if let Some(image) = frames.get(&key) {
            return image.clone();
        }
        // Keep the stroke (plus wobble) inside the card so clipping parents
        // never cut it off.
        let inset = STROKE_INSET * scale;
        let alpha = if r == u32::MAX {
            crate::ink::rule(w as usize, h as usize)
        } else {
            crate::ink::outline(w as usize, h as usize, r as f32, inset)
        };
        let mut buf = image::RgbaImage::new(w, h);
        for (px, a) in buf.pixels_mut().zip(alpha) {
            // GPUI sprites are BGRA, straight alpha.
            *px = image::Rgba([color[0], color[1], color[2], (a * color[3] as f32).round() as u8]);
        }
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buf)]));
        if frames.len() >= MAX_CACHED {
            for (_, old) in frames.drain() {
                let _ = window.drop_image(old);
            }
        }
        frames.insert(key, image.clone());
        image
    });
    let _ = window.paint_image(bounds, bounds, Default::default(), image, 0, false);
}

/// A horizontal ink line centred on the parent's top or bottom edge.
pub fn ink_rule(top: bool, ink: Hsla) -> impl IntoElement {
    let c = canvas(|_, _, _| {}, move |bounds, _, window, _| paint(bounds, -1., ink, window))
        .absolute()
        .left_0()
        .right_0()
        .h(px(4.));
    if top { c.top_0() } else { c.bottom_0() }
}

/// `.ink_border(radius, color)`: a card outline in the ink pen.
pub trait InkBorder: gpui::ParentElement + Styled + Sized {
    fn ink_border(self, radius: f32, ink: Hsla) -> Self {
        self.relative().child(ink_frame(radius, ink))
    }
    /// Ink replacement for `border_t_1`.
    fn ink_top(self, ink: Hsla) -> Self {
        self.relative().child(ink_rule(true, ink))
    }
    /// Ink replacement for `border_b_1`.
    fn ink_bottom(self, ink: Hsla) -> Self {
        self.relative().child(ink_rule(false, ink))
    }
}

impl<T: gpui::ParentElement + Styled> InkBorder for T {}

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

const SPIN_FRAMES: usize = 36;
type SpinKey = (crate::ink::Shape, u32, [u8; 4]);

thread_local! {
    static SPINNERS: RefCell<HashMap<SpinKey, Vec<Arc<RenderImage>>>> = RefCell::default();
}

/// A tiny turning ink donut: the hero's pen as a busy indicator. Frames are
/// rendered once per size and colour, then cycled.
pub fn ink_spinner(side: f32, ink: Hsla) -> impl IntoElement {
    ink_object_spinner(crate::ink::Shape::Donut, side, ink)
}

/// A product object (donut, gear, kernel, form tower) turning in ink.
pub fn ink_object_spinner(shape: crate::ink::Shape, side: f32, ink: Hsla) -> impl IntoElement {
    canvas(|_, _, _| {}, move |bounds, _, window, _| {
        let scale = window.scale_factor().clamp(1., 3.);
        let n = (f32::from(bounds.size.width) * scale).round().clamp(4., 256.) as u32;
        let color = bgra(ink);
        let reduce = crate::system::reduce_motion();
        let frame = if reduce {
            0
        } else {
            let t = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f32();
            ((t / 1.6).fract() * SPIN_FRAMES as f32) as usize % SPIN_FRAMES
        };
        let image = SPINNERS.with(|s| {
            s.borrow_mut()
                .entry((shape, n, color))
                .or_insert_with(|| spinner_frames(shape, n, color))[frame]
                .clone()
        });
        let _ = window.paint_image(bounds, bounds, Default::default(), image, 0, false);
        if !reduce {
            window.request_animation_frame();
        }
    })
    .flex_none()
    .size(px(side))
}

fn spinner_frames(shape: crate::ink::Shape, n: u32, color: [u8; 4]) -> Vec<Arc<RenderImage>> {
    (0..SPIN_FRAMES)
        .map(|i| {
            let a = i as f32 / SPIN_FRAMES as f32 * std::f32::consts::TAU;
            let orient = shape.spin(a);
            let alpha = crate::ink::draw_shape(shape, orient, n as usize, n as usize);
            let mut buf = image::RgbaImage::new(n, n);
            for (px, a) in buf.pixels_mut().zip(alpha) {
                *px = image::Rgba([color[0], color[1], color[2], (a * color[3] as f32).round() as u8]);
            }
            Arc::new(RenderImage::new(vec![image::Frame::new(buf)]))
        })
        .collect()
}
