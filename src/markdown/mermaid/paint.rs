//! Project the reflowed tracks into the visible chat column. Paths, glyphs and
//! pointer targets share this transform, including while panning a tall graph.
use super::Target;
use crate::inline_zoom::Zoom;
use form_mermaid::{Edge, Label, Point as GridPoint, Scene, Shape};
use gpui::{Bounds, Hsla, PathBuilder, Pixels, Point, Window, point, px, quad, rgb, size};

#[derive(Clone, Copy)]
pub(super) struct Projection {
    pub viewport: Bounds<Pixels>,
    pub scale: f32,
    origin: Point<Pixels>,
}

impl Projection {
    pub fn new(scene: &Scene, viewport: Bounds<Pixels>, mut zoom: Zoom) -> Self {
        // The column or viewport may have changed since the last touch.
        zoom.clamp(viewport, scene.width / scene.height);
        let scale = zoom.zoom
            * (f32::from(viewport.size.width) / scene.width)
                .min(f32::from(viewport.size.height) / scene.height);
        let half = point(px(scene.width * scale / 2.), px(scene.height * scale / 2.));
        Self {
            viewport,
            scale,
            origin: viewport.center() + zoom.offset - half,
        }
    }

    pub fn at(self, p: GridPoint) -> Point<Pixels> {
        self.origin + point(px(p.x * self.scale), px(p.y * self.scale))
    }

    pub fn bounds(self, label: &Label) -> Bounds<Pixels> {
        Bounds::centered_at(
            self.at(label.center),
            size(px(label.width * self.scale), px(label.height * self.scale)),
        )
    }

    // Form routes are orthogonal. Pick the closest actual segment, not the
    // bounding box of a loop or the first edge between two nodes.
    pub fn edge_at(self, scene: &Scene, p: Point<Pixels>) -> Option<Target> {
        let mut closest = px(f32::INFINITY);
        let mut hit = None;
        for (id, edge) in scene.edges.iter().enumerate() {
            // A plain link's transparent button may cover a caption. The
            // caption paints above every wire, including at its corners.
            if edge
                .label
                .as_ref()
                .is_some_and(|l| self.bounds(l).contains(&p))
            {
                return Some(Target::Edge(id));
            }
            // At high magnification the stroke itself may exceed the normal
            // touch slop. Keep the full width interactive, even on thick links.
            let reach = (self.stroke(edge) * 0.5).max(px(8.));
            for pair in edge.points.windows(2) {
                let (a, b) = (self.at(pair[0]), self.at(pair[1]));
                let x = p.x.clamp(a.x.min(b.x), a.x.max(b.x));
                let y = p.y.clamp(a.y.min(b.y), a.y.max(b.y));
                let distance = (p.x - x).abs() + (p.y - y).abs();
                if distance <= reach && distance < closest {
                    closest = distance;
                    hit = Some(Target::Edge(id));
                }
            }
        }
        hit
    }

    fn stroke(self, edge: &Edge) -> Pixels {
        let units = if edge.thick { 0.8 } else { 0.42 };
        px((units * self.scale).max(0.85))
    }
}

#[derive(Clone, Copy)]
pub(super) struct Ink {
    pub dark: bool,
}

impl Ink {
    fn color(self, light: u32, dark: u32) -> Hsla {
        rgb(if self.dark { dark } else { light }).into()
    }

    pub fn paper(self) -> Hsla {
        self.color(0xffffff, 0x101216)
    }

    pub fn text(self, target: Target) -> Hsla {
        match target {
            Target::Node(_) => self.color(0x18324e, 0xedf2f9),
            Target::Edge(_) => self.color(0x405978, 0xedf2f9),
        }
    }

    pub fn accent(self) -> Hsla {
        self.color(0x0766cb, 0x65caff)
    }

    fn shape(self, target: Target, label: &Label) -> (Hsla, Hsla) {
        if matches!(target, Target::Edge(_)) {
            return (self.paper(), self.color(0xdae4ee, 0x425168));
        }
        match label.shape {
            Shape::Diamond => (
                self.color(0xfff2ca, 0x3a2c16),
                self.color(0xca8a31, 0xe3b96f),
            ),
            Shape::Rect { radius: 0. } => (
                self.color(0xedf5ff, 0x17283d),
                self.color(0x5a89c4, 0x81aee0),
            ),
            _ => (
                self.color(0xdcf7f0, 0x112f2c),
                self.color(0x259483, 0x5dc7b7),
            ),
        }
    }
}

