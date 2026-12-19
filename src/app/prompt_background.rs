//! Desktop-style stepped paper. Read the native glyph runs after prepaint so
//! an emoji, a wrap or Dynamic Type is never measured twice. Mobile prompt
//! text is left aligned, so only the right edge changes between lines.
use gpui::{
    Background, Bounds, Path, PathBuilder, Pixels, TextLayout, canvas, point, prelude::*, px, size,
};
use std::cell::RefCell;

pub(super) const SIDE: f32 = 8.;
const RADIUS: f32 = 12.;
const MAX_LINES: usize = 128;

pub(super) fn paper(layout: TextLayout, color: Background) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let line = f32::from(layout.line_height());
            let height = f32::from(bounds.size.height);
            let width = f32::from(bounds.size.width);
            if width <= 0. || height <= 0. || line <= 0. {
                return;
            }
            let limit = ((height - 2. * super::PADDING) / line).ceil().max(1.) as usize;
            // Avoid a tessellation proportional to an arbitrarily long paste.
            // The docked, clamped face still shapes only its visible lines.
            let mut widths = Vec::new();
            if limit <= MAX_LINES {
                'lines: for row in layout.line_layouts() {
                    let run = &row.unwrapped_layout;
                    let ends = row
                        .wrap_boundaries
                        .iter()
                        .map(|b| run.runs[b.run_ix].glyphs[b.glyph_ix].index)
                        .chain([row.len()]);
                    let mut start = 0;
                    for end in ends {
                        let advance = f32::from(run.x_for_index(end) - run.x_for_index(start));
                        widths.push((advance.max(0.) + 2. * SIDE).min(width));
                        if widths.len() == limit {
                            break 'lines;
                        }
                        start = end;
                    }
                }
            }
            if widths.windows(2).any(|w| w[0] != w[1])
                && let Some(mut path) = shape(&widths, line, height)
            {
                for v in &mut path.vertices {
                    v.xy_position += bounds.origin;
                }
                path.bounds.origin += bounds.origin;
                window.paint_path(path, color);
                return;
            }
            let width = widths.first().copied().unwrap_or(width);
            let mut quad = gpui::fill(
                Bounds::new(bounds.origin, size(px(width), px(height))),
                color,
            );
            quad.corner_radii = px(RADIUS.min(height * 0.5).min(width * 0.5)).into();
            window.paint_quad(quad);
        },
    )
    .absolute()
    .inset_0()
}

// Scrolling and pinning change the origin every frame. As on Desktop, keep
// a small cache of local geometry to avoid repeated path tessellation.
type Shapes = Vec<(Vec<f32>, Path<Pixels>)>;
thread_local! { static SHAPES: RefCell<Shapes> = const { RefCell::new(Vec::new()) }; }

fn shape(widths: &[f32], line: f32, height: f32) -> Option<Path<Pixels>> {
    let mut key = vec![line, height];
    key.extend_from_slice(widths);
    SHAPES.with_borrow_mut(|cache| {
        if let Some(i) = cache.iter().position(|(k, _)| *k == key) {
            let entry = cache.remove(i);
            cache.push(entry);
        } else {
            let points = outline(widths, line, height);
            let mut builder = PathBuilder::fill();
            for (i, &(x, y)) in points.iter().enumerate() {
                let n = points.len();
                let (ax, ay) = points[(i + n - 1) % n];
                let (bx, by) = points[(i + 1) % n];
                let a = (ax - x).abs() + (ay - y).abs();
                let b = (bx - x).abs() + (by - y).abs();
                let r = RADIUS.min(a * 0.5).min(b * 0.5);
                let toward = |u: f32, v: f32, length: f32| {
                    point(px(x + (u - x) * r / length), px(y + (v - y) * r / length))
                };
                let enter = toward(ax, ay, a);
                if i == 0 {
                    builder.move_to(enter);
                } else {
                    builder.line_to(enter);
                }
                builder.curve_to(toward(bx, by, b), point(px(x), px(y)));
            }
            builder.close();
            let path = builder.build().ok()?;
            if cache.len() == 64 {
                cache.remove(0);
            }
            cache.push((key, path));
        }
        Some(cache.last()?.1.clone())
    })
}

/// Adjacent lines overlap by the top and bottom padding. Expand at the
/// start of that overlap and contract at the end, never painting it twice.
fn outline(widths: &[f32], line: f32, height: f32) -> Vec<(f32, f32)> {
    let mut right = widths[0];
    let mut points = vec![(0., 0.), (right, 0.)];
    for (i, &next) in widths.iter().enumerate().skip(1) {
        if next == right {
            continue;
        }
        let y = i as f32 * line
            + if next < right {
                2. * super::PADDING
            } else {
                0.
            };
        if y >= height {
            break;
        }
        points.extend([(right, y), (next, y)]);
        right = next;
    }
    points.extend([(right, height), (0., height)]);
    points
}

#[test]
fn stepped_paper_follows_wrapping_without_double_filling_a_short_last_line() {
    assert_eq!(
        outline(&[130., 130., 41.], 21., 71.),
        [
            (0., 0.),
            (130., 0.),
            (130., 50.),
            (41., 50.),
            (41., 71.),
            (0., 71.)
        ]
    );
    assert_eq!(
        outline(&[38., 130., 41.], 21., 50.),
        [
            (0., 0.),
            (38., 0.),
            (38., 21.),
            (130., 21.),
            (130., 50.),
            (0., 50.)
        ]
    );
    assert!(shape(&[130., 130., 41.], 21., 71.).is_some());
}
