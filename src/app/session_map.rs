//! Pinch and pan the live chat into the session map. Releasing keeps that view;
//! the Show map menu still fits every session in one step.
use super::{ConnectionPhase, MobileApp, Screen, SessionShortcut, label};
use super::a11y::A11yExt as _;
use super::niri_layout::Tile;
use crate::haptics::{self, Haptic};
use crate::ink_border::map_frame;
use crate::platform::PanInput;
use crate::theme::Theme;
use gpui::{
    AnyElement, Bounds, Context, MouseButton, PinchEvent, Pixels, Point, ScrollWheelEvent,
    TouchPhase, Window, div, point, prelude::*, px, size,
};
use jcode_mobile_core::session::{Role, SessionState};
use std::time::Instant;

#[path = "session_map_gaps.rs"]
mod gaps;
#[path = "session_map_minimap.rs"]
mod minimap;

/// Ignore two-finger jitter near full-size chat. Beyond this point the
/// toolbar is visible and releasing keeps the exact position, not a preset.
const MAP_START: f32 = 0.08;
/// Strips, as on desktop.
pub(super) const STRIPS: usize = 4;
/// The same rows the map presents, flattened top to bottom. A phone strip is
/// never part of a computer workspace, even if their numbers match.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum TabWorkspace<'a> {
    Computer((&'a str, u16, u16)),
    Phone(usize),
}
/// Mini panel size relative to the screen.
const SCALE: f32 = 0.2;
const GAP: f32 = 18.;
const ADD_GAP: f32 = 8.;
const ROW_GAP: f32 = 22.;
/// Canvas margin; also room for each strip's label.
const PAD: f32 = 24.;
const ADD_W: f32 = 44.;
const WORKSPACE_GAP: f32 = 44.;
const MIN_STACK_HEIGHT: f32 = 62.;
const TOOLBAR: f32 = 48.;
const CONTROLS_HEIGHT: f32 = 48.;

fn ring_color(t: &Theme) -> gpui::Hsla {
    gpui::rgb(if t.background.l < 0.5 { 0x80caff } else { 0x12628b }).into()
}

struct Pinch {
    /// Finger separation relative to the start of this gesture.
    spread: f32,
    start_scale: f32,
    midpoint: Point<Pixels>,
    before: Option<(f32, f32)>,
    before_hover: Option<u64>,
}

/// Two-finger movement since the last paint. GPUI reports the contacts one
/// at a time, and the map's first layout may happen *after* both have lifted.
struct Zoom {
    from: Point<Pixels>,
    to: Point<Pixels>,
    scale: f32,
}

impl Pinch {
    fn progress(&self, from_chat: bool) -> f32 {
        // Preserve spread-to-open from chat. In the map, pinching always
        // shrinks the windows and spreading grows them, even across lifts.
        let ratio = if from_chat && self.spread > 1. { self.spread.recip() } else { self.spread };
        // Apply the ratio to the actual chat size, not its distance to Fit.
        // Halving the finger gap halves a window until the whole map fits.
        (1. - self.start_scale * ratio).max(0.)
    }
}

/// Menu actions and cancelled gestures ease to their destination. An
/// intentional pinch needs no animation after the fingers leave the screen.
struct Settle {
    from: f32,
    duration: f32,
    elapsed: f32,
}

impl Settle {
    fn new(from: f32, to: f32) -> Self {
        let duration = 0.11 + 0.16 * (to - from).abs().sqrt();
        Self { from, duration, elapsed: 0. }
    }

    fn advance(&mut self, dt: f32, to: f32) -> f32 {
        self.elapsed += dt;
        let u = (self.elapsed / self.duration).min(1.);
        if u == 1. { return to; }
        lerp(self.from, to, smooth(u))
    }
}

fn smooth(t: f32) -> f32 {
    t * t * (3. - 2. * t)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct View {
    scale: f32,
    offset: (f32, f32),
}

impl View {
    fn fit(size: (f32, f32), screen: (f32, f32)) -> Self {
        let scale = (screen.0 / size.0).min(screen.1 / size.1).min(1.);
        let offset = ((size.0 * scale - screen.0) / 2., (size.1 * scale - screen.1) / 2.);
        Self { scale, offset }
    }
}

#[derive(Default)]
pub(super) struct State {
    /// Fraction of full chat size removed. 0 = chat, 1 requests Fit.
    /// This stays independent of how many sessions have loaded so far.
    pub(super) progress: f32,
    /// Last committed progress. A cancelled pinch restores it exactly.
    target: f32,
    /// Selected window size at Fit relative to a full chat, from the layout.
    fit_scale: f32,
    pinch: Option<Pinch>,
    last: Option<Instant>,
    /// Strip of each tab. Unlisted tabs live on strip 0.
    rows: std::collections::HashMap<u64, usize>,
    /// The navigation cursor previews a card without waking a parked tab.
    cursor: Option<u64>,
    /// Hover changes the ring and the landing target, never the camera anchor
    /// or the active chat. Hit-test the actual projected cards, not row order.
    hover: Option<u64>,
    cards: Vec<(u64, Bounds<Pixels>)>,
    pan: Pan,
    settle: Option<Settle>,
    histories: Option<gpui::Task<()>>,
    cloud_histories: Option<gpui::Task<()>>,
}

/// Map geometry in canvas pixels.
#[derive(Debug, PartialEq)]
struct Track {
    top: f32,
    height: f32,
    title: Option<String>,
    panels: std::ops::Range<usize>,
}

#[derive(Debug, PartialEq)]
pub(super) struct Layout {
    /// (tab id, left, top, height) of each mini panel.
    pub panels: Vec<(u64, f32, f32, f32)>,
    tracks: Vec<Track>,
    /// (strip, left, top) of each strip's + tile.
    pub adds: Vec<(usize, f32, f32)>,
    pub panel: (f32, f32),
    pub size: (f32, f32),
}

impl Layout {
    fn index(&self, id: u64) -> Option<usize> {
        self.panels.iter().position(|p| p.0 == id)
    }

    fn phone_strip(&mut self, row: usize, top: f32, title: Option<String>, ids: impl Iterator<Item = u64>) {
        let start = self.panels.len();
        let mut x = PAD;
        for id in ids {
            if x > PAD { x += GAP; }
            self.panels.push((id, x, top, self.panel.1));
            x += self.panel.0;
        }
        if x > PAD { x += ADD_GAP; }
        self.tracks.push(Track { top, height: self.panel.1, title, panels: start..self.panels.len() });
        self.adds.push((row, x, top));
        self.size.0 = self.size.0.max(x + ADD_W + PAD);
    }

    /// Anchor the selected window while zoomed in. At Fit the entire layout
    /// is visible, so moving the selection must not move even a pixel.
    fn transform(&self, anchor: usize, screen: (f32, f32), view: View, p: f32) -> Transform {
        if p == 1. {
            return Transform {
                origin: (0., 0.),
                destination: (-view.offset.0, TOOLBAR - view.offset.1),
                scale: view.scale,
            };
        }
        let (_, x, y, h) = self.panels[anchor];
        let full = screen.1 + TOOLBAR;
        let scale = lerp(full / h, view.scale, p);
        let top = (TOOLBAR + y * view.scale - view.offset.1) * p;
        // Reserve room for the toolbar as soon as the chat has shrunk enough.
        let inset = (full - h * scale).clamp(0., TOOLBAR);
        Transform {
            origin: (x, y),
            destination: ((x * view.scale - view.offset.0) * p, top.max(inset)),
            scale,
        }
    }
}

struct Transform {
    origin: (f32, f32),
    destination: (f32, f32),
    scale: f32,
}

impl Transform {
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        (self.destination.0 + (x - self.origin.0) * self.scale,
         self.destination.1 + (y - self.origin.1) * self.scale)
    }

    /// Settle the ringed card (including a shorter stacked window) into the
    /// chat frame during the last part of the spread, before changing tabs.
    fn land(&mut self, (_, x, y, h): (u64, f32, f32, f32), full: f32, remaining: f32) {
        let (left, top) = self.at(x, y);
        self.origin = (x, y);
        self.destination = (left * remaining, top * remaining);
        self.scale = lerp(full / h, self.scale, remaining);
    }
}

#[derive(Default)]
struct Pan {
    /// Canvas point under the middle of the viewport. None follows the cursor.
    center: Option<(f32, f32)>,
    /// Screen-space movement since the previous paint, including coalesced events.
    delta: Point<Pixels>,
    zoom: Option<Zoom>,
    drag: Option<Drag>,
    mouse: Option<Point<Pixels>>,
}

struct Drag {
    before: Option<(f32, f32)>,
    before_hover: Option<u64>,
    last: Point<Pixels>,
}

impl Pan {
    fn shift(&mut self, delta: Point<Pixels>) -> bool {
        if delta == Point::default() || !f32::from(delta.x).is_finite() || !f32::from(delta.y).is_finite() {
            return false;
        }
        self.delta += delta;
        true
    }

    fn scroll(&mut self, event: &ScrollWheelEvent, input: Option<&PanInput>, hover: &mut Option<u64>) -> bool {
        let contact = input.and_then(PanInput::free_pan);
        let phase = match contact {
            Some((TouchPhase::Ended, _)) => TouchPhase::Ended,
            _ => event.touch_phase,
        };
        match phase {
            TouchPhase::Started => {
                self.drag = Some(Drag { before: self.center, before_hover: *hover, last: event.position });
            }
            TouchPhase::Cancelled => {
                let Some(drag) = self.drag.take() else { return false };
                // A second finger cancels GPUI's pan before starting a pinch.
                // Zoom from the spot we reached, not where the drag began.
                if matches!(contact, Some((TouchPhase::Started, _))) { return false; }
                self.center = drag.before;
                *hover = drag.before_hover;
                self.delta = Point::default();
                return true;
            }
            _ => {}
        }
        let delta = match contact {
            Some((_, at)) => {
                let Some(drag) = &mut self.drag else { return false };
                at - std::mem::replace(&mut drag.last, at)
            }
            None => event.delta.pixel_delta(px(20.)),
        };
        if phase == TouchPhase::Ended { self.drag = None; }
        self.shift(delta)
    }

    fn finish_mouse(&mut self) -> bool {
        self.mouse.take().is_some() && self.drag.take().is_some()
    }

    /// Keep the same point on the canvas under the moving midpoint. Use the
    /// actual (fit-limited) scales, so a parallel two-finger drag still works
    /// when the map cannot shrink any further.
    fn zoom(&mut self, layout: &Layout, anchor: usize, screen: (f32, f32), fit: View, motion: &Transform) {
        let Some(zoom) = self.zoom.take() else { return };
        let full_scale = (screen.1 + TOOLBAR) / layout.panels[anchor].3;
        let old_scale = (zoom.scale * full_scale).max(fit.scale);
        let mid = (screen.0 / 2., TOOLBAR + screen.1 / 2.);
        let (x, y) = self.center.unwrap_or_else(|| {
            let p = (full_scale - old_scale) / (full_scale - fit.scale);
            let origin = layout.transform(anchor, screen, fit, p).at(0., 0.);
            ((mid.0 - origin.0) / old_scale, (mid.1 - origin.1) / old_scale)
        });
        let focus = (
            x + (f32::from(zoom.from.x) - mid.0) / old_scale,
            y + (f32::from(zoom.from.y) - mid.1) / old_scale,
        );
        let next = (
            focus.0 - (f32::from(zoom.to.x) - mid.0) / motion.scale,
            focus.1 - (f32::from(zoom.to.y) - mid.1) / motion.scale,
        );
        // A squeeze all the way to Fit should still reveal every window.
        // Ease into it over the last quarter-scale, only while shrinking.
        // Continuing to drag at Fit is unconstrained by this centering.
        let room = (old_scale - fit.scale).min(fit.scale * 0.25);
        if motion.scale < old_scale && motion.scale < fit.scale + room {
            let t = (motion.scale - fit.scale).max(0.) / room;
            // Fit may be above the screen center to clear the floating controls.
            // Use its actual transform so a pinch and Show map land identically.
            let cx = (screen.0 / 2. + fit.offset.0) / fit.scale;
            let cy = (screen.1 / 2. + fit.offset.1) / fit.scale;
            self.center = Some((lerp(cx, next.0, t), lerp(cy, next.1, t)));
        } else {
            self.center = Some(next);
        }
    }

    fn apply(&mut self, motion: &mut Transform, screen: (f32, f32), size: (f32, f32), amount: f32) {
        let delta = std::mem::take(&mut self.delta);
        if self.center.is_none() && delta == Point::default() { return; }
        let mid = (screen.0 / 2., TOOLBAR + screen.1 / 2.);
        let origin = motion.at(0., 0.);
        let (x, y) = self.center.unwrap_or_else(|| (
            (mid.0 - origin.0) / motion.scale,
            (mid.1 - origin.1) / motion.scale,
        ));
        // Allow even an edge card to move to the middle, but never drag the
        // entire canvas away. Consume overshoot so reversals respond at once.
        let x = (x - f32::from(delta.x) / motion.scale).clamp(PAD, size.0 - PAD);
        let y = (y - f32::from(delta.y) / motion.scale).clamp(PAD, size.1 - PAD);
        self.center = Some((x, y));
        let at = motion.at(x, y);
        motion.destination.0 += (mid.0 - at.0) * amount;
        motion.destination.1 += (mid.1 - at.1) * amount;
    }
}

/// Lay strips out top to bottom, each a left-to-right run of panels in tab
/// order followed by its + tile.
pub(super) fn layout(order: &[u64], row_of: impl Fn(u64) -> usize, screen: (f32, f32)) -> Layout {
    // Every strip fits the screen height; panels keep the phone's shape.
    let fit_h = (screen.1 - PAD * 2. - ROW_GAP * (STRIPS as f32 - 1.)) / STRIPS as f32;
    let ph = (screen.1 * SCALE).min(fit_h).max(64.);
    let panel = (ph * screen.0 / (screen.1 + TOOLBAR), ph);
    let mut l = Layout { panels: vec![], tracks: vec![], adds: vec![], panel, size: (0., 0.) };
    for row in 0..STRIPS {
        let top = PAD + row as f32 * (panel.1 + ROW_GAP);
        let ids = order.iter().copied().filter(|&id| row_of(id).min(STRIPS - 1) == row);
        l.phone_strip(row, top, None, ids);
    }
    l.size.1 = PAD * 2. + STRIPS as f32 * panel.1 + (STRIPS as f32 - 1.) * ROW_GAP;
    l
}

struct WorkspaceCard<'a> {
    id: u64,
    anchor: &'a Tile,
    has_window: bool,
}