fn polygon(points: &[Point<Pixels>], mut builder: PathBuilder, color: Hsla, window: &mut Window) {
    builder.add_polygon(points, true);
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

// The checked writer's form-grid-head marker is 2.8 x 2.4, with a notch
// 0.48 units in from the base. Both ends point away from their neighbor.
fn arrow(tip: Point<Pixels>, next: Point<Pixels>, scale: f32, color: Hsla, window: &mut Window) {
    let delta = next - tip;
    let length = f32::from(delta.x.abs() + delta.y.abs());
    if length == 0. {
        return;
    }
    // A compressed channel can be shorter than the original marker. Never
    // extend the head past the elbow, even under high magnification.
    let axis = delta * (scale / length).min(1. / 2.8);
    let side = point(-axis.y, axis.x) * 1.2;
    let base = tip + axis * 2.8;
    polygon(
        &[tip, base + side, tip + axis * 2.32, base - side],
        PathBuilder::fill(),
        color,
        window,
    );
}

fn route(edge: &Edge, view: Projection, ink: Ink, active: Option<bool>, window: &mut Window) {
    let color = match active {
        Some(true) => ink.accent(),
        Some(false) => ink.color(0xa6b6c7, 0x515f70),
        None => ink.color(0x344966, 0xacbdd1),
    };
    let scale = view.scale;
    let emphasis = if active == Some(true) { 1.65 } else { 1. };
    let mut path = PathBuilder::stroke(view.stroke(edge) * emphasis);
    if edge.dashed {
        path = path.dash_array(&[px(1.7 * scale), px(1.1 * scale)]);
    }
    let points = &edge.points;
    let last = points.len() - 1;
    path.move_to(view.at(points[0]));
    for &p in &points[1..] {
        path.line_to(view.at(p));
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
    let scale = if last == 1 && edge.start_arrow && edge.end_arrow {
        // Leave some shaft visible between opposing heads.
        let d = points[0];
        let e = points[1];
        scale * (((d.x - e.x).abs() + (d.y - e.y).abs()) / 6.).min(1.)
    } else {
        scale
    };
    if edge.start_arrow {
        arrow(view.at(points[0]), view.at(points[1]), scale, color, window);
    }
    if edge.end_arrow {
        arrow(
            view.at(points[last]),
            view.at(points[last - 1]),
            scale,
            color,
            window,
        );
    }
}

pub(super) fn scene(
    scene: &Scene,
    view: Projection,
    ink: Ink,
    selected: Option<Target>,
    window: &mut Window,
) {
    for (id, edge) in scene.edges.iter().enumerate() {
        let active = selected.map(|target| target.touches(edge, id));
        route(edge, view, ink, active, window);
    }
    for target in Target::all(scene) {
        let Some(label) = target.label(scene) else {
            continue;
        };
        let bounds = view.bounds(label);
        if !bounds.intersects(&window.content_mask().bounds) {
            continue;
        }
        let (mut fill, mut line) = ink.shape(target, label);
        let mut weight = if matches!(target, Target::Node(_)) {
            0.42
        } else {
            0.2
        };
        if Some(target) == selected {
            fill = ink.color(0xd4ebff, 0x193e58);
            line = ink.accent();
            weight = 0.85;
        } else if let Some(Target::Edge(id)) = selected {
            let edge = &scene.edges[id];
            if target == Target::Node(edge.from) || target == Target::Node(edge.to) {
                line = ink.accent();
            }
        }
        let stroke = px((weight * view.scale).max(0.75));
        let radius = match label.shape {
            Shape::Rect { radius: 6. } => bounds.size.height.min(bounds.size.width) * 0.5,
            Shape::Rect { radius } => px(radius * view.scale),
            Shape::Circle => bounds.size.width * 0.5,
            Shape::Diamond => {
                let c = bounds.center();
                let vertices = [
                    point(c.x, bounds.top()),
                    point(bounds.right(), c.y),
                    point(c.x, bounds.bottom()),
                    point(bounds.left(), c.y),
                ];
                polygon(&vertices, PathBuilder::fill(), fill, window);
                polygon(&vertices, PathBuilder::stroke(stroke), line, window);
                continue;
            }
        };
        // SVG strokes straddle the outline, GPUI borders sit inside it.
        window.paint_quad(quad(
            bounds.dilate(stroke * 0.5),
            radius,
            fill,
            stroke,
            line,
            Default::default(),
        ));
    }
}
