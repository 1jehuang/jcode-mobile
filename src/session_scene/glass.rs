//! The scroll handle and hitboxes stop between the board and editor. Only the
//! paint mask extends under them. Each panel measures its own overlays in
//! prepaint, before the first transcript sprite is drawn.
use crate::theme::{Theme, with_alpha};
use gpui::{
    AnyElement, App, Background, Bounds, Div, Element, ElementId, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, ParentElement, Path, Pixels, Point, ScaledPixels,
    Scene, ScrollHandle, Stateful, Styled, Window, div, point, px,
};
use std::{cell::Cell, rc::Rc};

/// Also materialize this much of a virtualized tool run under a multiline draft.
pub(crate) const UNDERPAINT: f32 = 240.;
/// Maximum 420pt board viewport, padding and margins. Keep the tool window
/// and measured-row overscan large enough to cover it too.
pub(crate) const BOARD_UNDERPAINT: f32 = 450.;
pub(crate) const HEAD: f32 = 0.50;
pub(crate) const FOOT: f32 = 0.60;

pub(crate) fn wash(color: Hsla, from: f32, to: f32) -> Background {
    if crate::system::reduce_transparency() {
        return color.into();
    }
    gpui::linear_gradient(
        180.,
        gpui::linear_color_stop(with_alpha(color, from), 0.),
        gpui::linear_color_stop(with_alpha(color, to), 1.),
    )
}

#[derive(Default)]
struct Overlays {
    board: Cell<Pixels>,
    pin: Cell<Pixels>,
    next_prompt: Cell<Option<Pixels>>,
    pinned_row: Cell<Option<Bounds<Pixels>>>,
    jump: Cell<Option<Bounds<Pixels>>>,
}

impl Overlays {
    fn fades(&self, top: Pixels, bottom: Pixels, offset: Pixels, below: Pixels) -> Point<Pixels> {
        // Leave a clear reading area even above a landscape keyboard. Retreat
        // into the document padding at either end, and never wash over the
        // incoming prompt when it has nearly reached the current pin.
        let extent = ((bottom - top) * 0.22).clamp(px(0.), px(32.));
        let room = self.next_prompt.get().map_or(extent, |next| next - top);
        let head = (offset + self.pin.get()).min(room).clamp(px(0.), extent);
        point(head, below.min(extent))
    }
}

#[derive(Clone, Default)]
pub(crate) struct Glass(Rc<Overlays>);