/// Navigation already orders positioned tabs by host, output, workspace,
/// column and row. Compact missing ordinals (non-Jcode windows) rather than
/// allocating up to 65,535 empty rows or columns. A stack shares a column's
/// full height, growing the workspace when needed to keep cards tappable.
fn workspace_layout(
    positioned: &[WorkspaceCard<'_>],
    other: &[u64],
    row_of: impl Fn(u64) -> usize,
    screen: (f32, f32),
) -> Layout {
    let aspect = screen.0 / (screen.1 + TOOLBAR);
    let ph = (screen.1 * SCALE).clamp(96., 172.);
    let panel = (ph * aspect, ph);
    let mut l = Layout { panels: vec![], tracks: vec![], adds: vec![], panel, size: (screen.0, 0.) };
    let mut top = PAD + 16.;
    for space in positioned.chunk_by(|a, b| a.anchor.workspace() == b.anchor.workspace()) {
        let start = l.panels.len();
        // Insertions between real stack members stay in the stack. Those
        // following its bottom member each occupy a new column in the gap.
        let columns = space.chunk_by(|a, b| a.anchor.position.column == b.anchor.position.column)
            .flat_map(|column| {
                let end = column.iter().rposition(|card| card.has_window).map_or(0, |i| i + 1);
                let (stack, extra) = column.split_at(end);
                std::iter::once(stack).filter(|s| !s.is_empty()).chain(extra.chunks(1))
            });
        let rows = columns.clone().map(|column| column.len()).max().unwrap_or(1);
        let height = panel.1.max(rows as f32 * (MIN_STACK_HEIGHT + GAP) - GAP);
        let title = space[0].anchor.workspace_title();
        // A stacked window is narrower, never squashed. Its header, text and
        // composer keep exactly the same proportions as a focused chat.
        let mut x = PAD;
        for column in columns {
            let h = (height + GAP) / column.len() as f32 - GAP;
            for (j, card) in column.iter().enumerate() {
                l.panels.push((card.id, x, top + j as f32 * (h + GAP), h));
            }
            x += h * aspect;
            l.size.0 = l.size.0.max(x + PAD);
            x += GAP;
        }
        l.tracks.push(Track { top, height, title: Some(title), panels: start..l.panels.len() });
        top += height + WORKSPACE_GAP;
    }
    // The trailing add tiles always create phone tabs, never desktop windows.
    for row in 0..STRIPS {
        let mut ids = other.iter().copied().filter(|&id| row_of(id) == row).peekable();
        if ids.peek().is_none() && (!other.is_empty() || row != 0) { continue; }
        let title = if row == 0 { "Other tabs".into() } else { format!("Other tabs · Strip {}", row + 1) };
        l.phone_strip(row, top, Some(title), ids);
        top += panel.1 + WORKSPACE_GAP;
    }
    l.size.1 = top - WORKSPACE_GAP + PAD;
    l
}

impl State {
    fn window_scale(&self) -> f32 {
        (1. - self.progress).max(self.fit_scale)
    }

    /// A gesture can arrive before the first map frame. Convert the desired
    /// size to camera progress here, once we know the actual layout limits.
    fn camera_progress(&mut self, fit_scale: f32) -> f32 {
        self.fit_scale = fit_scale;
        (self.progress / (1. - fit_scale)).min(1.)
    }

    pub(super) fn visible(&self) -> bool {
        self.open() || self.progress > 0. || self.pinch.is_some()
    }

    pub(super) fn open(&self) -> bool {
        self.target > 0.
    }

    pub(super) fn interactive(&self) -> bool {
        self.open() && self.pinch.is_none()
    }

    #[cfg(test)]
    pub(super) fn show_for_test(&mut self) {
        self.set_open(true);
        self.progress = 1.;
    }

    fn begin(&mut self) {
        if !self.visible() {
            self.cursor = None;
            self.hover = None;
            self.cards.clear();
            self.pan = Pan::default();
        }
    }

    fn card_at(&self, at: Point<Pixels>) -> Option<u64> {
        if at.y < px(TOOLBAR) { return None; }
        self.cards.iter().find(|(_, bounds)| bounds.contains(&at)).map(|(id, _)| *id)
    }

    /// Returns true when the gesture crosses the chat/map boundary. Do not
    /// switch tabs, refresh the catalog, or dismiss the keyboard until release.
    pub(super) fn pinch(&mut self, ev: &PinchEvent) -> bool {
        match ev.phase {
            TouchPhase::Started => {
                if !f32::from(ev.position.x).is_finite() || !f32::from(ev.position.y).is_finite() { return false; }
                self.begin();
                self.pan.drag = None;
                self.pan.mouse = None;
                self.settle = None;
                let before_hover = self.hover;
                if self.open() {
                    self.hover = self.card_at(ev.position).or(before_hover);
                }
                self.pinch = Some(Pinch {
                    spread: 1., start_scale: self.window_scale(), midpoint: ev.position, before: self.pan.center,
                    before_hover,
                });
                false
            }
            TouchPhase::Moved => {
                let scale = self.window_scale();
                let Some(pinch) = self.pinch.as_mut() else { return false };
                if !ev.delta.is_finite() || ev.delta <= -1.
                    || !f32::from(ev.position.x).is_finite() || !f32::from(ev.position.y).is_finite() { return false; }
                self.pan.zoom.get_or_insert(Zoom {
                    from: pinch.midpoint, to: ev.position, scale,
                }).to = ev.position;
                pinch.midpoint = ev.position;
                let before = self.progress >= MAP_START;
                pinch.spread = (pinch.spread * (1. + ev.delta)).clamp(0.001, 1000.);
                self.progress = pinch.progress(self.target == 0.);
                before != (self.progress >= MAP_START)
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                let Some(pinch) = self.pinch.take() else { return false };
                if ev.phase == TouchPhase::Cancelled {
                    self.pan.zoom = None;
                    self.pan.center = pinch.before;
                    self.hover = pinch.before_hover;
                }
                let target = if ev.phase == TouchPhase::Cancelled || (pinch.spread - 1.).abs() < 0.001 {
                    self.target
                } else if self.progress < MAP_START {
                    0.
                } else {
                    self.progress
                };
                self.settle_to(target);
                false
            }
        }
    }

    pub(super) fn row(&self, id: u64) -> usize {
        self.rows.get(&id).copied().unwrap_or(0)
    }

    pub(super) fn set_row(&mut self, id: u64, row: usize) {
        self.rows.insert(id, row.min(STRIPS - 1));
    }

    pub(super) fn set_open(&mut self, open: bool) {
        self.settle_to(if open { 1. } else { 0. });
    }

    fn settle_to(&mut self, target: f32) {
        if target > 0. {
            self.begin();
        } else {
            self.histories = None;
            self.cloud_histories = None;
        }
        self.target = target;
        self.pinch = None;
        self.last = Some(Instant::now());
        self.settle = (self.progress != target).then(|| Settle::new(1. - self.window_scale(), target));
    }

    fn tick(&mut self, reduce_motion: bool) -> bool {
        let now = Instant::now();
        let dt = self.last.replace(now).map_or(0., |last| now.duration_since(last).as_secs_f32());
        self.step(dt, reduce_motion)
    }

    fn step(&mut self, dt: f32, reduce_motion: bool) -> bool {
        if self.pinch.is_some() {
            return false;
        }
        if reduce_motion {
            self.progress = self.target;
        } else if self.progress != self.target && let Some(settle) = &mut self.settle {
            let goal = self.target.min(1. - self.fit_scale);
            self.progress = settle.advance(dt, goal);
            if self.progress == goal { self.progress = self.target; }
        }
        if self.progress == self.target { self.settle = None; }
        self.settle.is_some()
    }
}

/// Dev hook (JCODE_MOBILE_MAP): believable titles and transcripts for screenshots.
pub(super) fn fill_demo(s: &mut SessionState, i: usize) {
    const DEMO: [(&str, &str, &str); 6] = [
        ("Fix login redirect", "the oauth callback loops back to /login", "Found it: the state cookie is SameSite=Strict, so the redirect drops it. Switching to Lax."),
        ("Pinch session map", "make the map look like desktop strips", "Strips now fit the screen height and each has its own + tile."),
        ("Flaky CI on main", "why does streaming_tests fail sometimes", "It races with the other test binaries. Passes alone; adding a serial guard."),
        ("Release notes 1.8", "draft notes for the testflight build", "Drafted five bullets covering voice, the session map and offline drafts."),
        ("Bench edit loop", "run the edit-loop bench again", "Median check went from 2.9s to 1.4s after the cache fix."),
        ("Refactor theme", "move colors into one palette", "Moved 41 colors into Palette and removed the duplicates."),
    ];
    let (title, user, reply) = DEMO[i % DEMO.len()];
    s.session_title = Some(title.into());
    let entry = |id, role, text: &str| jcode_mobile_core::session::TranscriptEntry {
        id, role, text: text.into(), reasoning: String::new(), tool_calls: vec![], is_streaming: false, is_queued: false,
    };
    s.transcript = vec![entry(1, Role::User, user), entry(2, Role::Assistant, reply)];
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

impl MobileApp {
    /// Both entry paths take ownership from chat gestures. In particular, a
    /// cancelled horizontal pan must not change tabs on its eventual lift.
    fn prepare_session_map(&mut self, cx: &mut Context<Self>) -> bool {
        if self.screen != Screen::Chat || self.account.is_none() || self.drawer_open
            || self.model_picker || self.dir_picker || self.git_info.open || self.attach.menu {
            return false;
        }
        self.keep_current_tab();
        self.tab_menu = None;
        self.tab_hold = None;
        self.hold_fired = false;
        self.feel.g.cancel();
        self.swipe.touch_phase(TouchPhase::Cancelled);
        self.swipe.cancel(self.content_width(), Instant::now());
        self.cancel_drawer_pull(cx);
        true
    }

    fn entered_session_map(&mut self, cx: &mut Context<Self>) {
        self.blur_on_render = true;
        self.refresh_synced_sessions(cx);
        self.refresh_map_windows(cx);
        self.map.cloud_histories = self.load_map_cloud_histories(cx);
        haptics::play(Haptic::Light);
    }

    /// Discovery may add tabs just after entry. Finish the existing bounded
    /// batch before checking the new inventory so no tab gets two live GETs.
    pub(super) fn refresh_map_windows(&mut self, cx: &mut Context<Self>) {
        if !self.map.open() { return; }
        self.map.histories = match self.map.histories.take() {
            None => self.load_map_histories(cx),
            Some(previous) => Some(cx.spawn(async move |this, cx| {
                previous.await;
                if let Ok(Some(next)) = this.update(cx, |app, cx| app.load_map_histories(cx)) {
                    next.await;
                }
            })),
        };
    }

    /// Menu entry is available even when the only open tab is this chat.
    pub(super) fn show_session_map(&mut self, cx: &mut Context<Self>) {
        if self.map.open() || !self.prepare_session_map(cx) { return; }
        self.map.set_open(true);
        self.entered_session_map(cx);
        cx.notify();
    }

    pub(super) fn session_map_pinch(&mut self, ev: &PinchEvent, cx: &mut Context<Self>) {
        if ev.phase == TouchPhase::Started {
            if !self.prepare_session_map(cx) { return; }
        } else if self.map.pinch.is_none() {
            return;
        }
        let was_open = self.map.open();
        // The gesture is in window coordinates, the map in chat coordinates
        // (below the safe area, to the right of a docked tablet sidebar).
        let mut local = ev.clone();
        local.position -= self.feel.g.screen.origin;
        let crossed = self.map.pinch(&local);
        if crossed && (self.map.progress >= MAP_START || !was_open) {
            haptics::play(Haptic::Selection);
        }
        if ev.phase == TouchPhase::Ended && was_open && !self.map.open()
            && let Some(id) = self.map.hover.or(self.map.cursor)
            && self.tab_session(id).is_some()
        {
            self.focus_tab(id, cx);
        }
        if ev.phase == TouchPhase::Ended && self.map.open()
            && let Some(input) = cx.try_global::<PanInput>() {
            input.continue_map_pan();
        }
        if !was_open && self.map.open() {
            self.entered_session_map(cx);
        }
        cx.notify();
    }

    pub(super) fn tab_workspace(&self, id: u64) -> TabWorkspace<'_> {
        match self.workspace_anchor(id) {
            Some((_, tile)) => TabWorkspace::Computer(tile.workspace()),
            None => TabWorkspace::Phone(self.map.row(id)),
        }
    }

    fn map_layout(&self, screen: (f32, f32)) -> Layout {
        let mut positioned = Vec::new();
        let mut other = Vec::new();
        for &id in &self.tab_order {
            match self.workspace_anchor(id) {
                Some((source, anchor)) => positioned.push(WorkspaceCard { id, anchor, has_window: source == id }),
                None => other.push(id),
            }
        }
        if positioned.is_empty() {
            layout(&other, |id| self.map.row(id), screen)
        } else {
            workspace_layout(&positioned, &other, |id| self.map.row(id), screen)
        }
    }

    fn preview_map_session(&mut self, id: u64, cx: &mut Context<Self>) {
        if !self.map.interactive() { return; }
        self.map.cursor = Some(id);
        self.map.hover = None;
        self.map.pan = Pan::default();
        cx.notify();
    }

    pub(super) fn open_map_session(&mut self, id: u64, cx: &mut Context<Self>) {
        if !self.map.interactive() || self.tab_session(id).is_none() { return; }
        if id != self.active_tab {
            self.focus_tab(id, cx);
        } else {
            haptics::play(Haptic::Light);
        }
        self.map.set_open(false);
        cx.notify();
    }

    fn add_on_strip(&mut self, row: usize, cx: &mut Context<Self>) {
        if !self.map.interactive() || self.account.is_none() { return; }
        self.new_cloud_tab(super::Workspace::Discover, cx);
        self.map.set_row(self.active_tab, row);
        self.map.set_open(false);
        cx.notify();
    }

    /// Lay out the focused chat exactly once. Paint the other sessions at that
    /// same size behind an occluding, map-sized set of actual hit targets.
    pub(super) fn render_session_map(&mut self, body: AnyElement, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.map.visible() || self.screen != Screen::Chat { return body; }
        if self.map.tick(crate::system::reduce_motion()) {
            window.request_animation_frame();
        }
        if !self.map.visible() { return body; }
        let (full, top) = match self.device {
            Some((_, h)) => {
                let bezel = if std::env::var_os("JCODE_MOBILE_FRAMELESS").is_none() { 2. } else { 0. };
                (h - bezel, self.safe.top)
            }
            None => (f32::from(window.viewport_size().height), f32::from(window.window_insets().effective().top)),
        };
        let map_height = full - top - self.inset_anim.unwrap_or(self.safe.bottom);
        let screen = (self.content_width(), (map_height - TOOLBAR).max(1.));
        let l = self.map_layout(screen);
        let Some(active) = l.index(self.active_tab) else { return body };
        let index = self.map.cursor.and_then(|id| l.index(id)).unwrap_or(active);
        let anchor = if self.map.open() { index } else { active };
        let (inset_width, inset_height) = minimap::inset_size(&l, screen);
        // Only constrain the Fit destination. A user-controlled camera keeps
        // the full canvas, including during the first pinch out of a chat.
        let reserve = (inset_height.max(CONTROLS_HEIGHT) + minimap::EDGE).min(screen.1 * 0.32);
        let fit = View::fit(l.size, (screen.0, screen.1 - reserve));
        let p = self.map.camera_progress(l.panels[anchor].3 * fit.scale / (screen.1 + TOOLBAR));
        let mut motion = l.transform(anchor, screen, fit, p);
        self.map.pan.zoom(&l, anchor, screen, fit, &motion);
        let chrome = smooth((self.map.progress / MAP_START).min(1.));
        // Return smoothly to the chosen full-size chat on Done or a card tap.
        let amount = match &self.map.settle {
            Some(s) if !self.map.open() => smooth((self.map.progress / s.from).min(1.)),
            _ => chrome,
        };
        let panning = self.map.pan.delta != Point::default();
        let landing = self.map.open() && self.map.pinch.is_some() && chrome < 1.;
        self.map.pan.apply(&mut motion, screen, l.size, if landing { 1. } else { amount });
        // Freeze the choice while landing. The camera is now moving the
        // selected panel to the chat frame, not following the fingers.
        if landing {
            let target = self.map.hover.and_then(|id| l.index(id)).unwrap_or(index);
            motion.land(l.panels[target], map_height, chrome);
        }
        self.map.cards.clear();
        // Use the same projected rectangles for hover, drawing and activation.
        for &(id, x, y, height) in &l.panels {
            let (left, top) = motion.at(x, y);
            let h = height * motion.scale;
            let w = h * screen.0 / (screen.1 + TOOLBAR);
            if left + w <= 0. || left >= screen.0 || top + h <= 0. || top >= map_height { continue; }
            self.map.cards.push((id, Bounds::new(point(px(left), px(top)), size(px(w), px(h)))));
        }
        if panning && !landing {
            self.map.hover = self.map.card_at(point(px(screen.0 / 2.), px(TOOLBAR + screen.1 / 2.)));
        } else if !landing && let Some(pinch) = &self.map.pinch {
            self.map.hover = self.map.card_at(pinch.midpoint).or(self.map.hover);
        }
        let preview = self.map.hover.and_then(|id| l.index(id)).unwrap_or(index);
        let cursor = l.panels[preview].0;
        let mut focused_body = Some(body);
        let mut windows = div().relative().size_full().overflow_hidden().bg(t.background);
        let mut layer = div()
            .id("session-map")
            .debug_selector(|| "session-map".into())
            .role(gpui::Role::Dialog).aria_label("Workspace overview")
            .absolute().inset_0().overflow_hidden()
            .occlude()
            // Occlusion also blocks the screen's bubble listener. Keep taking
            // the pinch here after the first frame, including a cancelled lift.
            .capture_pinch(cx.listener(|this, ev, _, cx| {
                this.session_map_pinch(ev, cx);
                cx.stop_propagation();
            }))
            .on_scroll_wheel(cx.listener(|this, event, _, cx| {
                if this.map.interactive() && this.map.pan.scroll(event, cx.try_global::<PanInput>(), &mut this.map.hover) {
                    cx.notify();
                }
                cx.stop_propagation();
            }))
            // Plain mouse mode bypasses GPUI's touch recognizer. Leave small
            // movements to on_click, but never click a card that was dragged.
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                if this.map.interactive() {
                    this.map.pan.drag = None;
                    this.map.pan.mouse = Some(e.position);
                }
                cx.stop_propagation();
            }))
            .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, _, cx| {
                if !e.dragging() && this.map.interactive() {
                    let at = e.position - this.feel.g.screen.origin;
                    if at.y >= px(TOOLBAR) {
                        let hovered = this.map.card_at(at);
                        if this.map.hover != hovered {
                            this.map.hover = hovered;
                            cx.notify();
                        }
                    }
                }
                let pan = &mut this.map.pan;
                let Some(start) = pan.mouse else { return };
                if !e.dragging() { pan.finish_mouse(); return; }
                if pan.drag.is_none() && (e.position - start).magnitude() <= 5. { return; }
                let drag = pan.drag.get_or_insert(Drag { before: pan.center, before_hover: this.map.hover, last: start });
                let delta = e.position - std::mem::replace(&mut drag.last, e.position);
                if pan.shift(delta) { cx.notify(); }
                cx.stop_propagation();
            }))
            .capture_any_mouse_up(cx.listener(|this, e: &gpui::MouseUpEvent, _, cx| {
                if e.button == MouseButton::Left && this.map.pan.finish_mouse() {
                    cx.stop_propagation();
                }
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| {
                this.map.pan.finish_mouse();
            }));
        // Bounds and opacity change every frame. Stretch only the straight
        // parts of the ink, and fade the element rather than its texture.
        for (row, track) in l.tracks.iter().enumerate() {
            let (x, y) = motion.at(PAD - 8., track.top - 8.);
            let h = (track.height + 16.) * motion.scale;
            if y + h < 0. || y - 18. > map_height { continue; }
            layer = layer.child(div().absolute().left(px(x)).top(px(y))
                .w(px((l.size.0 - 2. * PAD + 16.) * motion.scale)).h(px(h))
                .opacity(chrome * 0.45).child(map_frame(14., t.text_muted, false)));
            let heading = match &track.title {
                Some(title) if WORKSPACE_GAP * motion.scale >= 19. => label(title.clone(), t.text_secondary, 11.)
                    .debug_selector(move || format!("map-workspace-{row}"))
                    .absolute().left(px(PAD)).top(px(y - 17.))
                    .w(px((screen.0 - PAD * 2.).max(0.))).truncate(),
                Some(_) => continue, // Tiny Fit view: each tab still identifies its workspace.
                None => label(format!("{}", row + 1), t.text_muted, 10.)
                    .absolute().left(px((x - 14.).max(2.))).top(px(y + 4.)),
            };
            layer = layer.child(heading.opacity(chrome));
        }
        for i in 0..self.map.cards.len() {
            let (id, bounds) = self.map.cards[i];
            let focused = id == self.active_tab;
            let content = if focused {
                focused_body.take().expect("the active tab has one window")
            } else {
                let Some(preview) = self.render_panel_preview(id, t, window, cx) else { continue };
                div().size_full().flex().flex_col()
                    .child(self.render_header(id, t, window, cx))
                    .child(div().flex_1().min_h_0().overflow_hidden().child(preview))
                    .into_any_element()
            };
            windows = windows.child(crate::session_scene::panel(content, bounds, t.background)
                .id(("map-window", id)).debug_selector(move || format!("map-window-{id}")));

            let Some(session) = self.tab_session(id) else { continue };
            let title = session.session_title.as_deref().unwrap_or("New session");
            let location = match self.workspace_anchor(id) {
                Some((source, tile)) if source == id => tile.description(),
                Some((_, tile)) => format!("phone tab in {}", tile.workspace_title()),
                None => format!("strip {}", self.map.row(id) + 1),
            };
            let state = match &session.phase {
                ConnectionPhase::Connected if self.computer_session(id).is_some_and(|row| !row.can_message()) => "Synced",
                ConnectionPhase::Connected if session.is_processing => "Working",
                ConnectionPhase::Connected => "Idle",
                ConnectionPhase::Failed { .. } => "Failed",
                ConnectionPhase::Disconnected => "Offline",
                ConnectionPhase::Sleeping => "Paused",
                _ => "Connecting",
            };
            let selected = id == cursor;
            let radius = (5. * p).min(f32::from(bounds.size.width) / 5.);
            let ring = ring_color(t);
            let stroke = if selected { ring } else { t.text_muted.opacity(0.55) };
            layer = layer.child(div()
                .id(("map-card", id))
                .debug_selector(move || format!("map-card-{id}"))
                .a11y_button(format!("Open {title}, {location}, {state}"))
                .aria_selected(focused)
                .absolute().left(bounds.origin.x).top(bounds.origin.y).w(bounds.size.width).h(bounds.size.height)
                .opacity(chrome)
                .child(map_frame(radius, stroke, selected))
                .when(selected, |card| {
                    card.child(div().debug_selector(move || format!("map-ring-{id}"))
                        .absolute().inset(px(-3.))
                        .child(map_frame(radius + 3., ring, true)))
                })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.open_map_session(id, cx))));
        }
        for gap in l.gaps(&motion, screen) {
            layer = layer.child(self.render_map_gap(gap, chrome, t, cx));
        }
        for &(row, x, y) in &l.adds {
            let (x, y) = motion.at(x, y);
            let (w, h) = (ADD_W * motion.scale, l.panel.1 * motion.scale);
            if x + w <= 0. || x >= screen.0 || y + h <= 0. || y >= map_height { continue; }
            let radius = (w * 0.2).min(10.);
            layer = layer.child(div()
                .id(("map-add", row))
                .debug_selector(move || format!("map-add-{row}"))
                .a11y_button(format!("New session on strip {}", row + 1))
                .absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h))
                .opacity(chrome).overflow_hidden().rounded(px(radius))
                .child(map_frame(radius, t.text_muted, false))
                .flex().items_center().justify_center().cursor_pointer()
                .child(label("+", t.text_muted, 20.))
                .on_click(cx.listener(move |this, _, _, cx| this.add_on_strip(row, cx))));
        }
        let tabs = self.render_session_tabs(self.active_tab, true, t, window, cx)
            .debug_selector(|| "map-tabs".into())
            .absolute().top_0().left_0().right_0().occlude();
        windows.child(layer
            .child(minimap::render(&l, &motion, screen, cursor, self.active_tab, chrome, t))
            .child(self.render_map_controls(&l, preview, inset_width, t, cx).opacity(chrome))
            .child(tabs.opacity(chrome)))
            .into_any_element()
    }

    /// A full-size tap path to every card, even when the fitted desktop is
    /// tiny. Arrows preview without switching tabs. Open commits and Done returns to chat.
    fn render_map_controls(&self, l: &Layout, index: usize, inset_width: f32, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let n = l.panels.len();
        let id = l.panels[index].0;
        let title = self.tab_session(id).and_then(|s| s.session_title.as_deref()).unwrap_or("New session");
        let mut caption = format!("{} of {n}", index + 1);
        let mut action = format!("Open {title}, session {caption}");
        if let Some((source, tile)) = self.workspace_anchor(id) {
            caption.push_str(&format!(" · {}", tile.caption()));
            if source == id {
                action.push_str(&format!(", {}", tile.description()));
            } else {
                action.push_str(&format!(", phone tab in {}", tile.workspace_title()));
            }
        }
        let arrow = |key: &'static str, name, glyph, target| {
            div().id(key).debug_selector(move || key.to_string()).a11y_button(name)
                .flex_none().size(px(44.)).flex().items_center().justify_center().cursor_pointer()
                .child(label(glyph, t.accent, 24.))
                .on_click(cx.listener(move |this, _, _, cx| this.preview_map_session(target, cx)))
        };
        // Keep the camera controls away from the tab strip and the inset.
        // When text is large, use the position rather than clipping a title.
        let edge = minimap::EDGE;
        let available = (self.content_width() - inset_width - edge * 3.).min(344.);
        let arrows = n > 1 && available >= 186.;
        let compact = available < 246. || crate::system::fs(13.) > px(16.);
        let mut bar = div().occlude().absolute().left(px(edge)).bottom(px(edge))
            .debug_selector(|| "map-controls".into())
            .w(px(available.max(98.))).h(px(CONTROLS_HEIGHT)).rounded(px(14.))
            .bg(t.raised).border_1().border_color(t.border_focus.opacity(0.55))
            .flex().items_center();
        if arrows {
            bar = bar.child(arrow("map-prev", "Previous session", "‹", l.panels[(index + n - 1) % n].0));
        }
        bar = bar.child(div().id("map-open").debug_selector(|| "map-open".into())
            .a11y_button(action)
            .flex_1().min_w_0().h(px(44.)).px(px(6.)).rounded(px(10.)).bg(t.surface)
            .flex().flex_col().justify_center().overflow_hidden().cursor_pointer()
            .when(!compact, |d| d
                .child(label(title.to_owned(), t.text_strong, 13.).truncate())
                .child(label(caption, t.text_secondary, 10.).truncate()))
            .when(compact, |d| d.items_center().child(
                label(format!("{}/{n}", index + 1), t.text_strong, 12.)
                    .text_size(px(14.)).truncate()))
            .on_click(cx.listener(move |this, _, _, cx| this.open_map_session(id, cx))));
        if arrows {
            bar = bar.child(arrow("map-next", "Next session", "›", l.panels[(index + 1) % n].0));
        }
        bar.child(div().id("map-done").debug_selector(|| "map-done".into())
            .a11y_button("Close overview and return to current session")
            .flex_none().w(px(54.)).h(px(44.)).flex().items_center().justify_center().cursor_pointer()
            .child(label("Done", t.accent, 14.).text_size(crate::system::fs(14.).min(px(18.))))
            .on_click(cx.listener(|this, _, _, cx| this.open_map_session(this.active_tab, cx))))
    }
}

