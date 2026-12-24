//! One upward press of the same pen as an idle tab. The tips, pigment,
//! top-down progress fill and layout box stay put.

use super::{SPIN_FRAMES, Stroke, image, next_frame, retained_ink, window_visible};
use gpui::{App, Hsla, IntoElement, RenderImage, Styled, Window, canvas, size};

#[derive(Clone, Copy, PartialEq, IntoElement)]
struct Flow {
    tab: u64,
    ink: Hsla,
    progress: f32,
    live: bool,
}

pub(crate) fn inkflow(tab: u64, ink: Hsla, progress: f32, live: bool) -> impl IntoElement {
    Flow {
        tab,
        ink,
        progress,
        live,
    }
}

impl gpui::RenderOnce for Flow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        retained_ink(self, window, cx)
    }
}

impl gpui::Render for Flow {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let Self {
            tab,
            ink,
            progress,
            live,
        } = *self;
        canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                if bounds.intersect(&window.content_mask().bounds).is_empty()
                    || !window_visible(window)
                {
                    return;
                }
                let animated = live && window.is_window_active() && !crate::system::reduce_motion();
                // A stable phase per tab survives reordering and focus changes.
                let frame = if animated {
                    (next_frame(window, cx) + (tab % SPIN_FRAMES as u64) as usize * 13)
                        % SPIN_FRAMES
                } else {
                    0
                };
                // Sample at twice logical resolution even for the smallest
                // compact mark. Extra paper on both sides is paint only.
                let w = (f32::from(bounds.size.width) * 2.).round().clamp(4., 12.) as u32;
                let h = (f32::from(bounds.size.height) * 2.).round().clamp(16., 52.) as u32;
                let stamp = image(w, h, Stroke::Flow { progress, animated }, ink, window);
                let area = gpui::Bounds::centered_at(
                    bounds.center(),
                    size(bounds.size.width * 2., bounds.size.height),
                );
                let _ = window.paint_image(area, area, Default::default(), stamp, frame, false);
            },
        )
        .size_full()
    }
}

// All phases of a mark share one cache entry. Stretch a single textured
// mask instead of generating new random grain at every tick.
pub(super) fn stamps(w: u32, h: u32, color: [u8; 4], mask: &[f32], animated: bool) -> RenderImage {
    let count = if animated { SPIN_FRAMES } else { 1 };
    let frames: Vec<_> = (0..count)
        .map(|frame| {
            let crest = 0.5 - 1.6 * ((frame as f32 / count as f32 + 0.5).fract() - 0.5);
            let mut buf = image::RgbaImage::new(2 * w, h);
            for (y, row) in mask.chunks_exact(w as usize).enumerate() {
                let u = (y as f32 + 0.5) / h as f32;
                let press = (1. - ((u - crest) / 0.32).powi(2)).max(0.).powi(2);
                // Ease out near the round caps.
                let stretch =
                    1. + (0.14 * h as f32 / w as f32).min(0.46) * 4. * u * (1. - u) * press;
                let density = (0.79 + 0.21 * press) * color[3] as f32;
                // Keep a clean outside texel, even on the narrowest slot.
                for x in 1..2 * w - 1 {
                    let source = (x as f32 + 0.5 - w as f32) / stretch + (w as f32 - 1.) / 2.;
                    let left = source.floor() as i32;
                    let sample = |i: i32| row.get(i as usize).copied().unwrap_or(0.);
                    let alpha =
                        sample(left) + (sample(left + 1) - sample(left)) * (source - left as f32);
                    let mut pixel = color;
                    pixel[3] = (alpha * density).round() as u8;
                    buf.put_pixel(x, y as u32, image::Rgba(pixel));
                }
            }
            image::Frame::new(buf)
        })
        .collect();
    RenderImage::new(frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{InteractiveElement, ParentElement, div, px};

    #[test]
    fn pressure_travels_up_without_moving_the_fill_line() {
        let pigment = [43, 100, 170, 219];
        for (w, h) in [(4, 16), (6, 48), (12, 16), (12, 48), (12, 52)] {
            let render = |progress, animated| {
                let mask = super::super::tab_mask(w as usize, h as usize, 2., progress);
                stamps(w, h, pigment, &mask, animated)
            };
            let moving = render(0.5, true);
            let still = render(0.5, false);
            let full = render(1., true);
            let empty = render(0., true);
            assert_eq!(still.frame_count(), 1);
            assert_eq!(moving.frame_count(), SPIN_FRAMES);
            assert_eq!(moving.as_bytes(0), still.as_bytes(0));
            let mut mass = vec![];
            for frame in 0..SPIN_FRAMES {
                let mut halves = [0.; 2];
                let pixels = moving.as_bytes(frame).unwrap();
                let split = pixels.len() / 2;
                assert_eq!(pixels[..split], full.as_bytes(frame).unwrap()[..split]);
                assert_eq!(pixels[split..], empty.as_bytes(frame).unwrap()[split..]);
                for (y, row) in pixels.chunks_exact(8 * w as usize).enumerate() {
                    assert_eq!(row[3], 0);
                    assert_eq!(row.last(), Some(&0));
                    let mut sum = 0.;
                    for p in row.chunks_exact(4) {
                        if p[3] != 0 {
                            assert_eq!(&p[..3], &pigment[..3]);
                        }
                        assert!(p[3] <= pigment[3]);
                        sum += f32::from(p[3]);
                    }
                    assert!(sum > 0., "no break in the stroke");
                    halves[2 * y / h as usize] += sum;
                }
                mass.push(halves);
            }
            let rest = mass[18];
            // The press crosses the middle at frame zero, from bottom to top.
            assert!(mass[30][1] > 1.12 * rest[1] && mass[30][0] < 1.03 * rest[0]);
            assert!(mass[6][0] > 1.12 * rest[0] && mass[6][1] < 1.03 * rest[1]);
        }
    }

    struct Row(bool);

    impl gpui::Render for Row {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div().flex().children((0..2).map(|i| {
                div().id(("tab", i)).w(px(6.)).h(px(24.)).child(inkflow(
                    i,
                    gpui::black(),
                    0.5,
                    self.0,
                ))
            }))
        }
    }

    #[gpui::test]
    fn only_live_strokes_tick_and_the_parent_stays_retained(cx: &mut gpui::TestAppContext) {
        use gpui::WindowVisibility::{Hidden, Visible};
        let _settings = crate::system::settings_fixture(1., false, false);
        let (view, cx) = cx.add_window_view(|window, _| {
            window.set_view_retention(true);
            Row(true)
        });
        let advance = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, _| window.reset_layout_stats());
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(45));
            cx.run_until_parked();
            cx.update(|window, _| window.layout_stats())
        };
        assert_eq!(advance(cx).frames, 0, "inactive");
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        let tick = advance(cx);
        assert_eq!(
            (tick.frames, tick.views_built, tick.views_reused),
            (1, 2, 1)
        );
        cx.simulate_visibility_change(Hidden);
        assert_eq!(advance(cx).frames, 0);
        cx.simulate_visibility_change(Visible);
        cx.run_until_parked();
        assert_eq!(advance(cx).frames, 1);
        let reduce = crate::system::settings_fixture(1., true, false);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert_eq!(advance(cx).frames, 0, "Reduce Motion");
        drop(reduce);
        view.update(cx, |row, cx| {
            row.0 = false;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(advance(cx).frames, 0, "map projections are static");
    }
}
