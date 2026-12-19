//! The scroll handle and hitboxes stop above the editor. Only the paint mask
//! reaches into it. The prompt's prepaint supplies its actual one/two-line height
//! before the first sprite is drawn. Each swipe panel owns its own measurements.
use gpui::{
    App, Bounds, Div, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Path, Pixels, Point, ScaledPixels, Scene, ScrollHandle, Stateful, Window, point, px,
};
use std::{cell::Cell, rc::Rc};

/// Also materialize this much of a virtualized tool run under a multiline draft.
pub(crate) const UNDERPAINT: f32 = 240.;

#[derive(Clone, Default)]
pub(crate) struct Glass(Rc<Cell<Pixels>>);

impl Glass {
    pub(crate) fn pin(&self, height: Pixels) {
        self.0.set(height);
    }

    pub(crate) fn scroll(self, handle: &ScrollHandle, inner: Stateful<Div>) -> impl IntoElement {
        Scroller {
            inner,
            handle: handle.clone(),
            glass: self,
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
        let top = bounds.top() + self.glass.0.get();
        let bottom = bounds.bottom();
        // The enclosing panel ends at the composer bottom. A camera or pull
        // gesture instead keeps its smaller, original clip. Never extend the
        // visible document or expose any offscreen message to hit testing.
        let remaining = self.handle.max_offset().y + self.handle.offset().y;
        let extra = (window.content_mask().bounds.bottom() - bottom)
            .min(remaining)
            .clamp(px(0.), px(UNDERPAINT));
        let frosted = top > bounds.top() || extra > px(0.);
        bounds.size.height += extra;
        if frosted {
            window.paint_path(
                marker(bounds, top, bottom, BEGIN),
                gpui::transparent_black(),
            );
        }
        self.inner
            .paint(id, inspector, bounds, layout, prepaint, window, cx);
        if frosted {
            window.paint_path(marker(bounds, top, bottom, END), gpui::transparent_black());
        }
    }
}

// Like the session-map fences, these are consumed before platform draw. Their
// span excludes the pin, editor, jump pill, and every other foreground control.
const BEGIN: Point<f32> = Point { x: -2., y: -1. };
const END: Point<f32> = Point { x: -2., y: -2. };

fn marker(bounds: Bounds<Pixels>, top: Pixels, bottom: Pixels, tag: Point<f32>) -> Path<Pixels> {
    let mut path = Path::new(bounds.origin);
    let a = point(px(1.), top);
    path.push_triangle((a, point(px(1.), bottom), a), (tag, tag, tag));
    path.bounds = bounds;
    path
}

pub(super) fn is_marker(path: &Path<ScaledPixels>) -> bool {
    path.vertices.len() == 3
        && path.vertices[0].st_position.x == BEGIN.x
        && path.color.is_transparent()
}

pub(super) struct Region {
    start: u32,
    end: u32,
    top: ScaledPixels,
    bottom: ScaledPixels,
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
                            && (visible.top() < r.top || visible.bottom() > r.bottom)
                            && r.clip.intersects(&visible)
                    }) else {
                        target.push(*original);
                        continue;
                    };
                    // Split straddling glyphs rather than blurring the entire
                    // line as its baseline crosses the edge of the overlay.
                    let mut sprite = *original;
                    for (lo, hi, soft) in [(r.clip.top(), r.top, true), (r.top, r.bottom, false), (r.bottom, r.clip.bottom(), true)] {
                        let y = lo.max(mask.top());
                        let end = hi.min(mask.bottom());
                        if y >= end || y >= visible.bottom() || end <= visible.top() { continue; }
                        sprite.content_mask.bounds.origin.y = y;
                        sprite.content_mask.bounds.size.height = end - y;
                        if soft {
                            sprite.$($alpha).+ = original.$($alpha).+ / TAPS.len() as f32;
                            for (x, y) in TAPS {
                                sprite.bounds.origin = original.bounds.origin + point(r.unit * x, r.unit * y);
                                target.push(sprite);
                            }
                        } else {
                            sprite.bounds = original.bounds;
                            sprite.$($alpha).+ = original.$($alpha).+;
                            target.push(sprite);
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
    let fence = |tag| {
        let mut p = marker(panel, px(60.), px(260.), tag).scale(2.);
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
    scene.insert_primitive(glyph(24., 275.)); // under the composer
    scene.insert_primitive(glyph(240., 275.)); // neighboring panel
    scene.insert_primitive(fence(END));
    scene.insert_primitive(glyph(24., 28.)); // pin text, not the transcript
    scene.finish();

    let mut out = Scene::default();
    assert!(super::project(&scene, &mut out));
    assert!(out.paths.is_empty());
    assert_eq!(scene.monochrome_sprites.len(), 5);
    let sprites = &out.monochrome_sprites;
    assert_eq!(sprites.len(), 2 * TAPS.len() + 4);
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
    assert!(sharp(240., 275.).is_some());
    assert!(sharp(24., 28.).is_some());
    for (y, h) in [(20., 40.), (260., 60.)] {
        let region = rect(0., y, 400., h).scale(2.);
        let soft = sprites.iter().filter(|s| s.content_mask.bounds == region);
        assert_eq!(soft.clone().count(), TAPS.len());
        assert!((soft.map(|s| s.color.a).sum::<f32>() - 1.).abs() < 1e-5);
    }
}
