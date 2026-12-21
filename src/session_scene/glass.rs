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
// The board and input faces add their own tint. Keep the wash beneath them
// light enough to see a blurred line, and meet each fade at the same alpha.
const HEAD: f32 = 0.56;
const FOOT: f32 = 0.68;

// Contrast can gently fall off over a line of text. At the unpinned viewport
// and composer only the weak end of the blur ramp reaches into the reader.
const WASH: f32 = 32.;
const FROST: f32 = 16.;
const SPILL: f32 = 6.;
// Keep the backdrop fully blurred for 8pt past the prompt paper, then
// feather it out. The available gap still caps the halo during handoff.
const PIN_SPILL: f32 = 8. + FROST;
const HALO: f32 = 4.;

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

pub(crate) fn editor(bg: Hsla) -> Background {
    wash(bg, FOOT, 0.78)
}

pub(crate) fn pill(surface: Hsla) -> Background {
    wash(surface, 0.90, 0.84)
}

type Faces = [Option<(Bounds<Pixels>, f32)>; 2];

#[derive(Default)]
struct Overlays {
    board: Cell<Pixels>,
    pin_bottom: Cell<Option<Pixels>>,
    pin_target: Cell<Option<Pixels>>,
    next_prompt: Cell<Option<Pixels>>,
    pinned_row: Cell<Option<Bounds<Pixels>>>,
    jump: Cell<Option<Bounds<Pixels>>>,
    notice: Cell<Option<(Bounds<Pixels>, f32)>>,
}

impl Overlays {
    fn faces(&self) -> Faces {
        [self.jump.get().map(|face| (face, 1.)), self.notice.get()]
    }

