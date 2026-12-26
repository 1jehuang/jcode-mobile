//! One session drawer for phones and the docked tablet sidebar. The session
//! feed combines open tabs, computer presence and cloud history by identity.

#[path = "drawer_sessions.rs"]
mod sessions;

use crate::ink_border::InkBorder;
use crate::platform::PanInput;
use gpui::{AnyElement, Context, ScrollWheelEvent, TouchPhase, Window, div, prelude::*, px};
use jcode_mobile_core::Request;
use super::a11y::A11yExt as _;
use jcode_mobile_core::jcode_sdk::SessionInfo;

use super::{MobileApp, Screen};
use crate::theme::Theme;

/// Drawer width as a share of the screen (iOS drawers leave a sliver of content).
const WIDTH_SHARE: f32 = 0.84;
const MAX_WIDTH: f32 = 340.;
/// Apple HIG minimum touch target.
const ROW_MIN: f32 = 44.;
/// Drag-to-close travel (share of drawer width) that commits the close.
const CLOSE_SHARE: f32 = 0.3;
/// Share of the screen, from the left edge, where a rightward pan pulls the
/// drawer open. Pans starting in the remaining 90% page between tabs.
pub(super) const PULL_ZONE_SHARE: f32 = 0.1;
/// Pull-to-open travel (share of drawer width) that commits the open.
const OPEN_SHARE: f32 = 0.25;

/// Only a real finger lift can close a tab. Never treat a pause, an ordinary
/// wheel tick, or the momentum from the previous row as another swipe.
const TAB_CLOSE: f32 = 96.;

pub(super) struct TabSwipe {
    tab: u64,
    travel: f32,
    returning: Option<std::time::Instant>,
}

impl TabSwipe {
    // A horizontal row drag is not a fling. Use raw travel when available,
    // including the actual lift point rather than GPUI's predicted overshoot.
    fn advance(&mut self, ev: &ScrollWheelEvent, cx: &gpui::App) -> TouchPhase {
        if let Some((phase, at)) = cx.try_global::<PanInput>().and_then(PanInput::free_pan) {
            self.travel = f32::from(ev.position.x - at.x);
            if phase == TouchPhase::Ended {
                return TouchPhase::Ended;
            }
        } else {
            self.travel -= f32::from(ev.delta.pixel_delta(px(20.)).x);
        }
        ev.touch_phase
    }

    fn reveal(&self) -> f32 {
        let distance = self.travel.clamp(0., TAB_CLOSE * 1.5);
        let Some(start) = self.returning else { return distance };
        let t = start.elapsed().as_secs_f32() / crate::swipe::SETTLE.as_secs_f32();
        distance * (1. - crate::swipe::ease_out_cubic(t))
    }
}

impl MobileApp {
    fn begin_drawer_tab_swipe(&mut self, tab: u64, ev: &ScrollWheelEvent, window: &Window, cx: &mut Context<Self>) {
        if ev.touch_phase != TouchPhase::Started || self.drawer_pull.is_some()
            || (!self.drawer_open && self.screen_width(window) < super::ios_system::WIDE_MIN)
        {
            return;
        }
        // GPUI includes the movement that crossed touch slop in Started. A
        // zero-delta start (e.g. catching a fling) defers the axis decision.
        let delta = ev.delta.pixel_delta(px(20.));
        let travel = -f32::from(delta.x);
        if travel < f32::from(delta.y).abs() * 1.5 {
            return;
        }
        self.drawer_phased = true;
        self.drawer_finger = false;
        let mut swipe = TabSwipe { tab, travel: 0., returning: None };
        swipe.advance(ev, cx);
        self.drawer_tab_swipe = Some(swipe);
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn continue_drawer_tab_swipe(&mut self, ev: &ScrollWheelEvent, cx: &mut Context<Self>) -> bool {
        let Some(swipe) = self.drawer_tab_swipe.as_mut() else { return false };
        if ev.touch_phase == TouchPhase::Started {
            self.drawer_tab_swipe = None;
            cx.notify();
            return false;
        }
        if swipe.returning.is_some() { return false; }
        let delta = ev.delta.pixel_delta(px(20.));
        if swipe.travel == 0. && -f32::from(delta.x) < f32::from(delta.y).abs() * 1.5 {
            self.drawer_tab_swipe = None;
            return false;
        }
        let phase = swipe.advance(ev, cx);
        if phase == TouchPhase::Ended && swipe.travel >= TAB_CLOSE {
            let tab = swipe.tab;
            self.drawer_tab_swipe = None;
            self.close_tab(tab, cx);
        } else if matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            if swipe.travel > 0. && !crate::system::reduce_motion() {
                swipe.returning = Some(std::time::Instant::now());
            } else {
                self.drawer_tab_swipe = None;
            }
        }
        cx.notify();
        true
    }

