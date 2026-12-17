//! Project a normally laid out chat into a map window, after GPUI has shaped
//! text, scrolled, clipped and rasterized at the native scale. No screen
//! capture, readback, resized editor, or new glyph atlas per pinch sample.
//!
//! GPUI exposes a finished Scene at PlatformWindow::draw but no subtree scale.
//! Two invisible, degenerate paths bracket the full-size panel. Their bounds
//! cover the panel, so GPUI's overlap ordering puts all its paint strictly
//! between them. The first carries the two destination corners in device
//! coordinates. Both are consumed here, never submitted to the GPU. Keeping
//! this in the scene also makes replay independent of mutable frame state.
use gpui::{
    AnyElement, Bounds, ContentMask, Hsla, Path, Pixels, Point, ScaledPixels, Scene,
    TransformationMatrix, canvas, div, prelude::*, size,
};

// Regular path vertices have nonnegative texture coordinates.
const FENCE: Point<f32> = Point { x: -1., y: -1. };

fn fence(source: Bounds<Pixels>, destination: Bounds<Pixels>) -> Path<Pixels> {
    let mut path = Path::new(source.origin);
    let start = source.origin + destination.origin;
    path.push_triangle(
        (start, source.origin + destination.bottom_right(), start),
        (FENCE, FENCE, FENCE),
    );
    path.bounds = source;
    path
}

/// The interaction layer is a sibling painted last, at actual map coordinates.
pub(crate) fn panel(body: AnyElement, destination: Bounds<Pixels>, background: Hsla) -> gpui::Div {
    let boundary = |target| {
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                window.paint_path(fence(bounds, target), gpui::transparent_black());
            },
        )
        .absolute()
        .inset_0()
    };
    div()
        .absolute()
        .inset_0()
        .overflow_hidden()
        .child(boundary(destination))
        .child(
            div()
                .size_full()
                .flex()
                .flex_col()
                .bg(background)
                .child(body),
        )
        .child(boundary(Bounds::default()))
}

struct Projection {
    start: u32,
    end: u32,
    offset: Point<ScaledPixels>,
    scale: f32,
    clip: Bounds<ScaledPixels>,
}

impl Projection {
    fn point(&self, p: Point<ScaledPixels>) -> Point<ScaledPixels> {
        p * self.scale + self.offset
    }

    fn rect(&self, bounds: &mut Bounds<ScaledPixels>) {
        bounds.origin = self.point(bounds.origin);
        bounds.size = bounds.size.map(|v| v * self.scale);
    }

    fn mask(&self, mask: &mut ContentMask<ScaledPixels>) {
        self.rect(&mut mask.bounds);
        mask.bounds = mask.bounds.intersect(&self.clip);
    }

    fn matrix(&self) -> TransformationMatrix {
        TransformationMatrix::unit()
            .translate(self.offset)
            .scale(size(self.scale, self.scale))
    }
}

fn is_fence(path: &Path<ScaledPixels>) -> bool {
    path.vertices.len() == 3 && path.vertices[0].st_position == FENCE && path.color.is_transparent()
}

