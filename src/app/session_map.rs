//! Zoom between chat and all open sessions. The overview fits the whole
//! desktop, including stacks and phone-only strips. A drag or the navigation
//! controls bring crowded maps up to full detail without activating a tab.
use super::{ConnectionPhase, MobileApp, Screen, label};
use super::a11y::A11yExt as _;
use super::niri_layout::Tile;
use crate::haptics::{self, Haptic};
use crate::theme::Theme;
use gpui::{AnyElement, Context, Hsla, PinchEvent, SharedString, TouchPhase, Window, div, prelude::*, px};
use jcode_mobile_core::session::{Role, SessionState};
use std::time::Instant;

/// Map progress past which a released pinch settles on the map.
const COMMIT: f32 = 0.35;
/// Fingers closing to this fraction of their start spread reach the full map.
const FULL_PINCH: f32 = 0.55;
/// Strips, as on desktop.
pub(super) const STRIPS: usize = 4;
/// Mini panel size relative to the screen.
const SCALE: f32 = 0.2;
const GAP: f32 = 8.;
const ROW_GAP: f32 = 22.;
/// Canvas margin; also room for each strip's label.
const PAD: f32 = 24.;
const ADD_W: f32 = 44.;
const WORKSPACE_GAP: f32 = 44.;
const MIN_STACK_HEIGHT: f32 = 62.;
const TOOLBAR: f32 = 52.;

struct Pinch {
    /// GPUI reports a relative change since the previous sample.
    scale: f32,
    start: f32,
}

impl Pinch {
    fn travel(&self) -> f32 {
        // Both spreading and closing the fingers work from chat. Measure
        // displacement, not distance travelled, so a reversal disarms it.
        ((self.scale - 1.).abs() / (1. - FULL_PINCH)).min(1.)
    }
}

/// Screen pixels. Interpolating both the scale and the offset keeps each
/// panel on a straight path when moving between Fit and a chosen session.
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
    /// 0 = inside a session, 1 = full map.
    pub(super) progress: f32,
    /// Never changes mid-gesture. A cancellation restores this destination.
    target: bool,
    pinch: Option<Pinch>,
    last: Option<Instant>,
    /// Strip of each tab. Unlisted tabs live on strip 0.
    rows: std::collections::HashMap<u64, usize>,
    /// The navigation cursor previews a card without waking a parked tab.
    cursor: Option<u64>,
    detail: bool,
    /// Desired top-left corner at native size and the current animated view.
    camera: (f32, f32),
    view: Option<View>,
}

/// Map geometry in canvas pixels.
#[derive(Debug, PartialEq)]
struct Track {
    top: f32,
    height: f32,
    title: Option<String>,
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

    /// One shared transform for the whole scene. At zero the active card
    /// exactly covers the chat, even when it's one cell of a tall stack.
    fn transform(&self, active: usize, screen: (f32, f32), view: View, p: f32) -> Transform {
        let (_, x, y, h) = self.panels[active];
        Transform {
            origin: (x, y),
            destination: ((x * view.scale - view.offset.0) * p, (TOOLBAR + y * view.scale - view.offset.1) * p),
            sx: lerp(screen.0 / self.panel.0, view.scale, p),
            sy: lerp((screen.1 + TOOLBAR) / h, view.scale, p),
        }
    }
}

struct Transform {
    origin: (f32, f32),
    destination: (f32, f32),
    sx: f32,
    sy: f32,
}

impl Transform {
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        (self.destination.0 + (x - self.origin.0) * self.sx,
         self.destination.1 + (y - self.origin.1) * self.sy)
    }
}