    pub(super) fn open_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.blur(cx);
        self.show_drawer(cx);
    }

    pub(super) fn open_folder_chats(&mut self, host: String, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = super::recent_dirs::folder(Some(&path)) else { return };
        let host = host.trim();
        if host.is_empty() || self.account.is_none() { return; }
        window.blur(cx);
        self.drawer_search.update(cx, |input, cx| input.set_text("", cx));
        self.drawer_scroll.set_offset(Default::default());
        self.drawer_tab_swipe = None;
        self.synced.folder_scope = Some((host.into(), path.into()));
        if self.screen_width(window) < super::ios_system::WIDE_MIN {
            self.reveal_drawer();
        }
        cx.notify();
    }

    fn clear_folder_scope(&mut self) {
        if self.synced.folder_scope.take().is_some() {
            self.drawer_scroll.set_offset(Default::default());
            self.drawer_tab_swipe = None;
        }
    }

    fn reveal_drawer(&mut self) {
        if !self.drawer_open {
            crate::haptics::play(crate::haptics::Haptic::Light);
        }
        self.drawer_open = true;
        self.drawer_last = std::time::Instant::now();
    }

    fn show_drawer(&mut self, cx: &mut Context<Self>) {
        self.clear_folder_scope();
        self.reveal_drawer();
        self.send(|id| Request::ListSessions { id });
        self.refresh_synced_sessions(cx);
        cx.notify();
    }

    pub(super) fn drawer_width(&self) -> f32 {
        let screen = self.screen_span().map_or_else(|| self.content_width(), |(_, w)| w);
        (screen * WIDTH_SHARE).min(MAX_WIDTH).max(1.)
    }

    /// Whether a rightward pan at window `at` belongs to the drawer: phone
    /// layout, drawer closed, and the pan began in the left zone.
    pub(super) fn pull_opens_drawer(&self, at: gpui::Point<gpui::Pixels>) -> bool {
        let (left, width) = self.screen_span().unwrap_or((0., self.content_width()));
        let docked = width >= super::ios_system::WIDE_MIN && self.account.is_some();
        let origin = f32::from(self.pan_origin.unwrap_or(at).x);
        self.screen == Screen::Chat
            && !docked
            && !self.drawer_open
            && in_pull_zone(origin - left, width)
    }

    pub(super) fn begin_drawer_pull(&mut self, travel: f32, ended: bool, cx: &mut Context<Self>) {
        self.drawer_pull = Some(travel.clamp(0., self.drawer_width()));
        self.drawer_pull_last = Some(std::time::Instant::now());
        self.drawer_last = std::time::Instant::now();
        if ended {
            self.end_drawer_pull(cx);
        }
        cx.notify();
    }

    /// Finger-follow for a pull-to-open that `panel_wheel` handed over.
    pub(super) fn drawer_pull_wheel(&mut self, ev: &gpui::ScrollWheelEvent, cx: &mut Context<Self>) {
        let Some(pull) = self.drawer_pull else { return };
        if ev.touch_phase == gpui::TouchPhase::Cancelled {
            self.cancel_drawer_pull(cx);
            return;
        }
        let ended = ev.touch_phase == gpui::TouchPhase::Ended;
        // Momentum after the lift never moves the drawer: the release decided.
        if ended || !self.swipe.coasting() {
            let dx = f32::from(ev.delta.pixel_delta(px(20.)).x);
            self.drawer_pull = Some((pull + dx).clamp(0., self.drawer_width()));
            self.drawer_pull_last = Some(std::time::Instant::now());
        }
        if ended {
            self.end_drawer_pull(cx);
        }
        cx.notify();
    }

    /// Release of a pull-to-open: past the threshold opens, else slides back.
    pub(super) fn end_drawer_pull(&mut self, cx: &mut Context<Self>) {
        let Some(pull) = self.drawer_pull.take() else { return };
        self.drawer_pull_last = None;
        self.pan_origin = None;
        let width = self.drawer_width();
        // Continue the slide from where the finger left it.
        self.drawer_t = (self.drawer_t + pull / width).clamp(0., 1.);
        self.drawer_last = std::time::Instant::now();
        if should_open_drawer(pull, width) {
            // No window here: drop keyboard focus on the next frame instead.
            self.blur_on_render = true;
            self.show_drawer(cx);
        }
        cx.notify();
    }

    /// Abandon a pull without opening. The drawer eases back from where it was.
    pub(super) fn cancel_drawer_pull(&mut self, cx: &mut Context<Self>) {
        let Some(pull) = self.drawer_pull.take() else { return };
        self.swipe.touch_phase(gpui::TouchPhase::Cancelled);
        self.drawer_pull_last = None;
        self.pan_origin = None;
        self.drawer_t = (self.drawer_t + pull / self.drawer_width()).clamp(0., 1.);
        self.drawer_last = std::time::Instant::now();
        cx.notify();
    }

    /// Trackpads without touch phases: a pause ends the pull.
    pub(super) fn settle_idle_drawer_pull(&mut self, now: std::time::Instant, window: &mut Window, cx: &mut Context<Self>) {
        if self.drawer_pull.is_none() || self.swipe.finger_down() {
            return;
        }
        if self.drawer_pull_last.is_some_and(|e| now.duration_since(e) > crate::swipe::IDLE_END) {
            self.end_drawer_pull(cx);
        } else {
            window.request_animation_frame();
        }
    }

    pub(super) fn close_drawer(&mut self, cx: &mut Context<Self>) {
        // An explicit dismissal wins over a pull's eventual lift or idle end.
        self.cancel_drawer_pull(cx);
        // Silent: callers often already confirmed a tab or settings action.
        self.clear_folder_scope();
        self.drawer_open = false;
        self.drawer_tab_swipe = None;
        self.drawer_drag = 0.;
        self.drawer_drag_last = None;
        self.drawer_finger = false;
        self.drawer_last = std::time::Instant::now();
        cx.notify();
    }

    /// Focus the tab already showing `session_id`, or resume it in a new tab.
    pub(super) fn drawer_open_session(&mut self, session_id: String, cx: &mut Context<Self>) {
        if self.route_known_local_chat(&session_id, None, cx) { return; }
        if self.account.is_none() {
            return;
        }
        if self.session.session_id.as_deref() != Some(&session_id) {
            match self.parked.iter().find(|p| p.session.session_id.as_deref() == Some(&session_id)).map(|p| p.id) {
                Some(tab) => self.focus_tab(tab, cx),
                None => {
                    crate::haptics::play(crate::haptics::Haptic::Selection);
                    let id = self.next_tab;
                    self.next_tab += 1;
                    let at = self.tab_order.iter().position(|t| *t == self.active_tab).map_or(self.tab_order.len(), |i| i + 1);
                    self.tab_order.insert(at, id);
                    self.park_active(cx);
                    self.active_tab = id;
                    self.session = Default::default();
                    self.start_connection(Some(session_id), cx);
                }
            }
        }
        self.close_drawer(cx);
    }

    /// Eased drawer progress, 0 closed to 1 open. Call once per frame.
    fn drawer_progress(&mut self, window: &mut Window) -> f32 {
        let now = std::time::Instant::now();
        let dt = now.duration_since(self.drawer_last).as_secs_f32().min(0.05);
        self.drawer_last = now;
        let target = if self.drawer_open { 1. } else { 0. };
        let gap = if crate::system::reduce_motion() { 0. } else { target - self.drawer_t };
        if gap == 0. {
            self.drawer_t = target;
        }
        // Critically damped approach, like UIKit's ~300ms sheet curve.
        self.drawer_t = if gap.abs() < 0.002 { target } else { self.drawer_t + gap * (1. - (-dt * 14.).exp()) };
        if self.drawer_t != target {
            window.request_animation_frame();
        }
        self.drawer_t
    }

    /// The drawer and its scrim, laid over `content`. Nothing when fully closed.
    pub(super) fn render_drawer(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.drawer_progress(window);
        if p <= 0. && self.drawer_pull.is_none_or(|pull| pull <= 0.) {
            return None;
        }
        let screen_w = self.device.map_or_else(|| f32::from(window.viewport_size().width), |(w, _)| w);
        let width = (screen_w * WIDTH_SHARE).min(MAX_WIDTH);
        // Finger-follow while dragging closed; a pause or lift settles it.
        // A finger still on the drawer keeps holding it, however long it rests.
        if self.drawer_finger {
        } else if let Some(last) = self.drawer_drag_last {
            if last.elapsed() > crate::swipe::IDLE_END {
                self.end_drawer_drag(width, cx);
            } else {
                window.request_animation_frame();
            }
        }
        let drag = self.drawer_drag.clamp(-width, 0.);
        let pull = self.drawer_pull.unwrap_or(0.).clamp(0., width);
        let p = (p + (drag + pull) / width).clamp(0., 1.);
        let x = -width * (1. - p);
        let scrim = div()
            .id("drawer-scrim")
            .debug_selector(|| "drawer-scrim".into())
            .absolute()
            .inset_0()
            .bg(gpui::black().opacity(0.45 * p))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                if this.drawer_open {
                    crate::haptics::play(crate::haptics::Haptic::Light);
                }
                this.close_drawer(cx);
            }));
        let panel = div()
            .id("drawer")
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(x))
            .w(px(width))
            .flex()
            .flex_col()
            .bg(t.background)
            .pr(px(1.))
            .ink_right(t.input_border)
            .pt(px(self.drawer_insets.0))
            .pb(px(self.drawer_insets.1))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_drawer_search(t, cx))
            .child(self.render_session_list(t, window, cx))
            .child(self.render_account_footer(t, cx));
        // GPUI hit-tests every pan event at the original contact. The panel
        // slides out from under that point, so keep movement and release on
        // the stationary overlay shared by the panel and its scrim.
        let overlay = div()
            .absolute()
            .inset_0()
            .on_scroll_wheel(cx.listener(move |this, ev: &gpui::ScrollWheelEvent, _window, cx| {
                // The list has already handled vertical scrolling during bubbling.
                // Consume every remaining wheel event, including at list edges and
                // over fixed controls, so the transcript beneath cannot handle it.
                cx.stop_propagation();
                // An opening pull slides the drawer under the finger. It still
                // belongs to that pull, not to drag-to-close.
                if this.drawer_pull.is_some() {
                    this.panel_wheel(ev, cx);
                    return;
                }
                if !this.drawer_open {
                    return;
                }
                // GPUI ends momentum with a final nonzero Ended delta too.
                let coasting = this.drawer_phased && !this.drawer_finger
                    && ev.touch_phase != gpui::TouchPhase::Started;
                match ev.touch_phase {
                    gpui::TouchPhase::Started => {
                        this.drawer_phased = true;
                        this.drawer_finger = true;
                    }
                    gpui::TouchPhase::Ended | gpui::TouchPhase::Cancelled => {
                        // A lift with no drag still needs a frame to settle.
                        if std::mem::take(&mut this.drawer_finger) { cx.notify(); }
                    }
                    gpui::TouchPhase::Moved => {}
                }
                if ev.touch_phase == gpui::TouchPhase::Cancelled {
                    if this.drawer_drag_last.take().is_some() {
                        this.drawer_t = (this.drawer_t + this.drawer_drag / width).clamp(0., 1.);
                        this.drawer_drag = 0.;
                        this.drawer_last = std::time::Instant::now();
                        cx.notify();
                    }
                    return;
                }
                let d = ev.delta.pixel_delta(px(20.));
                let (dx, dy) = (f32::from(d.x), f32::from(d.y));
                // Only a mostly-horizontal leftward drag moves the drawer;
                // vertical drags keep scrolling the list.
                if this.drawer_drag_last.is_some() || (!coasting && dx < -4. && dx.abs() > dy.abs() * 1.5) {
                    this.drawer_drag = (this.drawer_drag + dx).min(0.);
                    this.drawer_drag_last = Some(std::time::Instant::now());
                    // request_animation_frame panics outside render; notify suffices.
                    cx.notify();
                }
                if ev.touch_phase == gpui::TouchPhase::Ended && this.drawer_drag_last.is_some() {
                    this.end_drawer_drag(width, cx);
                }
            }));
        Some(overlay.child(scrim).child(panel).into_any_element())
    }

    /// Release of a drag-to-close: past the threshold closes, else springs back.
    fn end_drawer_drag(&mut self, width: f32, cx: &mut Context<Self>) {
        let drag = self.drawer_drag;
        self.drawer_drag_last = None;
        self.drawer_drag = 0.;
        if should_close_drawer(drag, width) {
            // Continue the slide from where the finger left it.
            self.drawer_t = (self.drawer_t + drag / width).clamp(0., 1.);
            crate::haptics::play(crate::haptics::Haptic::Light);
            self.close_drawer(cx);
        } else {
            self.drawer_t = (self.drawer_t + drag / width).clamp(0., 1.);
            self.drawer_last = std::time::Instant::now();
            cx.notify();
        }
    }

    /// Search field pinned at the top: filters by title, save label, and dir.
    pub(super) fn render_drawer_search(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some((host, path)) = &self.synced.folder_scope {
            return div().flex_none().px(px(10.)).py(px(4.)).child(
                div().id("drawer-all-chats").debug_selector(|| "drawer-all-chats".into())
                    .a11y_text_button().min_h(px(ROW_MIN)).px(px(10.))
                    .flex().items_center().gap(px(8.)).rounded(px(10.))
                    .ink_border(10., t.text_muted).cursor_pointer().active(|el| el.opacity(0.7))
                    .child(super::label("‹ All chats", t.text_strong, 14.).flex_none())
                    .child(super::label(format!("{host} · {path}"), t.text_secondary, 12.).min_w_0().truncate())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.clear_folder_scope();
                        crate::haptics::play(crate::haptics::Haptic::Selection);
                        cx.notify();
                    })),
            );
        }
        div().flex_none().px(px(10.)).pt(px(4.)).pb(px(4.)).child(
            div()
                .h(px(38.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(10.))
                .ink_border(10., t.text_muted)
                .child(crate::ink_border::ink_icon("icons/search.svg", 14., 14., t.text_muted))
                .child(div().id("drawer-search-input").debug_selector(|| "drawer-search-input".into()).flex_1().min_w_0().child(self.drawer_search.clone())),
        )
    }

    /// Thumb-zone actions above the account row: a full-width New session
    /// button (44pt) and a compact refresh.
    pub(super) fn render_quick_actions(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_none()
            .flex()
            .gap(px(8.))
            .px(px(10.))
            .pt(px(4.))
            .ink_top(t.text_muted)
            .child(
                div()
                    .id("drawer-new-thread").a11y_text_button()
                    .debug_selector(|| "drawer-new-thread".into())
                    .flex_1()
                    .h(px(ROW_MIN))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .rounded(px(12.))
                    .ink_border(12., t.text)
                    .cursor_pointer()
                    .active(|el| el.opacity(0.7))
                    .text_size(crate::system::fs(14.))
                    .text_color(t.text_strong)
                    .child("+")
                    .child("New session")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.new_tab(cx);
                        this.screen = Screen::Chat;
                        this.close_drawer(cx);
                    })),
            )
            .child(
                div()
                    .id("drawer-refresh").a11y_button("Refresh sessions")
                    .debug_selector(|| "drawer-refresh".into())
                    .flex_none()
                    .size(px(ROW_MIN))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(12.))
                    .ink_border(12., t.text_muted)
                    .cursor_pointer()
                    .active(|el| el.opacity(0.7))
                    .child(crate::ink_border::ink_icon("icons/refresh.svg", 17., 17., t.text_secondary))
                    .on_click(cx.listener(|this, _, _, cx| {
                        crate::haptics::play(crate::haptics::Haptic::Light);
                        this.send(|id| Request::ListSessions { id });
                        this.refresh_synced_sessions(cx);
                        cx.notify();
                    })),
            )
    }

    /// New tab in the workspace selected by the directory picker.
    pub(super) fn new_tab_on_workspace(&mut self, dir: Option<String>, workspace: super::Workspace, cx: &mut Context<Self>) {
        if !self.insert_empty_tab_after(self.active_tab, cx) {
            return;
        }
        self.open_chosen_dir(dir, workspace, cx);
        self.screen = Screen::Chat;
        self.close_drawer(cx);
    }

    /// Compact desktop-style account pill. The entire 44pt row opens settings.
    pub(super) fn render_account_footer(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let email = self.account.as_ref().and_then(|a| a.email.clone()).unwrap_or_else(|| "Not signed in".into());
        let initial = email.chars().next().map(|c| c.to_ascii_uppercase().to_string()).unwrap_or_default();
        div()
            .id("drawer-account").a11y_button("Jcode account and settings")
            .debug_selector(|| "drawer-account".into())
            .flex_none()
            .mx(px(8.))
            .my(px(4.))
            .px(px(8.))
            .h(px(ROW_MIN))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded_full()
            .ink_border(ROW_MIN / 2., t.text_muted)
            .cursor_pointer()
            .active(|el| el.bg(t.surface))
            .on_click(cx.listener(|this, _, _, cx| {
                crate::haptics::play(crate::haptics::Haptic::Light);
                this.cancel_voice(cx);
                this.screen = Screen::Settings;
                #[cfg(not(any(target_os = "ios", target_os = "android")))]
                if this.offline && let Ok(demo) = std::env::var("JCODE_MOBILE_DEMO") {
                    this.seed_github_preview(&demo);
                }
                this.close_drawer(cx);
            }))
            .child(
                div()
                    .flex_none()
                    .size(px(26.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .ink_border(13., t.text_secondary)
                    .text_size(crate::system::fs(13.))
                    .text_color(t.text_strong)
                    .child(initial),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::system::fs(12.))
                    .text_color(t.text_strong)
                    .child(email),
            )
            .child(crate::ink_border::ink_icon("icons/settings.svg", 17., 17., t.text_muted))
    }
}

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn should_close_drawer(drag: f32, width: f32) -> bool {
    drag < -width * CLOSE_SHARE
}