#[cfg(test)]
#[path = "session_map_tests.rs"]
mod session_map_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Modifiers;

    fn ev(phase: TouchPhase, delta: f32) -> PinchEvent {
        PinchEvent { position: Default::default(), delta, modifiers: Modifiers::default(), phase }
    }

    #[test]
    fn pinch_out_commits_to_map_and_pinch_in_returns() {
        let mut s = State { fit_scale: 0.2, ..State::default() };
        s.pinch(&ev(TouchPhase::Started, 0.));
        for _ in 0..10 {
            s.pinch(&ev(TouchPhase::Moved, -0.05));
        }
        let held = s.progress;
        assert!((s.window_scale() - 0.95_f32.powi(10)).abs() < 1e-5);
        s.pinch(&ev(TouchPhase::Ended, 0.));
        assert!(s.open() && !s.step(1., false));
        assert_eq!(s.progress, held);
        s.pinch(&ev(TouchPhase::Started, 0.));
        s.pinch(&ev(TouchPhase::Moved, 0.2));
        assert!(s.progress < held && s.progress > MAP_START);
        s.pinch(&ev(TouchPhase::Moved, 0.4));
        s.pinch(&ev(TouchPhase::Ended, 0.));
        assert!(!s.open());
    }

    #[test]
    fn pinch_scale_survives_late_layout_and_new_sessions() {
        let mut s = State::default();
        s.pinch(&ev(TouchPhase::Started, 0.));
        assert!(!s.pinch(&ev(TouchPhase::Moved, -0.04)));
        assert!(s.pinch(&ev(TouchPhase::Moved, -0.25)));
        assert!(!s.pinch(&ev(TouchPhase::Moved, -0.5)));
        s.pinch(&ev(TouchPhase::Ended, 0.));
        // The first frame might be delayed. More windows can also arrive
        // from the session catalog after entry and change the Fit limit.
        for fit in [0.18, 0.06, 0.14] {
            let p = s.camera_progress(fit);
            assert!((lerp(1., fit, p) - 0.36).abs() < 1e-5);
        }
        s.pinch(&ev(TouchPhase::Started, 0.));
        assert!(s.pinch(&ev(TouchPhase::Moved, 2.)));
        assert!(s.pinch(&ev(TouchPhase::Moved, -0.5)));
        s.pinch(&ev(TouchPhase::Cancelled, 0.));
        assert!(!s.step(1., false));
        assert!((s.window_scale() - 0.36).abs() < 1e-5);
    }

    #[test]
    fn fit_is_a_limit_not_a_toggle_and_spreading_can_leave_it() {
        let mut s = State { fit_scale: 0.15, ..State::default() };
        s.show_for_test();
        s.pinch(&ev(TouchPhase::Started, 0.));
        s.pinch(&ev(TouchPhase::Moved, -0.5));
        s.pinch(&ev(TouchPhase::Ended, 0.));
        assert_eq!(s.window_scale(), s.fit_scale);
        s.pinch(&ev(TouchPhase::Started, 0.));
        for delta in [f32::NAN, f32::INFINITY, -1., -2., 1.] {
            s.pinch(&ev(TouchPhase::Moved, delta));
        }
        s.pinch(&ev(TouchPhase::Ended, 0.));
        assert!(!s.step(1., true));
        assert!((s.window_scale() - 0.3).abs() < 1e-5);
    }

    #[test]
    fn small_pinch_springs_back() {
        let mut s = State::default();
        s.pinch(&ev(TouchPhase::Started, 0.));
        s.pinch(&ev(TouchPhase::Moved, -0.05));
        s.pinch(&ev(TouchPhase::Ended, 0.));
        assert!(!s.open());
    }

    #[test]
    fn strips_hold_their_sessions_with_an_add_tile_each() {
        let rows = std::collections::HashMap::from([(1u64, 0usize), (2, 2), (3, 0)]);
        let l = layout(&[1, 2, 3], |id| rows[&id], (390., 844.));
        assert_eq!(l.adds.len(), STRIPS);
        let at = |id| l.panels.iter().find(|p| p.0 == id).map(|p| (p.1, p.2)).unwrap();
        let ((x1, y1), (x3, y3), (_, y2)) = (at(1), at(3), at(2));
        assert_eq!(y1, y3, "same strip, same row");
        assert!(x3 > x1, "tab order runs left to right");
        assert!(y2 > y1, "strip 3 sits below strip 1");
        assert_eq!(l.adds[1].1, PAD, "empty strip shows only its +");
        assert!(l.adds[0].1 > x3);
    }

    #[test]
    fn fitted_cards_keep_chat_proportions_throughout_the_transition() {
        let screen = (390., 760.);
        let layout = layout(&[1, 2, 3, 4, 5, 6], |_| 0, screen);
        let fit = View::fit(layout.size, screen);
        let (_, x, y, h) = layout.panels[4];
        for step in 0..=20 {
            let t = step as f32 / 20.;
            let motion = layout.transform(4, screen, fit, t);
            let (left, top) = motion.at(x, y);
            let (w, h) = (layout.panel.0 * motion.scale, h * motion.scale);
            assert!((w / h - screen.0 / (screen.1 + TOOLBAR)).abs() < 0.0001);
            assert!(left >= 0. && top >= 0. && left + w <= screen.0 + 0.01 && top + h <= screen.1 + TOOLBAR + 0.01);
            if step == 0 {
                assert_eq!((left, top), (0., 0.));
                assert!((w - screen.0).abs() < 0.01 && (h - screen.1 - TOOLBAR).abs() < 0.01);
            }
        }
    }
}
