//! The scroll handle and hitboxes stop above the editor. Only the paint mask
//! reaches into it. The prompt's prepaint supplies its actual one/two-line height
//! before the first sprite is drawn. Each swipe panel owns its own measurements.
use gpui::{
    App, Bounds, Div, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Path, Pixels, Point, ScaledPixels, Scene, ScrollHandle, Stateful, Styled, Window,
    point, px,
};
use std::{cell::Cell, rc::Rc};

/// Also materialize this much of a virtualized tool run under a multiline draft.
pub(crate) const UNDERPAINT: f32 = 240.;

#[derive(Default)]
struct Overlays {
    pin: Cell<Pixels>,
    jump: Cell<Option<Bounds<Pixels>>>,
}

#[derive(Clone, Default)]
pub(crate) struct Glass(Rc<Overlays>);

impl Glass {
    pub(crate) fn pin(&self, height: Pixels) {
        self.0.pin.set(height);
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
        let top = bounds.top() + self.glass.0.pin.get();
        let jump = self.glass.0.jump.get();
        let bottom = bounds.bottom();
        // The enclosing panel ends at the composer bottom. A camera or pull
        // gesture instead keeps its smaller, original clip. Never extend the
        // visible document or expose any offscreen message to hit testing.
        let remaining = self.handle.max_offset().y + self.handle.offset().y;
        let extra = (window.content_mask().bounds.bottom() - bottom)
            .min(remaining)
            .clamp(px(0.), px(UNDERPAINT));
        let frosted = jump.is_some() || top > bounds.top() || extra > px(0.);
        bounds.size.height += extra;
        if frosted {
            window.paint_path(
                marker(bounds, top, bottom, BEGIN, jump),
                gpui::transparent_black(),
            );
        }
        self.inner
            .paint(id, inspector, bounds, layout, prepaint, window, cx);
        if frosted {
            window.paint_path(
                marker(bounds, top, bottom, END, None),
                gpui::transparent_black(),
            );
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
    tag: Point<f32>,
    jump: Option<Bounds<Pixels>>,
) -> Path<Pixels> {
    let mut path = Path::new(bounds.origin);
    let a = point(px(1.), top);
    path.push_triangle((a, point(px(1.), bottom), a), (tag, tag, tag));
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

/// Split only glyphs touching the pill. Keep the central span in one piece,
/// using a few narrower strips at each rounded cap instead of a rectangular
/// smudge over the adjacent characters. All masks stay inside the original.
fn jump_slices(
    band: Bounds<ScaledPixels>,
    face: Bounds<ScaledPixels>,
    visible: Bounds<ScaledPixels>,
    mut draw: impl FnMut(Bounds<ScaledPixels>, bool),
) {
    let mut piece = |x1, y1, x2, y2, soft| {
        let area = Bounds::from_corners(point(x1, y1), point(x2, y2)).intersect(&band);
        if area.left() < area.right() && area.top() < area.bottom() && area.intersects(&visible) {
            draw(area, soft);
        }
    };
    piece(band.left(), band.top(), band.right(), face.top(), false);
    piece(
        band.left(),
        face.bottom(),
        band.right(),
        band.bottom(),
        false,
    );
    let radius = face.size.height * 0.5;
    if visible.left() >= face.left() + radius && visible.right() <= face.right() - radius {
        piece(face.left(), face.top(), face.right(), face.bottom(), true);
        return;
    }
    for (lo, hi, inset) in [
        (0., 0.1, 0.55),
        (0.1, 0.25, 0.24),
        (0.25, 0.75, 0.04),
        (0.75, 0.9, 0.24),
        (0.9, 1., 0.55),
    ] {
        let top = face.top() + face.size.height * lo;
        let bottom = face.top() + face.size.height * hi;
        let left = face.left() + radius * inset;
        let right = face.right() - radius * inset;
        piece(band.left(), top, left, bottom, false);
        piece(left, top, right, bottom, true);
        piece(right, top, band.right(), bottom, false);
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
                    let Some(r) = regions.iter().find(|r| {
                        r.start < original.order && original.order < r.end
                            && (visible.top() < r.top || visible.bottom() > r.bottom
                                || r.jump.is_some_and(|face| face.intersects(&visible)))
                            && r.clip.intersects(&visible)
                    }) else {
                        target.push(*original);
                        continue;
                    };
                    // Split straddling glyphs rather than blurring the entire
                    // line as its baseline crosses the edge of the overlay.
                    let mut draw = |bounds, soft| {
                        let mut sprite = *original;
                        sprite.content_mask.bounds = bounds;
                        if soft {
                            sprite.$($alpha).+ = original.$($alpha).+ / TAPS.len() as f32;
                            for (x, y) in TAPS {
                                sprite.bounds.origin = original.bounds.origin + point(r.unit * x, r.unit * y);
                                target.push(sprite);
                            }
                        } else {
                            target.push(sprite);
                        }
                    };
                    for (lo, hi, soft) in [(r.clip.top(), r.top, true), (r.top, r.bottom, false), (r.bottom, r.clip.bottom(), true)] {
                        let y = lo.max(mask.top());
                        let end = hi.min(mask.bottom());
                        if y >= end || y >= visible.bottom() || end <= visible.top() { continue; }
                        let mut band = mask;
                        band.origin.y = y;
                        band.size.height = end - y;
                        if !soft && let Some(face) = r.jump.filter(|p| p.intersects(&visible)) {
                            jump_slices(band, face, visible, &mut draw);
                        } else {
                            draw(band, soft);
                        }
                    }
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
    let pill = rect(45., 230., 110., 26.);
    let fence = |tag| {
        let mut p = marker(
            panel,
            px(60.),
            px(260.),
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
    scene.insert_primitive(glyph(24., 234.)); // next to the pill
    scene.insert_primitive(glyph(75., 234.)); // underneath its face
    scene.insert_primitive(glyph(24., 275.)); // under the composer
    scene.insert_primitive(glyph(240., 275.)); // neighboring panel
    scene.insert_primitive(fence(END));
    scene.insert_primitive(glyph(24., 28.)); // pin text, not the transcript
    scene.insert_primitive(glyph(75., 234.)); // foreground label at the same location
    scene.finish();

    let mut out = Scene::default();
    assert!(super::project(&scene, &mut out));
    assert!(out.paths.is_empty());
    assert_eq!(scene.monochrome_sprites.len(), 8);
    let sprites = &out.monochrome_sprites;
    assert_eq!(sprites.len(), 3 * TAPS.len() + 6);
    let sharp = |x, y| {
        sprites
            .iter()
            .find(|s| s.bounds == glyph(x, y).bounds && s.color.a == 1.)
    };
    assert_eq!(
        sharp(24., 52.).unwrap().content_mask.bounds.top(),
        px(60.).scale(2.)
    );
    assert!(sharp(24., 170.).is_some());
    assert!(sharp(24., 234.).is_some());
    assert!(sharp(75., 234.).is_some());
    assert_eq!(
        sprites
            .iter()
            .filter(|s| s.content_mask.bounds == pill.scale(2.))
            .count(),
        TAPS.len()
    );
    assert!(sharp(240., 275.).is_some());
    assert!(sharp(24., 28.).is_some());
    for (y, h) in [(20., 40.), (260., 60.)] {
        let region = rect(0., y, 400., h).scale(2.);
        let soft = sprites.iter().filter(|s| s.content_mask.bounds == region);
        assert_eq!(soft.clone().count(), TAPS.len());
        assert!((soft.map(|s| s.color.a).sum::<f32>() - 1.).abs() < 1e-5);
    }
}