fn should_open_drawer(pull: f32, width: f32) -> bool {
    pull >= width * OPEN_SHARE
}

/// `x` is measured from the screen's left edge.
pub(super) fn in_pull_zone(x: f32, width: f32) -> bool {
    width > 0. && x >= 0. && x < width * PULL_ZONE_SHARE
}

pub(super) fn session_title(s: &SessionInfo) -> String {
    if let Some(t) = s.title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        return t.to_string();
    }
    // `session_<name>_<millis>[_<hex>]` → "Name", like the TUI picker.
    s.session_id
        .strip_prefix("session_")
        .map(|rest| rest.strip_prefix("exec-").unwrap_or(rest))
        .and_then(|rest| rest.split('_').next())
        .map(|name| {
            let mut c = name.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .unwrap_or_else(|| s.session_id.clone())
}

pub(super) fn created_ms(session_id: &str) -> Option<u64> {
    session_id
        .split('_')
        .filter_map(|part| part.parse::<u64>().ok())
        .find(|v| (1_000_000_000_000..10_000_000_000_000).contains(v))
}

pub(super) fn time_ago(created_ms: u64, now_ms: u64) -> String {
    time_ago_and_next(created_ms, now_ms).0
}

/// The label and the first wall-clock millisecond when it will change.
pub(super) fn time_ago_and_next(created_ms: u64, now_ms: u64) -> (String, u64) {
    let age = elapsed(created_ms, now_ms);
    (format!("{} ago", age.short()), age.next_ms)
}

/// Same boundaries for a past message and an ongoing outage. Don't make a
/// screen reader guess whether e.g. "1m" means a meter, month or minute.
pub(super) struct Elapsed {
    count: u64,
    suffix: &'static str,
    unit: &'static str,
    pub next_ms: u64,
}

impl Elapsed {
    pub(super) fn short(&self) -> String {
        format!("{}{}", self.count, self.suffix)
    }

    pub(super) fn spoken(&self) -> String {
        let plural = if self.count == 1 { "" } else { "s" };
        format!("{} {}{plural}", self.count, self.unit)
    }
}

pub(super) fn elapsed(created_ms: u64, now_ms: u64) -> Elapsed {
    const MIN: u64 = 60_000;
    const HOUR: u64 = 60 * MIN;
    const DAY: u64 = 24 * HOUR;
    let age = now_ms.saturating_sub(created_ms);
    let (ms, suffix, unit, limit) = match age {
        a if a < MIN => (1_000, "s", "second", MIN),
        a if a < HOUR => (MIN, "m", "minute", HOUR),
        a if a < DAY => (HOUR, "h", "hour", DAY),
        a if a < 7 * DAY => (DAY, "d", "day", 7 * DAY),
        a if a < 30 * DAY => (7 * DAY, "w", "week", 30 * DAY),
        _ => (30 * DAY, "mo", "month", u64::MAX),
    };
    let count = age / ms;
    let next = (count + 1).saturating_mul(ms).min(limit);
    Elapsed { count, suffix, unit, next_ms: created_ms.min(now_ms).saturating_add(next) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn drawer_session_haptics_confirm_once_and_ignore_current_session(cx: &mut gpui::TestAppContext) {
        use crate::haptics::{capture, Haptic};
        cx.update(super::super::init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            MobileApp::new_offline(super::super::SafeArea { top: 20., bottom: 0. }, window, cx)
        });
        view.update(cx, |app, cx| {
            let (_, events) = capture(|| app.drawer_open_session("unavailable".into(), cx));
            assert!(events.is_empty(), "signed-out actions are silent");
            app.account = Some(jcode_mobile_core::Account {
                given_name: None,
                name: None,
                api_key: "offline-fixture".into(), api_base: "https://offline.invalid".into(), email: None,
            });
            app.session.session_id = Some("original".into());
            let (_, events) = capture(|| app.drawer_open_session("resumed".into(), cx));
            assert_eq!(events, [Haptic::Selection], "direct resume confirms once");
            let (_, events) = capture(|| app.drawer_open_session("original".into(), cx));
            assert_eq!(events, [Haptic::Selection], "focus_tab supplies its own confirmation");
            let (_, events) = capture(|| app.drawer_open_session("original".into(), cx));
            assert!(events.is_empty(), "current session and chained close are silent");
        });
    }

    #[gpui::test]
    fn synced_only_drawer_uses_available_height_for_open_tabs(cx: &mut gpui::TestAppContext) {
        use super::super::navigation_coverage::{drawer, mount, draw};
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.synced = super::super::synced_sessions::State::fixture();
            app.session.session_list.clear();
            cx.notify();
        });
        drawer(&view, cx);
        for (width, height) in [(320., 568.), (390., 844.), (568., 320.)] {
            view.update(cx, |app, cx| { app.device = Some((width, height)); cx.notify(); });
            cx.simulate_resize(gpui::size(px(width), px(height)));
            draw(cx);
            let overview = cx.debug_bounds("drawer-overview").unwrap();
            let available = cx.debug_bounds("drawer-sessions").unwrap();
            let footer = cx.debug_bounds("drawer-account").unwrap();
            assert!(overview.size.height >= available.size.height - px(1.), "synced-only drawer wastes available space: {overview:?} {available:?}");
            assert!(overview.bottom() <= footer.top(), "drawer must not cover account controls");
        }
    }

    #[test]
    fn meta_and_titles() {
        assert_eq!(time_ago(0, 90_000), "1m ago");
        assert_eq!(created_ms("session_fox_1700000000000_ab"), Some(1_700_000_000_000));
    }

    #[test]
    fn drawer_closes_past_threshold() {
        assert!(should_close_drawer(-0.31 * 300., 300.));
        assert!(!should_close_drawer(-0.29 * 300., 300.));
        assert!(!should_close_drawer(0., 300.));
    }
}