/// Lay strips out top to bottom, each a left-to-right run of panels in tab
/// order followed by its + tile.
pub(super) fn layout(order: &[u64], row_of: impl Fn(u64) -> usize, screen: (f32, f32)) -> Layout {
    // Every strip fits the screen height; panels keep the phone's shape.
    let fit_h = (screen.1 - PAD * 2. - ROW_GAP * (STRIPS as f32 - 1.)) / STRIPS as f32;
    let ph = (screen.1 * SCALE).min(fit_h).max(64.);
    let panel = ((ph * screen.0 / screen.1).clamp(88., 168.), ph);
    let mut l = Layout { panels: vec![], tracks: vec![], adds: vec![], panel, size: (0., 0.) };
    for row in 0..STRIPS {
        let top = PAD + row as f32 * (panel.1 + ROW_GAP);
        l.tracks.push(Track { top, height: panel.1, title: None });
        let mut x = PAD;
        for &id in order.iter().filter(|id| row_of(**id).min(STRIPS - 1) == row) {
            l.panels.push((id, x, top, panel.1));
            x += panel.0 + GAP;
        }
        l.adds.push((row, x, top));
        l.size.0 = l.size.0.max(x + ADD_W + PAD);
    }
    l.size.1 = PAD * 2. + STRIPS as f32 * panel.1 + (STRIPS as f32 - 1.) * ROW_GAP;
    l
}

/// Navigation already orders positioned tabs by host, output, workspace,
/// column and row. Compact missing ordinals (non-Jcode windows) rather than
/// allocating up to 65,535 empty rows or columns. A stack shares a column's
/// full height, growing the workspace when needed to keep cards tappable.
fn workspace_layout(
    positioned: &[(u64, &Tile)],
    other: &[u64],
    row_of: impl Fn(u64) -> usize,
    screen: (f32, f32),
) -> Layout {
    let panel = ((screen.0 - 2. * PAD - 2. * GAP).clamp(264., 420.) / 3., (screen.1 * SCALE).clamp(96., 172.));
    let mut l = Layout { panels: vec![], tracks: vec![], adds: vec![], panel, size: (screen.0, 0.) };
    let mut top = PAD + 16.;
    for space in positioned.chunk_by(|a, b| a.1.workspace() == b.1.workspace()) {
        let columns = space.chunk_by(|a, b| a.1.position.column == b.1.position.column);
        let rows = columns.clone().map(|column| column.len()).max().unwrap_or(1);
        let height = panel.1.max(rows as f32 * (MIN_STACK_HEIGHT + GAP) - GAP);
        let title = space[0].1.workspace_title();
        l.tracks.push(Track { top, height, title: Some(title) });
        for (i, column) in columns.enumerate() {
            let x = PAD + i as f32 * (panel.0 + GAP);
            let h = (height + GAP) / column.len() as f32 - GAP;
            for (j, &(id, _)) in column.iter().enumerate() {
                l.panels.push((id, x, top + j as f32 * (h + GAP), h));
            }
            l.size.0 = l.size.0.max(x + panel.0 + PAD);
        }
        top += height + WORKSPACE_GAP;
    }
    // A phone-created session is not a window on the computer. Keep the +
    // controls on phone strips rather than advertising remote window creation.
    for row in 0..STRIPS {
        let mut x = PAD;
        for &id in other.iter().filter(|&&id| row_of(id) == row) {
            l.panels.push((id, x, top, panel.1));
            x += panel.0 + GAP;
        }
        if x == PAD && (!other.is_empty() || row != 0) { continue; }
        let title = if row == 0 { "Other tabs".into() } else { format!("Other tabs · Strip {}", row + 1) };
        l.tracks.push(Track { top, height: panel.1, title: Some(title) });
        l.adds.push((row, x, top));
        l.size.0 = l.size.0.max(x + ADD_W + PAD);
        top += panel.1 + WORKSPACE_GAP;
    }
    l.size.1 = top - WORKSPACE_GAP + PAD;
    l
}

/// Keep the camera inside the canvas (centered when the canvas is smaller).
fn clamp_camera(c: (f32, f32), size: (f32, f32), screen: (f32, f32)) -> (f32, f32) {
    let axis = |c: f32, size: f32, screen: f32| if size <= screen { (size - screen) / 2. } else { c.clamp(0., size - screen) };
    (axis(c.0, size.0, screen.0), axis(c.1, size.1, screen.1))
}

impl State {
    pub(super) fn visible(&self) -> bool {
        self.target || self.progress > 0. || self.pinch.is_some()
    }

    pub(super) fn open(&self) -> bool {
        self.target
    }