/// Native renderers consume the already-sorted batches. Preserve their order
/// and atlas tiles, copying only the geometry, not GPUI's replay/event state.
/// Ordinary chat frames take the no-copy path.
pub(crate) fn project(scene: &Scene, out: &mut Scene) -> bool {
    let mut fences = scene.paths.iter().filter(|path| is_fence(path));
    let mut panels = Vec::new();
    while let (Some(begin), Some(end)) = (fences.next(), fences.next()) {
        let source = begin.bounds;
        let origin = begin.vertices[0].xy_position;
        let opposite = begin.vertices[1].xy_position;
        let scale = (opposite.x - origin.x) / source.size.width;
        panels.push(Projection {
            start: begin.order,
            end: end.order,
            scale,
            offset: origin - source.origin * scale,
            clip: source.intersect(&begin.content_mask.bounds),
        });
    }
    if panels.is_empty() {
        return false;
    }
    // Each primitive array is sorted by draw order. Walk each just once.
    macro_rules! project_batch {
        ($field:ident, $item:ident, $p:ident, $body:block) => {{
            let mut remaining = panels.as_slice();
            for $item in &mut out.$field {
                while remaining.first().is_some_and(|p| p.end <= $item.order) {
                    remaining = &remaining[1..];
                }
                let Some($p) = remaining.first() else { break };
                if $item.order > $p.start {
                    $p.mask(&mut $item.content_mask);
                    $body
                }
            }
        }};
    }
    out.quads.clone_from(&scene.quads);
    project_batch!(quads, q, p, {
        p.rect(&mut q.bounds);
        q.corner_radii *= p.scale;
        q.border_widths *= p.scale;
    });
    out.shadows.clone_from(&scene.shadows);
    project_batch!(shadows, s, p, {
        p.rect(&mut s.bounds);
        p.rect(&mut s.element_bounds);
        s.corner_radii *= p.scale;
        s.element_corner_radii *= p.scale;
        s.blur_radius *= p.scale;
    });
    out.underlines.clone_from(&scene.underlines);
    project_batch!(underlines, u, p, {
        p.rect(&mut u.bounds);
        u.thickness *= p.scale;
    });
    out.monochrome_sprites.clone_from(&scene.monochrome_sprites);
    project_batch!(monochrome_sprites, s, p, {
        s.transformation = p.matrix().compose(s.transformation);
    });
    out.subpixel_sprites.clone_from(&scene.subpixel_sprites);
    project_batch!(subpixel_sprites, s, p, {
        s.transformation = p.matrix().compose(s.transformation);
    });
    out.polychrome_sprites.clone_from(&scene.polychrome_sprites);
    project_batch!(polychrome_sprites, s, p, {
        p.rect(&mut s.bounds);
        s.corner_radii *= p.scale;
    });
    out.surfaces.clone_from(&scene.surfaces);
    project_batch!(surfaces, s, p, {
        p.rect(&mut s.bounds);
    });
    out.paths.clear();
    out.paths
        .extend(scene.paths.iter().filter(|path| !is_fence(path)).cloned());
    project_batch!(paths, path, p, {
        p.rect(&mut path.bounds);
        for v in &mut path.vertices {
            v.xy_position = p.point(v.xy_position);
        }
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        AtlasTextureId, AtlasTextureKind, AtlasTile, MonochromeSprite, Quad, TileId, point, px,
    };

    #[test]
    fn full_size_content_scales_together_but_chrome_and_native_tiles_do_not() {
        // Non-zero origin (safe area / docked sidebar) and a 2x device scale.
        let rect = |x, y, w, h| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        let source = rect(20., 40., 400., 800.);
        let mask = ContentMask {
            bounds: source.scale(2.),
        };
        let mark = |destination| {
            let mut path = fence(source, destination).scale(2.);
            path.content_mask = mask.clone();
            path
        };
        let full = Quad {
            bounds: mask.bounds,
            content_mask: mask.clone(),
            ..Default::default()
        };
        let tile = AtlasTile {
            texture_id: AtlasTextureId {
                index: 3,
                kind: AtlasTextureKind::Monochrome,
            },
            tile_id: TileId(1),
            padding: 1,
            bounds: Default::default(),
        };
        let mut scene = Scene::default();
        let mut out = Scene::default();
        scene.insert_primitive(full);
        assert!(!project(&scene, &mut out));
        for x in [10., 170.] {
            scene.insert_primitive(mark(rect(x, 100., 100., 200.)));
            scene.insert_primitive(full);
            scene.insert_primitive(MonochromeSprite {
                order: 0,
                pad: 0,
                bounds: rect(36., 72., 8., 16.).scale(2.),
                content_mask: ContentMask {
                    bounds: rect(20., 60., 400., 600.).scale(2.),
                },
                color: gpui::white(),
                tile,
                transformation: TransformationMatrix::unit(),
            });
            scene.insert_primitive(mark(Bounds::default()));
        }
        scene.insert_primitive(full);
        scene.finish();
        assert!(project(&scene, &mut out));
        assert!(out.paths.is_empty());
        assert_eq!(out.quads.len(), 4);
        assert_eq!(out.quads[0].bounds, full.bounds);
        assert_eq!(out.quads[3].bounds, full.bounds);
        for (i, x) in [30., 190.].into_iter().enumerate() {
            let panel = &out.quads[1 + i];
            assert_eq!(panel.bounds, rect(x, 140., 100., 200.).scale(2.));
            let glyph = &out.monochrome_sprites[i];
            assert_eq!(glyph.tile, tile);
            assert_eq!(
                glyph.content_mask.bounds,
                rect(x, 145., 100., 150.).scale(2.)
            );
            assert_eq!(
                glyph.transformation.apply(point(px(72.), px(144.))),
                point(px(2. * x + 8.), px(296.))
            );
            assert_eq!(
                scene.quads[1 + i].bounds,
                full.bounds,
                "never mutate GPUI replay state"
            );
        }
    }
}