    fn fades(&self, top: Pixels, bottom: Pixels, above: Pixels, below: Pixels) -> Point<Pixels> {
        // Leave a clear reading area even above a landscape keyboard. Retreat
        // into the padding at either end. Neither a continuing prompt nor
        // the next one is part of the answer's transition.
        let extent = ((bottom - top) * 0.22).clamp(px(0.), px(WASH));
        let room = self
            .next_prompt
            .get()
            .map_or(above, |next| above.min(next - top));
        let head = self
            .pinned_row
            .get()
            .map_or(room, |row| room.min(top - row.bottom()));
        point(head.clamp(px(0.), extent), below.clamp(px(0.), extent))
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
                    .bg(wash(bg, 0.62, HEAD))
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

    pub(crate) fn approaching(&self, next_prompt: Option<Pixels>) {
        self.0.next_prompt.set(next_prompt);
    }

    fn measure_face(
        &self,
        measure: impl FnOnce(&Overlays, Bounds<Pixels>) + 'static,
    ) -> gpui::Canvas<()> {
        let overlays = self.0.clone();
        gpui::canvas(
            move |bounds, _, _| measure(&overlays, bounds),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// Measure the paper, not the extra inset or minimum height of its hit
    /// target. A long paste hands back to the native row at its text seam.
    pub(crate) fn pin_face(
        &self,
        row: Option<Bounds<Pixels>>,
        seam: Option<Pixels>,
    ) -> impl IntoElement + use<> {
        self.measure_face(move |overlays, bounds| {
            overlays
                .pin_bottom
                .set(Some(seam.unwrap_or(bounds.bottom())));
            overlays.pinned_row.set(row);
        })
    }

    /// Measure the face, not its larger tap target. The pill can change width
    /// with every tool name, elapsed-time unit or accessibility text size.
    pub(crate) fn jump_face(&self) -> impl IntoElement + use<> {
        self.measure_face(|overlays, bounds| overlays.jump.set(Some(bounds)))
    }

    /// Follow the foreground fade without reserving a native hit target.
    pub(crate) fn notice_face(&self, opacity: f32) -> impl IntoElement + use<> {
        self.measure_face(move |overlays, bounds| {
            overlays
                .notice
                .set((opacity > 0.).then_some((bounds, opacity.min(1.))));
        })
    }

    pub(crate) fn pin_target(&self, bottom: Pixels) {
        self.0.pin_target.set(Some(bottom));
    }

    /// A native control cannot paint under the glass as the transcript can.
    /// Cut out the pinned prompt and the whole jump target, not just its face.
    pub(crate) fn interactive_bounds(&self, mut viewport: Bounds<Pixels>) -> Bounds<Pixels> {
        let top = self
            .0
            .pin_target
            .get()
            .unwrap_or(viewport.top())
            .clamp(viewport.top(), viewport.bottom());
        let bottom = self.0.jump.get().map_or(viewport.bottom(), |pill| {
            pill.top().min(viewport.bottom() - px(44.))
        });
        viewport.origin.y = top;
        viewport.size.height = (bottom - top).max(px(0.));
        viewport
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
        let dock = bounds.top();
        let top = self
            .glass
            .0
            .pin_bottom
            .get()
            .unwrap_or(dock)
            .clamp(dock, bounds.bottom());
        let faces = self.glass.0.faces();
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
        let fades = self
            .glass
            .0
            .fades(top, bottom, offset + (top - dock), below);
        // When the space narrows, retreat under the surface. Never squeeze
        // a full blur transition into the last few pixels of a glyph.
        let spill = point(
            fades.x.min(px(if top > dock { PIN_SPILL } else { SPILL })),
            fades.y.min(px(SPILL)),
        );
        bounds.origin.y -= above;
        bounds.size.height += above + below;
        let frosted = faces.iter().any(Option::is_some)
            || top > bounds.top()
            || fades.x > px(0.)
            || below > px(0.);
        if frosted {
            window.paint_path(
                marker(bounds, top, bottom, spill, BEGIN, faces),
                gpui::transparent_black(),
            );
        }
        self.inner
            .paint(id, inspector, bounds, layout, prepaint, window, cx);
        if frosted {
            window.paint_path(
                marker(bounds, top, bottom, spill, END, [None; 2]),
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
            // The prompt paper already protects its text. Fade continuously
            // from the board through the pin, without a dark stripe where
            // the paper ends. Only the blur follows that edge.
            for (y, height, from, to) in [
                (dock, top - dock + fades.x, HEAD, 0.),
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
    spill: Point<Pixels>,
    tag: Point<f32>,
    faces: Faces,
) -> Path<Pixels> {
    let mut path = Path::new(bounds.origin);
    let a = point(px(1.), top);
    // Texture coordinates are not transformed by GPUI. Store the two spill
    // lengths there in logical points and scale them with the unit marker.
    path.push_triangle(
        (a, point(px(1.), bottom), a),
        (tag, tag, spill.map(f32::from)),
    );
    // One triangle per visible pill. Like spill, opacity is independent of scale.
    for (face, opacity) in faces.into_iter().flatten() {
        path.push_triangle(
            (face.origin, face.bottom_right(), face.origin),
            (tag, tag, point(opacity, 0.)),
        );
    }
    path.bounds = bounds;
    path
}

pub(super) fn is_marker(path: &Path<ScaledPixels>) -> bool {
    matches!(path.vertices.len(), 3 | 6 | 9)
        && path.vertices[0].st_position.x == BEGIN.x
        && path.color.is_transparent()
}

struct Pill {
    face: Bounds<ScaledPixels>,
    halo: Bounds<ScaledPixels>,
    left: ScaledPixels,
    right: ScaledPixels,
    opacity: f32,
}

impl Pill {
    fn new(face: Bounds<ScaledPixels>, opacity: f32, unit: ScaledPixels) -> Self {
        let radius = face.size.height * 0.5;
        Self {
            face,
            halo: face.dilate(unit * HALO),
            left: face.left() + radius,
            right: face.right() - radius,
            opacity,
        }
    }

    fn flat(&self, area: Bounds<ScaledPixels>) -> bool {
        area.left() >= self.left && area.right() <= self.right
    }

    fn strength(
        &self,
        area: Bounds<ScaledPixels>,
        sample: Point<ScaledPixels>,
        unit: ScaledPixels,
    ) -> f32 {
        // Another cap can subdivide our flat middle. Its grid center may
        // land outside that middle, but must not weaken this pill's lip.
        let dx = if self.flat(area) {
            0.
        } else {
            ((self.left - sample.x).max(sample.x - self.right) / unit).max(0.)
        };
        let dy = (sample.y - self.face.center().y) / unit;
        let distance = dx.hypot(dy) - self.face.size.height * 0.5 / unit;
        self.opacity * smooth((HALO - distance) / (2. * HALO))
    }
}

pub(super) struct Region {
    start: u32,
    end: u32,
    clear: Point<ScaledPixels>,
    pills: [Option<Pill>; 2],
    clip: Bounds<ScaledPixels>,
    unit: ScaledPixels,
}

pub(super) fn regions(scene: &Scene) -> Vec<Region> {
    let mut result: Vec<Region> = Vec::new();
    for path in scene.paths.iter().filter(|p| is_marker(p)) {
        let clip = path.clipped_bounds();
        let a = &path.vertices[0];
        if a.st_position == BEGIN {
            let unit = a.xy_position.x;
            let spill = path.vertices[2].st_position.map(|v| unit * v);
            let mut faces = path.vertices[3..].chunks_exact(3);
            result.push(Region {
                start: path.order,
                end: 0,
                clip,
                unit,
                clear: point(
                    a.xy_position.y + spill.x,
                    path.vertices[1].xy_position.y - spill.y,
                ),
                pills: std::array::from_fn(|_| {
                    let v = faces.next()?;
                    let face = Bounds::from_corners(v[0].xy_position, v[1].xy_position);
                    Some(Pill::new(face, v[2].st_position.x, unit))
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
    mut draw: impl FnMut(ScaledPixels, ScaledPixels, ScaledPixels),
) {
    while start < end {
        let mut next = end;
        let mut sample = None;
        for &(lo, hi) in ramps {
            if start < lo {
                next = next.min(lo);
            } else if start < hi {
                // All glyphs, images and masks sample one device-pixel grid.
                // Only clip a cell to the sprite, never re-center its weight.
                let cell = (start / step).floor();
                next = next.min(hi).min(step * (cell + 1.));
                sample = Some(step * (cell + 0.5));
            }
        }
        draw(start, next, sample.unwrap_or((start + next) * 0.5));
        start = next;
    }
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

impl Region {
    fn pills_over(&self, area: Bounds<ScaledPixels>) -> impl Iterator<Item = &Pill> {
        self.pills
            .iter()
            .flatten()
            .filter(move |p| p.halo.intersects(&area))
    }

    fn affects(&self, order: u32, visible: Bounds<ScaledPixels>) -> bool {
        self.start < order
            && order < self.end
            && (visible.top() < self.clear.x
                || visible.bottom() > self.clear.y
                || self.pills_over(visible).next().is_some())
            && self.clip.intersects(&visible)
    }

    fn slices(&self, area: Bounds<ScaledPixels>, mut draw: impl FnMut(Bounds<ScaledPixels>, f32)) {
        let depth = self.unit * FROST;
        let upper = self.clear.x - depth;
        let lower = self.clear.y + depth;
        if area.bottom() <= upper || area.top() >= lower {
            return draw(area, 1.);
        }
        let pixel = px(1.).scale(1.);
        let step = pixel * (self.unit * 2. / pixel).round().max(1.);
        // The two edges plus at most two lips per pill, all on one grid.
        let mut ramps = [(lower, lower); 6];
        ramps[0] = (upper, self.clear.x);
        ramps[1] = (self.clear.y, lower);
        let mut count = 2;
        for pill in self.pills_over(area) {
            ramps[count] = (pill.halo.top(), pill.halo.bottom());
            // Away from the round caps, only the two lips of the pill
            // change strength. Its fully covered center needs just one disk.
            if pill.flat(area) {
                let inset = self.unit * HALO + step * 0.5;
                ramps[count].1 = pill.face.top() + inset;
                count += 1;
                ramps[count] = (pill.face.bottom() - inset, pill.halo.bottom());
            }
            count += 1;
        }
        let ramps = &ramps[..count];
        strips(area.top(), area.bottom(), step, ramps, |y1, y2, y| {
            // The capsule may subdivide a constant band. Its grid center
            // must not pull a fractional sliver of the editor into the reader.
            let edge = if y1 >= self.clear.x && y2 <= self.clear.y {
                0.
            } else if y2 <= upper || y1 >= lower {
                1.
            } else {
                smooth((self.clear.x - y).max(y - self.clear.y) / depth)
            };
            let mut band = area;
            band.origin.y = y1;
            band.size.height = y2 - y1;
            if count == 2 || edge == 1. {
                return draw(band, edge);
            }
            let mut caps = [(area.right(), area.right()); 4];
            let mut n = 0;
            for pill in self.pills_over(band) {
                caps[n] = (pill.halo.left(), pill.left);
                caps[n + 1] = (pill.right, pill.halo.right());
                n += 2;
            }
            if n == 0 {
                return draw(band, edge);
            }
            strips(area.left(), area.right(), step, &caps[..n], |x1, x2, x| {
                band.origin.x = x1;
                band.size.width = x2 - x1;
                // One backdrop sample even where both pills meet the editor.
                let mut strength = edge;
                for pill in self.pills_over(band) {
                    strength = strength.max(pill.strength(band, point(x, y), self.unit));
                }
                draw(band, strength);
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
        ($batch:ident, $image:literal, $($alpha:ident).+) => {{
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
                        let sharp = 1. - strength;
                        let wide = (strength * 2. - 1.).max(0.);
                        let outer = wide / 13.;
                        let inner = outer + (1. - sharp - wide) / 5.;
                        let opacity = original.$($alpha).+;
                        let mut coverage = 1. - opacity;
                        for (weight, taps) in [
                            (sharp + inner, &TAPS[..1]),
                            (inner, &TAPS[1..5]),
                            (outer, &TAPS[5..]),
                        ] {
                            if weight <= 0. { continue; }
                            let contribution = opacity * weight;
                            for &(x, y) in taps {
                                // Image taps cover one another, not just the background.
                                // Source-over needs 1, 1/2, 1/3, ... for an equal mix.
                                // Using 1/N everywhere darkens flat colors in visible
                                // steps as the kernel changes. Glyph masks are sparse.
                                sprite.$($alpha).+ = if $image {
                                    coverage += contribution;
                                    contribution / coverage
                                } else {
                                    contribution
                                };
                                let offset = point(r.unit * x, r.unit * y);
                                let mut source = visible;
                                source.origin += offset;
                                if !source.intersects(&bounds) { continue; }
                                // A tap can move clipped pixels back into the
                                // destination. Respect both ends of the sample.
                                if visible != original.bounds {
                                    sprite.content_mask.bounds = bounds.intersect(&source);
                                }
                                sprite.bounds.origin = original.bounds.origin + offset;
                                target.push(sprite);
                            }
                        }
                    });
                }
            }
        }};
    }
    blur!(monochrome_sprites, false, color.a);
    blur!(subpixel_sprites, false, color.a);
    blur!(polychrome_sprites, true, opacity);
}

#[cfg(test)]
#[gpui::test]
fn notice_measures_its_fade_without_resizing_live_html(cx: &mut gpui::TestAppContext) {
    let cx = cx.add_empty_window();
    let rect = |x, y, w, h| Bounds::new(point(px(x), px(y)), gpui::size(px(w), px(h)));
    let viewport = rect(10., 20., 300., 400.);
    let notice = rect(55., 324., 210., 30.);
    let jump = rect(85., 390., 150., 26.);
    for opacity in [0., 0.25, 1.] {
        let glass = Glass::default();
        cx.draw(notice.origin, notice.size, |_, _| {
            div()
                .relative()
                .size_full()
                .opacity(opacity)
                .child(glass.notice_face(opacity))
        });
        let measured = (opacity > 0.).then_some((notice, opacity));
        assert_eq!(glass.0.faces(), [None, measured]);
        assert_eq!(glass.interactive_bounds(viewport), viewport);
        glass.pin_target(px(70.));
        cx.draw(jump.origin, jump.size, |_, _| {
            div().relative().size_full().child(glass.jump_face())
        });
        assert_eq!(glass.0.faces(), [Some((jump, 1.)), measured]);
        // Keep the entire 44pt jump target, not the notice, out of live HTML.
        assert_eq!(
            glass.interactive_bounds(viewport),
            rect(10., 70., 300., 306.)
        );
    }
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
    let notice = rect(35., 116., 130., 26.);
    let fence = |tag| {
        let mut p = marker(
            panel,
            px(60.),
            px(260.),
            point(px(SPILL), px(SPILL)),
            tag,
            [
                (tag == BEGIN).then_some((pill, 1.)),
                (tag == BEGIN).then_some((notice, 0.25)),
            ],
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
    scene.insert_primitive(glyph(24., 69.)); // first full line below the prompt
    scene.insert_primitive(glyph(75., 121.)); // fading notice backdrop
    scene.insert_primitive(glyph(24., 170.)); // reading area
    scene.insert_primitive(glyph(24., 192.)); // next to the pill
    scene.insert_primitive(glyph(75., 192.)); // underneath its face
    scene.insert_primitive(glyph(24., 252.)); // half under the editor
    scene.insert_primitive(glyph(24., 275.)); // under the composer
    scene.insert_primitive(glyph(240., 275.)); // neighboring panel
    // A pane can clip both axes independently of the transcript viewport.
    let clipped = MonochromeSprite {
        bounds: rect(100., 30., 12., 16.).scale(2.),
        content_mask: ContentMask {
            bounds: rect(104., 31., 6., 8.).scale(2.),
        },
        ..glyph(100., 30.)
    };
    scene.insert_primitive(clipped);
    // One sprite spans both ramps, the reading area and both fully covered
    // regions. Its location avoids the pill and its clipping is panel-local.
    let tall = MonochromeSprite {
        bounds: rect(172., 20., 8., 300.).scale(2.),
        ..glyph(172., 20.)
    };
    scene.insert_primitive(tall);
    scene.insert_primitive(fence(END));
    scene.insert_primitive(glyph(24., 28.)); // pin text, not the transcript
    scene.insert_primitive(glyph(95., 121.)); // foreground notice label
    scene.insert_primitive(glyph(75., 192.)); // foreground label at the same location
    scene.finish();

    let mut out = Scene::default();
    assert!(super::project(&scene, &mut out));
    assert!(out.paths.is_empty());
    assert_eq!(scene.monochrome_sprites.len(), 14);
    let sprites = &out.monochrome_sprites;
    let sharp = |x, y| {
        sprites
            .iter()
            .any(|s| s.bounds == glyph(x, y).bounds && s.color.a == 1.)
    };
    // A single atlas glyph crosses the edge. Its covered end is frosted,
    // but the exposed end must be as sharp as the next full line.
    for (start, covered, exposed) in [(52., 53., 67.), (252., 267., 253.)] {
        let center = |y| {
            let p = point(px(28.), px(y)).map(|v| v.scale(2.));
            let mut matching = sprites.iter().filter(|s| {
                s.bounds == glyph(24., start).bounds && s.content_mask.bounds.contains(&p)
            });
            let alpha = matching.next().expect("center tap").color.a;
            assert!(matching.next().is_none(), "no double painted fragment");
            alpha
        };
        assert!(center(covered) < 0.25);
        assert_eq!(center(exposed), 1.);
    }
    assert!(sharp(24., 69.));
    assert!(sharp(95., 121.));
    let under_notice = point(px(79.), px(129.)).map(|v| v.scale(2.));
    let taps: Vec<_> = sprites
        .iter()
        .filter(|s| {
            s.content_mask.bounds.contains(&under_notice) && s.bounds.contains(&under_notice)
        })
        .collect();
    assert_eq!(taps.len(), 5, "one weak disk beneath the fading notice");
    assert!((taps.iter().map(|tap| tap.color.a).sum::<f32>() - 1.).abs() < 1e-5);
    assert_eq!(
        taps.iter()
            .find(|s| s.bounds == glyph(75., 121.).bounds)
            .unwrap()
            .color
            .a,
        0.8
    );
    assert!(sharp(24., 170.));
    assert!(sharp(24., 192.));
    assert!(sharp(75., 192.));
    assert!(sharp(240., 275.));
    assert!(sharp(24., 28.));
    let mut clipped_taps = 0;
    // Reversing a fractional atlas offset can round by a few float ulps.
    let clip = clipped.content_mask.bounds.dilate(px(0.001).scale(2.));
    for tap in sprites
        .iter()
        .filter(|s| s.bounds.size == clipped.bounds.size)
    {
        let mut sampled = tap.content_mask.bounds;
        assert!(
            sampled.is_contained_within(&clip),
            "destination {sampled:?} outside {clip:?}"
        );
        sampled.origin -= tap.bounds.origin - clipped.bounds.origin;
        assert!(
            sampled.is_contained_within(&clip),
            "source {sampled:?} outside {clip:?}"
        );
        clipped_taps += 1;
    }
    assert_eq!(clipped_taps, TAPS.len());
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
fn prompt_frost_preserves_photo_coverage_through_the_entire_ramp() {
    use gpui::{
        AtlasTextureId, AtlasTextureKind, AtlasTile, ContentMask, PolychromeSprite, TileId,
    };

    for scale in [1., 1.69, 2., 3.] {
        let panel =
            Bounds::from_corners(point(px(0.), px(0.)), point(px(300.), px(500.))).scale(scale);
        let seam = 55.;
        let region = Region {
            start: 1,
            end: 3,
            clip: panel,
            clear: point(px(seam + PIN_SPILL), px(500.)).map(|v| v.scale(scale)),
            pills: [None, None],
            unit: px(1.).scale(scale),
        };
        let mut scene = Scene::default();
        let mut out = Scene::default();
        for opacity in [1., 0.65, 0.] {
            scene.polychrome_sprites.clear();
            scene.polychrome_sprites.push(PolychromeSprite {
                order: 2,
                pad: 0,
                bounds: panel,
                content_mask: ContentMask { bounds: panel },
                grayscale: false.into(),
                opacity,
                corner_radii: Default::default(),
                tile: AtlasTile {
                    texture_id: AtlasTextureId {
                        index: 1,
                        kind: AtlasTextureKind::Polychrome,
                    },
                    tile_id: TileId(1),
                    padding: 1,
                    bounds: Default::default(),
                },
            });
            sprites(&scene, &mut out, std::slice::from_ref(&region));
            // Composite an interior column of a flat photo on a black page.
            // A change of tap count must not darken even one row of pixels.
            for dy in -8..=26 {
                let p = point(px(150.), px(seam + dy as f32 + 0.25)).map(|v| v.scale(scale));
                let mut alpha = 0.;
                let mut taps = 0;
                for sprite in &out.polychrome_sprites {
                    if sprite.content_mask.bounds.contains(&p) {
                        alpha += (1. - alpha) * sprite.opacity;
                        taps += 1;
                    }
                }
                assert!((alpha - opacity).abs() < 1e-5, "{scale}x, {dy}: {alpha}");
                if dy <= 12 {
                    assert_eq!(taps, TAPS.len(), "strong blur past the paper at {dy}pt");
                } else if (18..=20).contains(&dy) {
                    assert_eq!(taps, 5, "soft falloff outside the prompt halo");
                } else if dy >= 24 {
                    assert_eq!(taps, 1, "sharp outside the halo");
                }
            }
        }
    }
}

#[test]
fn glass_samples_one_field_across_glyphs_and_overlapping_surfaces() {
    for scale in [1., 1.69, 2., 3.] {
        let rect =
            |x, y, w, h| Bounds::new(point(px(x), px(y)), gpui::size(px(w), px(h))).scale(scale);
        let panel = rect(0., 0., 200., 320.);
        let unit = px(1.).scale(scale);
        let make = |jump: bool, editor: bool, notice: f32| Region {
            start: 1,
            end: 3,
            clip: panel,
            clear: point(px(66.25), px(if editor { 254.25 } else { 320. })).map(|v| v.scale(scale)),
            pills: [
                jump.then(|| Pill::new(rect(40., 232., 119.25, 26.), 1., unit)),
                (notice > 0.).then(|| Pill::new(rect(20., 244., 130., 26.), notice, unit)),
            ],
            unit,
        };
        let stack = make(true, true, 0.);
        let editor = make(false, true, 0.);
        let jump = make(true, false, 0.);
        let notice = make(false, false, 1.);
        let fading = make(true, true, 0.375);
        let mut pinned = make(false, false, 0.);
        pinned.pills[0] = Some(Pill::new(rect(40., 46., 120., 30.), 0.375, unit));
        let mut center = Vec::new();
        stack.slices(rect(90., 239., 10., 12.), |_, s| center.push(s));
        assert_eq!(center, [1.], "a covered center costs one slice");
        let sample = |r: &Region, area, x, y| {
            let x = px(x).scale(scale);
            let y = px(y).scale(scale);
            let mut hit = None;
            r.slices(area, |b, s| {
                if b.left() <= x && x < b.right() && b.top() <= y && y < b.bottom() {
                    assert!(hit.replace(s).is_none(), "double blur");
                }
            });
            hit.expect("no gap in the field")
        };
        // The same fragment of a tall image, an ascender and a smaller
        // clipped glyph cannot have three different blur strengths.
        for y in [54.1, 58.3, 61.5, 64.7, 67.2] {
            let expected = sample(&stack, panel, 24.5, y);
            // In the flat middle of a notice crossing the pinned prompt,
            // the prompt's own frost must never fade with the notice.
            assert_eq!(sample(&pinned, panel, 93.3, y), expected.max(0.375));
            for area in [rect(22., 50.3, 8., 18.), rect(23., 53.7, 5., 14.)] {
                assert_eq!(sample(&stack, area, 24.5, y), expected);
            }
        }
        // Traverse the lips and round caps of two pills sharing the editor
        // transition. Fade only the notice before taking the strongest field.
        for x in [
            16.1, 22.7, 36.1, 44.7, 52.2, 53.1, 93.3, 139.3, 146.1, 146.9, 152.2, 163.9,
        ] {
            for y in [241.5, 244.3, 252.3, 254.1, 255.7, 257.4, 260.9, 265.1] {
                let expected = sample(&editor, panel, x, y).max(sample(&jump, panel, x, y));
                assert_eq!(sample(&stack, panel, x, y), expected, "{scale}x at {x},{y}");
                let expected = expected.max(0.375 * sample(&notice, panel, x, y));
                assert_eq!(
                    sample(&fading, panel, x, y),
                    expected,
                    "{scale}x at {x},{y} fading"
                );
            }
        }
    }
}

#[test]
fn edge_fades_track_scroll_even_without_pins_and_yield_to_incoming_prompts() {
    let glass = Glass::default();
    let fades = |offset, remaining| glass.0.fades(px(80.), px(560.), px(offset), px(remaining));
    assert_eq!(fades(0., 0.), point(px(0.), px(0.)));
    assert_eq!(fades(0., 100.), point(px(0.), px(32.)));
    assert_eq!(fades(100., 0.), point(px(32.), px(0.)));
    assert_eq!(fades(12., 10.), point(px(12.), px(10.)));
    glass.approaching(Some(px(87.)));
    assert_eq!(fades(100., 100.).x, px(7.));
    glass.approaching(Some(px(80.)));
    assert_eq!(fades(100., 100.).x, px(0.));
    glass.approaching(None);
    let compact = glass.0.fades(px(80.), px(130.), px(100.), px(100.));
    assert!(compact.x + compact.y < px(25.));
    let mut row = Bounds::new(point(px(0.), px(30.)), gpui::size(px(300.), px(110.)));
    for (bottom, fade) in [(140., 0.), (80., 0.), (79., 1.), (48., 32.)] {
        row.size.height = px(bottom) - row.top();
        glass.0.pinned_row.set(Some(row));
        assert_eq!(fades(100., 100.).x, px(fade));
    }
}