    fn interactive(&self) -> bool {
        self.open() && self.pinch.is_none()
    }

    #[cfg(test)]
    pub(super) fn show_for_test(&mut self) {
        self.set_open(true);
        self.progress = 1.;
    }

    /// Reset the lens on a fresh visit, not when reversing a transition.
    fn begin(&mut self) {
        if !self.visible() {
            self.cursor = None;
            self.detail = false;
            self.view = None;
        }
    }

    /// Returns true when the gesture crosses the commitment threshold. Do not
    /// switch tabs, refresh the catalog, or dismiss the keyboard until release.
    pub(super) fn pinch(&mut self, ev: &PinchEvent) -> bool {
        match ev.phase {
            TouchPhase::Started => {
                self.begin();
                self.pinch = Some(Pinch { scale: 1., start: self.progress });
                false
            }
            TouchPhase::Moved => {
                let Some(pinch) = self.pinch.as_mut() else { return false };
                if !ev.delta.is_finite() { return false; }
                let before = pinch.travel() >= COMMIT;
                pinch.scale = (pinch.scale * (1. + ev.delta)).clamp(0.01, 100.);
                let travel = pinch.travel();
                self.progress = lerp(pinch.start, if self.target { 0. } else { 1. }, travel);
                before != (travel >= COMMIT)
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                let Some(pinch) = self.pinch.take() else { return false };
                let commit = ev.phase == TouchPhase::Ended && pinch.travel() >= COMMIT;
                self.set_open(if commit { !self.target } else { self.target });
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

    fn center_on(&mut self, id: u64, layout: &Layout, screen: (f32, f32)) {
        let Some(i) = layout.index(id) else { return };
        let (_, x, y, h) = layout.panels[i];
        let c = (x + (layout.panel.0 - screen.0) / 2., y + (h - screen.1) / 2.);
        self.camera = clamp_camera(c, layout.size, screen);
        self.detail = true;
        self.cursor = Some(id);
        self.last = Some(Instant::now());
    }

    fn pan(&mut self, dx: f32, dy: f32, size: (f32, f32), screen: (f32, f32)) {
        self.camera = clamp_camera((self.camera.0 - dx, self.camera.1 - dy), size, screen);
        // Follow the finger directly once the zoom to detail has completed.
        if self.view.is_some_and(|v| v.scale == 1.) {
            self.view = None;
        }
    }

    pub(super) fn set_open(&mut self, open: bool) {
        if open { self.begin(); }
        self.target = open;
        self.pinch = None;
        self.last = Some(Instant::now());
    }

    /// Exponential in time, with subpixel termination. The general gesture
    /// helper snaps within *half a pixel*, far too early for a 0..1 fraction.
    fn tick(&mut self, goal: View, reduce_motion: bool) -> bool {
        let now = Instant::now();
        let dt = self.last.replace(now).map_or(0.016, |last| now.duration_since(last).as_secs_f32().min(0.05));
        self.step(goal, dt, reduce_motion)
    }

    fn step(&mut self, goal: View, dt: f32, reduce_motion: bool) -> bool {
        let blend = 1. - (-18. * dt).exp();
        let ease = |start: f32, end: f32, epsilon: f32| {
            let value = lerp(start, end, blend);
            if reduce_motion || (value - end).abs() < epsilon { end } else { value }
        };
        let target = if self.target { 1. } else { 0. };
        if self.pinch.is_none() || reduce_motion {
            self.progress = ease(self.progress, target, 0.001);
        }
        let old = self.view.unwrap_or(goal);
        let view = View {
            scale: ease(old.scale, goal.scale, 0.0001),
            offset: (ease(old.offset.0, goal.offset.0, 0.1), ease(old.offset.1, goal.offset.1, 0.1)),
        };
        self.view = Some(view);
        view != goal || (self.pinch.is_none() && self.progress != target)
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

fn status(session: &SessionState, history_only: bool, t: &Theme) -> (Hsla, &'static str) {
    match &session.phase {
        ConnectionPhase::Connected if history_only => (t.text_muted, "Synced"),
        ConnectionPhase::Connected if session.is_processing => (t.accent, "Working"),
        ConnectionPhase::Connected => (t.ok, "Idle"),
        ConnectionPhase::Failed { .. } => (t.error, "Failed"),
        ConnectionPhase::Disconnected => (t.text_muted, "Offline"),
        ConnectionPhase::Sleeping => (t.text_muted, "Paused"),
        _ => (t.warning, "Connecting"),
    }
}

/// Newest few transcript lines, as a miniature of the conversation.
fn snippet(session: &SessionState) -> Vec<(bool, String)> {
    session
        .transcript
        .iter()
        .rev()
        .filter(|e| !e.text.trim().is_empty() && e.role != Role::System)
        .take(3)
        .map(|e| {
            // Bound work even if a streaming answer contains a giant log.
            let text: String = e.text.split_whitespace()
                .flat_map(|word| word.chars().chain(std::iter::once(' ')))
                .take(160).collect();
            (e.role == Role::User, text)
        })
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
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
        haptics::play(Haptic::Light);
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
        if self.map.pinch(ev) {
            haptics::play(Haptic::Selection);
        }
        if !was_open && self.map.open() {
            self.entered_session_map(cx);
        }
        cx.notify();
    }

    fn map_screen(&self) -> (f32, f32) {
        (self.content_width(), (self.map_height - TOOLBAR).max(1.))
    }

    fn map_layout(&self, screen: (f32, f32)) -> Layout {
        let mut positioned = Vec::new();
        let mut other = Vec::new();
        for &id in &self.tab_order {
            match self.laptop_tile(id) {
                Some(tile) => positioned.push((id, tile)),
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
        let screen = self.map_screen();
        self.map.center_on(id, &self.map_layout(screen), screen);
        cx.notify();
    }

    fn zoom_into(&mut self, id: u64, cx: &mut Context<Self>) {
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
        if !self.map.interactive() { return; }
        self.new_tab(cx);
        self.map.set_row(self.active_tab, row);
        self.map.set_open(false);
        cx.notify();
    }

    /// The map layer drawn over the chat body, or None when fully zoomed in.
    pub(super) fn render_session_map(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.map.visible() || self.screen != Screen::Chat { return None; }
        let (full, top) = match self.device {
            Some((_, h)) => (h, self.safe.top),
            None => (f32::from(window.viewport_size().height), f32::from(window.window_insets().effective().top)),
        };
        self.map_height = full - top - self.inset_anim.unwrap_or(self.safe.bottom);
        let screen = self.map_screen();
        let l = self.map_layout(screen);
        let active = l.index(self.active_tab)?;
        let index = self.map.cursor.and_then(|id| l.index(id)).unwrap_or(active);
        let cursor = l.panels[index].0;
        let fit = View::fit(l.size, screen);
        self.map.camera = clamp_camera(self.map.camera, l.size, screen);
        let goal = if self.map.detail { View { scale: 1., offset: self.map.camera } } else { fit };
        if self.map.tick(goal, crate::system::reduce_motion()) {
            window.request_animation_frame();
        }
        if !self.map.visible() { return None; }
        if !cfg!(test) && std::env::var_os("JCODE_MOBILE_MAP").is_some() {
            let ids = self.tab_order.clone();
            for (i, id) in ids.into_iter().enumerate() {
                let s = if id == self.active_tab { Some(&mut self.session) } else { self.parked.iter_mut().find(|p| p.id == id).map(|p| &mut p.session) };
                if let Some(s) = s.filter(|s| s.transcript.is_empty()) {
                    fill_demo(s, i);
                }
            }
        }
        let p = self.map.progress;
        let view = self.map.view.unwrap_or(goal);
        let motion = l.transform(active, screen, view, p);
        let pw = l.panel.0 * motion.sx;
        let mut layer = div()
            .id("session-map")
            .debug_selector(|| "session-map".into())
            .role(gpui::Role::Dialog).aria_label("Workspace overview")
            .absolute().inset_0().overflow_hidden()
            .bg(t.background.opacity(p))
            .occlude()
            // Occlusion also blocks the screen's bubble listener. Keep taking
            // the pinch here after the first frame, including a cancelled lift.
            .capture_pinch(cx.listener(|this, ev, _, cx| {
                this.session_map_pinch(ev, cx);
                cx.stop_propagation();
            }))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // GPUI delivers one-finger pans and trackpad scrolling here.
            .on_scroll_wheel(cx.listener(move |this, ev: &gpui::ScrollWheelEvent, window, cx| {
                cx.stop_propagation();
                if !this.map.interactive() || fit.scale == 1. || ev.touch_phase == TouchPhase::Cancelled { return; }
                let d = ev.delta.pixel_delta(window.line_height());
                if d.x == px(0.) && d.y == px(0.) { return; }
                if !this.map.detail {
                    this.preview_map_session(cursor, cx);
                }
                this.map.pan(f32::from(d.x), f32::from(d.y), l.size, screen);
                cx.notify();
            }));
        // These bounds change every frame. Native strokes avoid rasterizing
        // and caching a separate full-screen ink texture at every zoom level.
        for (row, track) in l.tracks.iter().enumerate() {
            let (x, y) = motion.at(PAD - 8., track.top - 8.);
            let h = (track.height + 16.) * motion.sy;
            if y + h < 0. || y - 18. > self.map_height { continue; }
            layer = layer.child(div().absolute().left(px(x)).top(px(y))
                .w(px((l.size.0 - 2. * PAD + 16.) * motion.sx)).h(px(h))
                .rounded(px(14.)).border_1().border_color(t.text_muted.opacity(p * 0.45)));
            let heading = match &track.title {
                Some(title) if WORKSPACE_GAP * motion.sy >= 19. => label(title.clone(), t.text_secondary, 11.)
                    .debug_selector(move || format!("map-workspace-{row}"))
                    .absolute().left(px(PAD)).top(px(y - 17.))
                    .w(px((screen.0 - PAD * 2.).max(0.))).truncate(),
                Some(_) => continue, // Tiny Fit view: the toolbar still identifies the workspace.
                None => label(format!("{}", row + 1), t.text_muted, 10.)
                    .absolute().left(px((x - 14.).max(2.))).top(px(y + 4.)),
            };
            layer = layer.child(heading.opacity(p));
        }
        for (ordinal, &(id, x, y, height)) in l.panels.iter().enumerate() {
            let (left, top) = motion.at(x, y);
            let (w, h) = (pw, height * motion.sy);
            if left + w <= 0. || left >= screen.0 || top + h <= 0. || top >= self.map_height { continue; }
            let Some(session) = self.tab_session(id) else { continue };
            let focused = id == self.active_tab;
            let history_only = self
                .computer_session(id)
                .is_some_and(|row| !row.can_message());
            let (dot, state) = status(session, history_only, t);
            let title: SharedString = session.session_title.clone().unwrap_or_else(|| "New session".into()).into();
            let tile = self.laptop_tile(id);
            let location = tile.map(Tile::description).unwrap_or_else(|| format!("strip {}", self.map.row(id) + 1));
            let compact = w < 44. || h < 32.;
            let radius = (10. * p).min(w / 4.).min(h / 4.);
            let card = div()
                .id(("map-card", id))
                .debug_selector(move || format!("map-card-{id}"))
                .a11y_button(format!("Open {title}, {location}, {state}"))
                .aria_selected(focused)
                .absolute().left(px(left)).top(px(top)).w(px(w)).h(px(h))
                .opacity(if focused { (p * 2.5).min(1.) } else { p })
                .rounded(px(radius))
                .border_1().border_color(if id == cursor { t.accent } else { t.border })
                .bg(if focused { t.raised } else { t.surface })
                .overflow_hidden().flex().flex_col()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.zoom_into(id, cx)));
            if compact {
                layer = layer.child(card.items_center().justify_center()
                    .child(div().size(px(6_f32.min(w / 2.).min(h / 2.))).rounded_full().bg(dot))
                    .when(w >= 20. && h >= 30., |d| d.child(label((ordinal + 1).to_string(), t.text, 10.))));
                continue;
            }
            let mut lines = if h > 54. { snippet(session) } else { vec![] };
            // The map must not attach every parked tab just to preview it.
            // Use the same bounded latest-message hint as the start screen.
            if h > 54. && lines.is_empty() && session.transcript.is_empty()
                && let Some(row) = self.computer_session(id)
                && let Some(text) = row.last_message_preview.as_deref().map(str::trim).filter(|s| !s.is_empty())
            {
                lines.push((false, text.chars().take(160).collect()));
            }
            layer = layer.child(card.p(px(6.)).gap(px(3.))
                .child(div().flex().items_center().gap(px(4.))
                    .child(div().flex_none().size(px(6.)).rounded_full().bg(dot))
                    .child(label(title, t.text_strong, 11.).w(px(w - 22.)).truncate()))
                .when_some(tile, |card, tile| {
                    let pos = tile.position;
                    let color = if pos.focused { t.accent } else { t.text_muted };
                    card.child(label(format!("C{} · R{}", pos.column, pos.row), color, 9.)
                        .debug_selector(move || format!("map-position-{id}"))
                        .w(px(w - 12.)).truncate())
                })
                .child(div().flex_1().min_h_0().overflow_hidden().flex().flex_col().justify_end().gap(px(3.))
                    .children(lines.into_iter().map(|(user, text)| {
                        label(text, if user { t.text_strong } else { t.text_secondary }, 8.)
                            .w(px(w - 12.)).line_clamp(if user { 2 } else { 4 })
                            .when(user, |d| d.px(px(3.)).py(px(2.)).rounded(px(3.)).bg(t.surface_elevated))
                    }))));
        }
        for &(row, x, y) in &l.adds {
            let (x, y) = motion.at(x, y);
            let (w, h) = (ADD_W * motion.sx, l.panel.1 * motion.sy);
            if x + w <= 0. || x >= screen.0 || y + h <= 0. || y >= self.map_height { continue; }
            layer = layer.child(div()
                .id(("map-add", row))
                .debug_selector(move || format!("map-add-{row}"))
                .a11y_button(format!("New session on strip {}", row + 1))
                .absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h))
                .opacity(p).overflow_hidden().rounded(px(10.))
                .border_1().border_color(t.text_muted)
                .flex().items_center().justify_center().cursor_pointer()
                .child(label("+", t.text_muted, 20.))
                .on_click(cx.listener(move |this, _, _, cx| this.add_on_strip(row, cx))));
        }
        Some(layer.child(self.render_map_toolbar(&l, index, t, cx)).into_any_element())
    }

    /// A full-size tap path to every card, even when the fitted desktop is
    /// tiny. Arrows move only the lens. Open commits and Done returns to chat.
    fn render_map_toolbar(&self, l: &Layout, index: usize, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let n = l.panels.len();
        let id = l.panels[index].0;
        let title = self.tab_session(id).and_then(|s| s.session_title.as_deref()).unwrap_or("New session");
        let mut caption = format!("{} of {n}", index + 1);
        let mut action = format!("Open {title}, session {caption}");
        if let Some(tile) = self.laptop_tile(id) {
            caption.push_str(&format!(" · {}", tile.caption()));
            action.push_str(&format!(", {}", tile.description()));
        }
        let arrow = |key: &'static str, name, glyph, target| {
            div().id(key).debug_selector(move || key.to_string()).a11y_button(name)
                .flex_none().size(px(44.)).flex().items_center().justify_center().cursor_pointer()
                .child(label(glyph, t.accent, 24.))
                .on_click(cx.listener(move |this, _, _, cx| this.preview_map_session(target, cx)))
        };
        let mut bar = div().occlude().absolute().top_0().left_0().right_0().h(px(TOOLBAR))
            .bg(t.raised).px(px(6.)).flex().items_center().opacity(self.map.progress);
        if n > 1 {
            bar = bar.child(arrow("map-prev", "Previous session", "‹", l.panels[(index + n - 1) % n].0));
        }
        bar = bar.child(div().id("map-open").debug_selector(|| "map-open".into())
            .a11y_button(action)
            .flex_1().min_w_0().h(px(44.)).px(px(6.)).rounded(px(10.)).bg(t.surface)
            .flex().flex_col().justify_center().overflow_hidden().cursor_pointer()
            .child(label(title.to_owned(), t.text_strong, 13.).truncate())
            .child(label(caption, t.text_secondary, 10.).truncate())
            .on_click(cx.listener(move |this, _, _, cx| this.zoom_into(id, cx))));
        if n > 1 {
            bar = bar.child(arrow("map-next", "Next session", "›", l.panels[(index + 1) % n].0));
        }
        let screen = self.map_screen();
        if View::fit(l.size, screen).scale < 1. {
            let detail = self.map.detail;
            bar = bar.child(div().id("map-fit").debug_selector(|| "map-fit".into())
                .a11y_button(if detail { "Fit all workspaces and sessions" } else { "Zoom to selected session" })
                .flex_none().h(px(44.)).min_w(px(48.)).px(px(6.)).gap(px(5.)).flex().items_center().justify_center().cursor_pointer()
                .child(self.render_map_inset(l, screen, t))
                .child(label(if detail { "Fit" } else { "Zoom" }, t.accent, 13.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.map.interactive() { return; }
                    if detail {
                        this.map.detail = false;
                        this.map.last = Some(Instant::now());
                        cx.notify();
                    } else {
                        this.preview_map_session(id, cx);
                    }
                })));
        }
        bar.child(div().id("map-done").debug_selector(|| "map-done".into())
            .a11y_button("Close overview and return to current session")
            .flex_none().min_w(px(54.)).h(px(44.)).flex().items_center().justify_center().cursor_pointer()
            .child(label("Done", t.accent, 14.))
            .on_click(cx.listener(|this, _, _, cx| this.zoom_into(this.active_tab, cx))))
            .into_any_element()
    }