impl Glass {
    /// Reverse the layout direction, not the paint order. The board still
    /// reserves its full measured height, but paints *after* the scroller.
    pub(crate) fn stack(
        &self,
        body: AnyElement,
        board: Option<AnyElement>,
        bg: Hsla,
    ) -> AnyElement {
        let Some(board) = board else { return body };
        let overlays = self.0.clone();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col_reverse()
            .child(body)
            .child(
                div()
                    .relative()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .bg(wash(bg, 0.70, HEAD))
                    .child(
                        gpui::canvas(
                            move |bounds, _, _| overlays.board.set(bounds.size.height),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(board),
            )
            .into_any_element()
    }

    pub(crate) fn pin(&self, height: Pixels, next_prompt: Option<Pixels>) {
        self.0.pin.set(height);
        self.0.next_prompt.set(next_prompt);
    }

    pub(crate) fn pinned_row(&self, row: Bounds<Pixels>) {
        self.0.pinned_row.set(Some(row));
    }

    /// Measure the face, not its larger tap target. The pill can change width
    /// with every tool name, elapsed-time unit or accessibility text size.
    pub(crate) fn jump_face(&self) -> impl IntoElement + use<> {
        let overlays = self.0.clone();
        gpui::canvas(
            move |bounds, _, _| overlays.jump.set(Some(bounds.dilate(px(1.5)))),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    pub(crate) fn scroll(
        &self,
        handle: &ScrollHandle,
        inner: Stateful<Div>,
    ) -> impl IntoElement + use<> {
        Scroller {
            inner,
            handle: handle.clone(),
            glass: self.clone(),
        }
    }
}

struct Scroller {
    inner: Stateful<Div>,
    handle: ScrollHandle,
    glass: Glass,
}

impl IntoElement for Scroller {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Scroller {
    type RequestLayoutState = <Div as Element>::RequestLayoutState;
    type PrepaintState = <Div as Element>::PrepaintState;

    fn id(&self) -> Option<ElementId> {
        Element::id(&self.inner)
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        self.inner.source_location()
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.inner.request_layout(id, inspector, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.inner
            .prepaint(id, inspector, bounds, layout, window, cx)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        mut bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if crate::system::reduce_transparency() || bounds.size.height <= px(0.) {
            return self
                .inner
                .paint(id, inspector, bounds, layout, prepaint, window, cx);
        }
        let top = bounds.top() + self.glass.0.pin.get();
        let jump = self.glass.0.jump.get();
        let bottom = bounds.bottom();
        // The enclosing panel ends at the composer bottom. A camera or pull
        // gesture instead keeps its smaller, original clip. Never extend the
        // visible document or expose any offscreen message to hit testing.
        let clip = window.content_mask().bounds;
        let offset = -self.handle.offset().y;
        let remaining = self.handle.max_offset().y - offset;
        let above = (bounds.top() - clip.top())
            .min(offset)
            .min(self.glass.0.board.get())
            .clamp(px(0.), px(BOARD_UNDERPAINT));
        let below = (clip.bottom() - bottom)
            .min(remaining)
            .clamp(px(0.), px(UNDERPAINT));
        let fades = self.glass.0.fades(top, bottom, offset, below);
        bounds.origin.y -= above;
        bounds.size.height += above + below;
        let frosted = jump.is_some() || top > bounds.top() || fades.x > px(0.) || below > px(0.);
        if frosted {
            window.paint_path(
                marker(bounds, top, bottom, fades, BEGIN, jump),
                gpui::transparent_black(),
            );
        }
        self.inner
            .paint(id, inspector, bounds, layout, prepaint, window, cx);
        if frosted {
            window.paint_path(
                marker(bounds, top, bottom, fades, END, None),
                gpui::transparent_black(),
            );
            let bg = Theme::get(cx).background;
            // The pin now owns these lines. Don't show a second copy through
            // the board or the pin itself. Leave the rest of the row and all
            // surrounding messages in their native scrolling positions.
            if let Some(row) = self.glass.0.pinned_row.get() {
                let mut covered = bounds;
                covered.origin.y = row.top().max(bounds.top());
                covered.size.height = row.bottom().min(top) - covered.top();
                if covered.size.height > px(0.) {
                    window.paint_quad(gpui::fill(covered, bg));
                }
            }
            for (y, height, from, to) in [
                (top, fades.x, HEAD, 0.),
                (bottom - fades.y, fades.y, 0., FOOT),
            ] {
                if height > px(0.) {
                    let mut strip = bounds;
                    strip.origin.y = y;
                    strip.size.height = height;
                    window.paint_quad(gpui::fill(strip, wash(bg, from, to)));
                }
            }
        }
    }
}

// Like the session-map fences, these are consumed before platform draw. Their
// span excludes the pin, editor, jump pill, and every other foreground control.
const BEGIN: Point<f32> = Point { x: -2., y: -1. };
const END: Point<f32> = Point { x: -2., y: -2. };

fn marker(
    bounds: Bounds<Pixels>,
    top: Pixels,
    bottom: Pixels,
    fades: Point<Pixels>,
    tag: Point<f32>,
    jump: Option<Bounds<Pixels>>,
) -> Path<Pixels> {
    let mut path = Path::new(bounds.origin);
    let a = point(px(1.), top);
    // Texture coordinates are not transformed by GPUI. Store the two fade
    // lengths there in logical points and scale them with the unit marker.
    path.push_triangle(
        (a, point(px(1.), bottom), a),
        (tag, tag, fades.map(f32::from)),
    );
    if let Some(face) = jump {
        path.push_triangle(
            (face.origin, face.bottom_right(), face.origin),
            (tag, tag, tag),
        );
    }
    path.bounds = bounds;
    path
}

pub(super) fn is_marker(path: &Path<ScaledPixels>) -> bool {
    matches!(path.vertices.len(), 3 | 6)
        && path.vertices[0].st_position.x == BEGIN.x
        && path.color.is_transparent()
}

pub(super) struct Region {
    start: u32,
    end: u32,
    top: ScaledPixels,
    bottom: ScaledPixels,
    fades: Point<ScaledPixels>,
    jump: Option<Bounds<ScaledPixels>>,
    clip: Bounds<ScaledPixels>,
    unit: ScaledPixels,
}

pub(super) fn regions(scene: &Scene) -> Vec<Region> {
    let mut result: Vec<Region> = Vec::new();
    for path in scene.paths.iter().filter(|p| is_marker(p)) {
        let clip = path.clipped_bounds();
        let a = &path.vertices[0];
        if a.st_position == BEGIN {
            result.push(Region {
                start: path.order,
                end: 0,
                clip,
                unit: a.xy_position.x,
                top: a.xy_position.y,
                bottom: path.vertices[1].xy_position.y,
                fades: path.vertices[2].st_position.map(|v| a.xy_position.x * v),
                jump: (path.vertices.len() == 6).then(|| {
                    Bounds::from_corners(path.vertices[3].xy_position, path.vertices[4].xy_position)
                }),
            });
        } else if let Some(region) = result
            .iter_mut()
            .rev()
            .find(|r| r.end == 0 && r.clip == clip)
        {
            // Non-overlapping panels can have interleaved draw orders.
            region.end = path.order;
        }
    }
    result
}

/// Split only inside a transition. The sharp reading area and the fully
/// frosted parts of even a tall photo cost one slice each, not one per strip.
fn strips(
    mut start: ScaledPixels,
    end: ScaledPixels,
    step: ScaledPixels,
    ramps: &[(ScaledPixels, ScaledPixels)],
    mut draw: impl FnMut(ScaledPixels, ScaledPixels),
) {
    while start < end {
        let mut next = end;
        for &(lo, hi) in ramps {
            if start < lo {
                next = next.min(lo);
            } else if start < hi {
                next = next.min(hi).min(start + step);
            }
        }
        draw(start, next);
        start = next;
    }
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

impl Region {
    fn halo(&self) -> Option<Bounds<ScaledPixels>> {
        self.jump.map(|face| face.dilate(self.unit * 5.))
    }

    fn affects(&self, order: u32, visible: Bounds<ScaledPixels>) -> bool {
        self.start < order
            && order < self.end
            && (visible.top() < self.top + self.fades.x
                || visible.bottom() > self.bottom - self.fades.y
                || self.halo().is_some_and(|halo| halo.intersects(&visible)))
            && self.clip.intersects(&visible)
    }

    fn slices(&self, area: Bounds<ScaledPixels>, mut draw: impl FnMut(Bounds<ScaledPixels>, f32)) {
        if area.bottom() <= self.top || area.top() >= self.bottom {
            return draw(area, 1.);
        }
        let upper = self.top + self.fades.x;
        let lower = self.bottom - self.fades.y;
        let step = self.unit * 4.;
        let pill = self
            .jump
            .zip(self.halo())
            .filter(|(_, halo)| halo.intersects(&area));
        let mut ramps = [
            (self.top, upper),
            (lower, self.bottom),
            (self.bottom, self.bottom),
        ];
        if let Some((_, halo)) = pill {
            ramps[2] = (halo.top(), halo.bottom());
        }
        strips(area.top(), area.bottom(), step, &ramps, |y1, y2| {
            let y = (y1 + y2) * 0.5;
            let edge = if y < self.top || y >= self.bottom {
                1.
            } else if y < upper {
                smooth((upper - y) / self.fades.x)
            } else if y > lower {
                smooth((y - lower) / self.fades.y)
            } else {
                0.
            };
            let mut band = area;
            band.origin.y = y1;
            band.size.height = y2 - y1;
            let Some((face, halo)) = pill.filter(|(_, h)| h.intersects(&band) && edge < 1.) else {
                return draw(band, edge);
            };
            // Signed distance to the pill's round caps. Keep the flat middle
            // in one piece, and don't blur neighboring glyphs at the corners.
            let radius = face.size.height * 0.5;
            let left = face.left() + radius;
            let right = face.right() - radius;
            let dy = (y - face.center().y) / self.unit;
            let caps = [(halo.left(), left), (right, halo.right())];
            strips(area.left(), area.right(), step, &caps, |x1, x2| {
                let x = (x1 + x2) * 0.5;
                let dx = ((left - x).max(x - right) / self.unit).max(0.);
                let distance = dx.hypot(dy) - radius / self.unit;
                let strength = smooth((5. - distance) / 8.);
                band.origin.x = x1;
                band.size.width = x2 - x1;
                draw(band, edge.max(strength));
            });
        });
    }
}

// Sample the existing atlas at logical-point offsets. Only the covered parts of
// glyphs, emoji and images use the small disk kernel. No texture readback,
// second layout, duplicate event handlers, or intermediate full-screen surface.
const TAPS: [(f32, f32); 13] = [
    (0., 0.),
    (1., 0.5),
    (-0.5, 1.),
    (-1., -0.5),
    (0.5, -1.),
    (2.5, 0.),
    (0., 2.5),
    (-2.5, 0.),
    (0., -2.5),
    (1.8, 1.8),
    (-1.8, 1.8),
    (-1.8, -1.8),
    (1.8, -1.8),
];

pub(super) fn sprites(scene: &Scene, out: &mut Scene, regions: &[Region]) {
    macro_rules! blur {
        ($batch:ident, $($alpha:ident).+) => {{
            let target = &mut out.$batch;
            if regions.is_empty() {
                target.clone_from(&scene.$batch);
            } else {
                target.clear();
                target.reserve(scene.$batch.len());
                for original in &scene.$batch {
                    let mask = original.content_mask.bounds;
                    let visible = original.bounds.intersect(&mask);
                    let Some(r) = regions.iter().find(|r| r.affects(original.order, visible)) else {
                        target.push(*original);
                        continue;
                    };
                    let area = original.bounds.dilate(r.unit * 2.5).intersect(&mask).intersect(&r.clip);
                    r.slices(area, |bounds, strength| {
                        let mut sprite = *original;
                        sprite.content_mask.bounds = bounds;
                        // Crossfade from a sharp center through the 5-tap inner
                        // disk to all 13 taps. The normalized weights sum to one
                        // throughout and weak blur skips the entire outer ring.
                        let sharp = (1. - strength * 2.).max(0.);
                        let wide = (strength * 2. - 1.).max(0.);
                        let outer = wide / 13.;
                        let inner = outer + (1. - sharp - wide) / 5.;
                        for (weight, taps) in [
                            (sharp + inner, &TAPS[..1]),
                            (inner, &TAPS[1..5]),
                            (outer, &TAPS[5..]),
                        ] {
                            if weight <= 0. { continue; }
                            sprite.$($alpha).+ = original.$($alpha).+ * weight;
                            for &(x, y) in taps {
                                sprite.bounds.origin = original.bounds.origin + point(r.unit * x, r.unit * y);
                                target.push(sprite);
                            }
                        }
                    });
                }
            }
        }};
    }
    blur!(monochrome_sprites, color.a);
    blur!(subpixel_sprites, color.a);
    blur!(polychrome_sprites, opacity);
}

#[test]
fn glass_blurs_only_covered_transcript_slices() {
    use gpui::{
        AtlasTextureId, AtlasTextureKind, AtlasTile, ContentMask, MonochromeSprite, TileId,
        TransformationMatrix, size,
    };

    let rect = |x, y, w, h| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
    let panel = rect(10., 20., 180., 300.);
    let pill = rect(45., 187., 110., 26.);
    let fence = |tag| {
        let mut p = marker(
            panel,
            px(60.),
            px(260.),
            point(px(32.), px(32.)),
            tag,
            (tag == BEGIN).then_some(pill),
        )
        .scale(2.);
        p.content_mask.bounds = panel.scale(2.);
        p
    };
    let glyph = |x, y| MonochromeSprite {
        order: 0,
        pad: 0,
        bounds: rect(x, y, 8., 16.).scale(2.),
        content_mask: ContentMask {
            bounds: rect(0., 0., 400., 400.).scale(2.),
        },
        color: gpui::white(),
        tile: AtlasTile {
            texture_id: AtlasTextureId {
                index: 1,
                kind: AtlasTextureKind::Monochrome,
            },
            tile_id: TileId(1),
            padding: 1,
            bounds: Default::default(),
        },
        transformation: TransformationMatrix::unit(),
    };
    let mut scene = Scene::default();
    scene.insert_primitive(fence(BEGIN));
    scene.insert_primitive(glyph(24., 52.)); // half under the prompt
    scene.insert_primitive(glyph(24., 170.)); // reading area
    scene.insert_primitive(glyph(24., 192.)); // next to the pill
    scene.insert_primitive(glyph(75., 192.)); // underneath its face
    scene.insert_primitive(glyph(24., 275.)); // under the composer
    scene.insert_primitive(glyph(240., 275.)); // neighboring panel
    // One sprite spans both ramps, the reading area and both fully covered
    // regions. Its location avoids the pill and its clipping is panel-local.
    let tall = MonochromeSprite {
        bounds: rect(172., 20., 8., 300.).scale(2.),
        ..glyph(172., 20.)
    };
    scene.insert_primitive(tall);
    scene.insert_primitive(fence(END));
    scene.insert_primitive(glyph(24., 28.)); // pin text, not the transcript
    scene.insert_primitive(glyph(75., 192.)); // foreground label at the same location
    scene.finish();

    let mut out = Scene::default();
    assert!(super::project(&scene, &mut out));
    assert!(out.paths.is_empty());
    assert_eq!(scene.monochrome_sprites.len(), 9);
    let sprites = &out.monochrome_sprites;
    let sharp = |x, y| {
        sprites
            .iter()
            .any(|s| s.bounds == glyph(x, y).bounds && s.color.a == 1.)
    };
    assert!(!sharp(24., 52.));
    assert!(sharp(24., 170.));
    assert!(sharp(24., 192.));
    assert!(sharp(75., 192.));
    assert!(sharp(240., 275.));
    assert!(sharp(24., 28.));
    assert!(
        sprites
            .iter()
            .any(|s| s.bounds == glyph(75., 192.).bounds && s.color.a < 0.1)
    );

    let taps: Vec<_> = sprites
        .iter()
        .filter(|s| s.bounds.size == tall.bounds.size)
        .collect();
    let mut y = tall.bounds.top();
    let mut centers = Vec::new();
    for slice in taps.chunk_by(|a, b| a.content_mask.bounds == b.content_mask.bounds) {
        let mask = slice[0].content_mask.bounds;
        assert_eq!(mask.top(), y, "no gap or double-painted band");
        y = mask.bottom();
        assert!((slice.iter().map(|s| s.color.a).sum::<f32>() - 1.).abs() < 1e-5);
        let center = slice.iter().find(|s| s.bounds == tall.bounds).unwrap();
        centers.push(center.color.a);
    }
    assert_eq!(y, tall.bounds.bottom());
    let clear = centers.iter().position(|&a| a == 1.).unwrap();
    assert!(
        clear >= 6 && centers.len() - clear >= 6,
        "both ramps are progressive"
    );
    assert!(centers[..=clear].windows(2).all(|a| a[0] < a[1]));
    assert!(centers[clear..].windows(2).all(|a| a[0] > a[1]));
    assert_eq!(centers.first(), centers.last());
    assert!(
        taps.len() <= 18 * TAPS.len() + 1,
        "only the ramps are subdivided"
    );

    let region = &regions(&scene)[0];
    let strength = |x: f32, y: f32| {
        let mut value = 0.;
        region.slices(rect(x - 0.5, y - 0.5, 1., 1.).scale(2.), |_, s| value = s);
        value
    };
    assert_eq!(strength(42., 188.), 0., "outside the round cap");
    assert!(0. < strength(42., 200.) && strength(42., 200.) < strength(46., 200.));
    assert!(strength(46., 200.) < strength(54., 200.));
    assert_eq!(strength(54., 200.), 1.);
}

#[test]
fn edge_fades_track_scroll_even_without_pins_and_yield_to_incoming_prompts() {
    let glass = Glass::default();
    let fades = |offset, remaining| glass.0.fades(px(80.), px(560.), px(offset), px(remaining));
    assert_eq!(fades(0., 0.), point(px(0.), px(0.)));
    assert_eq!(fades(0., 100.), point(px(0.), px(32.)));
    assert_eq!(fades(100., 0.), point(px(32.), px(0.)));
    assert_eq!(fades(12., 10.), point(px(12.), px(10.)));
    glass.pin(px(44.), Some(px(87.)));
    assert_eq!(fades(100., 100.).x, px(7.));
    glass.pin(px(44.), Some(px(80.)));
    assert_eq!(fades(100., 100.).x, px(0.));
    glass.pin(px(44.), None);
    let compact = glass.0.fades(px(80.), px(130.), px(100.), px(100.));
    assert!(compact.x + compact.y < px(25.));
}