    /// Keep the lens in the toolbar so it never covers a card or + target.
    fn render_map_inset(&self, l: &Layout, screen: (f32, f32), t: &Theme) -> AnyElement {
        let s = (32. / l.size.0).min(28. / l.size.1);
        let (w, h) = (l.size.0 * s, l.size.1 * s);
        let view = self.map.view.unwrap_or_else(|| View::fit(l.size, screen));
        let lens = s / view.scale;
        div().debug_selector(|| "map-inset".into()).relative().w(px(w)).h(px(h))
            .children(l.panels.iter().map(|&(id, x, y, height)| {
                div().absolute().left(px(x * s)).top(px(y * s)).w(px(l.panel.0 * s)).h(px(height * s))
                    .rounded(px(1.)).bg(if id == self.active_tab { t.accent } else { t.text_muted.opacity(0.7) })
            }))
            .child(div().absolute()
                .left(px(view.offset.0.max(0.) * lens)).top(px(view.offset.1.max(0.) * lens))
                .w(px((screen.0 * lens).min(w))).h(px((screen.1 * lens).min(h)))
                .rounded(px(2.)).border_1().border_color(t.text_strong.opacity(0.7)))
            .into_any_element()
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
        let mut s = State::default();
        s.pinch(&ev(TouchPhase::Started, 0.));
        for _ in 0..10 {
            s.pinch(&ev(TouchPhase::Moved, -0.05));
        }
        assert!(s.progress > COMMIT);
        s.pinch(&ev(TouchPhase::Ended, 0.));
        assert!(s.open());
        s.progress = 1.;
        s.pinch(&ev(TouchPhase::Started, 0.));
        for _ in 0..4 {
            s.pinch(&ev(TouchPhase::Moved, 0.06));
        }
        s.pinch(&ev(TouchPhase::Ended, 0.));
        assert!(!s.open());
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
    fn camera_pans_within_the_canvas() {
        let mut s = State::default();
        let (size, screen) = ((900., 1200.), (390., 844.));
        s.pan(-10_000., -10_000., size, screen);
        assert_eq!(s.camera, (510., 356.));
        s.pan(10_000., 10_000., size, screen);
        assert_eq!(s.camera, (0., 0.));
        // A canvas narrower than the screen stays centered.
        s.pan(50., 0., (300., 1200.), screen);
        assert_eq!(s.camera.0, -45.);
    }
}
