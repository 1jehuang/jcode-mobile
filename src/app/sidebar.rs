//! Slide-in session drawer, modelled on jcode-desktop's workspace sidebar but
//! laid out for one thumb: search at the top, then open tabs, pinned sessions,
//! and recent sessions grouped by cloud directory (compact rows with desktop's
//! age, size, edit, and agent metrics). Primary actions (new session, account)
//! sit at the bottom in the thumb zone. Drag it left to close.

use crate::ink_border::InkBorder;
use gpui::{AnyElement, Context, Window, div, prelude::*, px, relative};
use jcode_mobile_core::Request;
use super::a11y::A11yExt as _;
use jcode_mobile_core::jcode_sdk::SessionInfo;

use super::{MobileApp, Screen};
use crate::theme::{Theme, with_alpha};

/// Drawer width as a share of the screen (iOS drawers leave a sliver of content).
const WIDTH_SHARE: f32 = 0.84;
const MAX_WIDTH: f32 = 340.;
/// Apple HIG minimum touch target.
const ROW_MIN: f32 = 44.;
/// Dense list rows, independent of the primary action touch targets.
pub(super) const SESSION_ROW_MIN: f32 = 38.;
const TAB_ROW_MIN: f32 = 32.;
const GROUP_ROW_MIN: f32 = 28.;
/// Drag-to-close travel (share of drawer width) that commits the close.
const CLOSE_SHARE: f32 = 0.3;
/// Share of the screen, from the left edge, where a rightward pan pulls the
/// drawer open. Pans starting in the remaining 70% page between tabs.
pub(super) const PULL_ZONE_SHARE: f32 = 0.3;
/// Pull-to-open travel (share of drawer width) that commits the open.
const OPEN_SHARE: f32 = 0.25;

#[derive(Default)]
pub(super) enum DirectorySelection {
    #[default]
    Automatic,
    Expanded(Option<String>),
    Collapsed,
}

impl DirectorySelection {
    pub(super) fn expanded(&self, dir: &Option<String>, first: bool) -> bool {
        match self {
            Self::Automatic => first,
            Self::Expanded(selected) => selected == dir,
            Self::Collapsed => false,
        }
    }
}

pub(super) fn directory_header(
    header_selector: String,
    expanded: bool,
    name: String,
    parent: Option<String>,
    icon: &'static str,
    t: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(gpui::SharedString::from(header_selector.clone()))
        .debug_selector(move || header_selector.clone())
        .a11y_button(if expanded {
            "Collapse directory"
        } else {
            "Expand directory"
        })
        .flex_none()
        .h(px(GROUP_ROW_MIN))
        .flex()
        .items_center()
        .gap(px(6.))
        .pl(px(14.))
        .pt(px(3.))
        .whitespace_nowrap()
        .overflow_hidden()
        .cursor_pointer()
        .child(
            div()
                .flex_none()
                .text_size(px(12.))
                .text_color(t.text_muted)
                .child(if expanded { "⌄" } else { "›" }),
        )
        .child(crate::ink_border::ink_icon(icon, 13., 8., t.text_muted))
        .child(
            div()
                .flex_none()
                .text_size(crate::system::fs(12.))
                .text_color(t.text_secondary)
                .child(name),
        )
        .when_some(parent, |d, parent| {
            d.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::system::fs(11.))
                    .text_color(t.text_muted)
                    .child(parent),
            )
        })
        .child(div().flex_1())
}

impl MobileApp {
    pub(super) fn open_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.blur(cx);
        self.show_drawer(cx);
    }

    fn show_drawer(&mut self, cx: &mut Context<Self>) {
        if !self.drawer_open {
            crate::haptics::play(crate::haptics::Haptic::Light);
        }
        self.drawer_open = true;
        self.drawer_last = std::time::Instant::now();
        self.send(|id| Request::ListSessions { id });
        self.refresh_synced_sessions(cx);
        cx.notify();
    }

    fn drawer_width(&self) -> f32 {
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
        // Silent: callers often already confirmed a tab or settings action.
        self.drawer_open = false;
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
            .on_scroll_wheel(cx.listener(|this, ev: &gpui::ScrollWheelEvent, _, cx| {
                cx.stop_propagation();
                // The pull that revealed this scrim keeps following the finger.
                if this.drawer_pull.is_some() {
                    this.panel_wheel(ev, cx);
                }
            }))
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
            .border_r_1()
            .border_color(t.border)
            .pt(px(self.drawer_insets.0))
            .pb(px(self.drawer_insets.1))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
                // Momentum after the lift must not start dragging the drawer
                // shut: the release already decided.
                let coasting = this.drawer_phased && !this.drawer_finger
                    && ev.touch_phase == gpui::TouchPhase::Moved;
                if ev.touch_phase == gpui::TouchPhase::Cancelled {
                    if this.drawer_drag_last.take().is_some() {
                        this.drawer_t = (this.drawer_t + this.drawer_drag / width).clamp(0., 1.);
                        this.drawer_drag = 0.;
                        this.drawer_last = std::time::Instant::now();
                        cx.stop_propagation();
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
                    cx.stop_propagation();
                    cx.notify();
                }
                if ev.touch_phase == gpui::TouchPhase::Ended && this.drawer_drag_last.is_some() {
                    this.end_drawer_drag(width, cx);
                }
            }))
            .child(self.render_drawer_search(t))
            .child(self.render_session_list(t, cx))
            .child(self.render_account_footer(t, cx));
        Some(div().absolute().inset_0().child(scrim).child(panel).into_any_element())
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
    fn render_drawer_search(&self, t: &Theme) -> impl IntoElement {
        div().flex_none().px(px(10.)).pt(px(4.)).pb(px(4.)).child(
            div()
                .h(px(32.))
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

    /// New tab with a fresh session in `dir` (the per-directory + button).
    pub(super) fn new_tab_in_dir(&mut self, dir: Option<String>, cx: &mut Context<Self>) {
        if self.account.is_none() {
            return;
        }
        // This path allocates directly, rather than calling new_tab.
        crate::haptics::play(crate::haptics::Haptic::Light);
        let id = self.next_tab;
        self.next_tab += 1;
        let at = self.tab_order.iter().position(|t| *t == self.active_tab).map_or(self.tab_order.len(), |i| i + 1);
        self.tab_order.insert(at, id);
        self.park_active(cx);
        self.active_tab = id;
        self.session = Default::default();
        self.session.working_dir = dir.clone();
        self.start_connection_in(None, dir, cx);
        self.screen = Screen::Chat;
        self.close_drawer(cx);
    }

    /// Open tabs, so they can be reached and closed without the header strip.
    fn render_open_tabs(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.tab_order.len() < 2 {
            return None;
        }
        let mut col = div().flex().flex_col().child(section_label("Open tabs", t));
        for &id in &self.tab_order {
            let s = self.tab_session(id);
            let title = s.and_then(|s| s.session_title.clone()).unwrap_or_else(|| "New session".into());
            let active = id == self.active_tab;
            let busy = s.is_some_and(|s| s.is_processing);
            col = col.child(
                div()
                    .id(("drawer-tab", id))
                    .debug_selector(move || format!("drawer-tab-{id}"))
                    .mx(px(8.))
                    .min_h(px(TAB_ROW_MIN))
                    .pl(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(t.surface))
                    .ink_border(10., if active { t.text } else { t.text_muted })
                    .active(|el| el.bg(t.surface))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if id != this.active_tab {
                            this.focus_tab(id, cx);
                        }
                        this.screen = Screen::Chat;
                        this.close_drawer(cx);
                    }))
                    .child(div().flex_none().size(px(6.)).rounded_full().bg(if busy { t.accent } else { t.ok }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::system::fs(14.))
                            .text_color(if active { t.text_strong } else { t.text })
                            .child(title),
                    )
                    .child(
                        // Match the compact tab row while keeping a wide target.
                        div()
                            .id(("drawer-tab-close", id)).a11y_button("Close tab")
                            .debug_selector(move || format!("drawer-tab-close-{id}"))
                            .flex_none()
                            .w(px(ROW_MIN))
                            .h(px(TAB_ROW_MIN))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(crate::system::fs(15.))
                            .text_color(t.text_muted)
                            .child("×")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_tab(id, cx);
                            })),
                    ),
            );
        }
        Some(col.into_any_element())
    }

    pub(super) fn render_session_list(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.session.session_id.clone();
        let open: Vec<String> = self.parked.iter().filter_map(|p| p.session.session_id.clone()).collect();
        let mut list = div().id("drawer-overview")
            .debug_selector(|| "drawer-overview".into())
            .overflow_y_scroll().flex().flex_col().pb(px(8.));
        list = list.child(self.render_synced_sessions(t, cx));
        // Any tab's list will do; the active one may not have fetched yet.
        let sessions = std::iter::once(&self.session.session_list)
            .chain(self.parked.iter().map(|p| &p.session.session_list))
            .max_by_key(|l| l.len())
            .unwrap_or(&self.session.session_list);
        let query = self.drawer_search.read(cx).text().trim().to_lowercase();
        let now_ms = now_ms();
        let searching = !query.is_empty();
        if !searching {
            if let Some(tabs) = self.render_open_tabs(t, cx) {
                list = list.child(tabs);
            }
        }
        let agents = agent_counts(sessions);
        let visible: Vec<SessionInfo> = sessions
            .iter()
            .filter(|s| !s.archived && s.parent_session_id.is_none())
            .filter(|s| !searching || matches_query(s, &query))
            .cloned()
            .collect();
        let pinned: Vec<SessionInfo> = visible.iter().filter(|s| s.saved).cloned().collect();
        let rest: Vec<SessionInfo> = visible.iter().filter(|s| !s.saved).cloned().collect();
        // Reserve room for directory groups only when they actually exist.
        // A synced-only drawer otherwise clips its rows into 40% of the panel
        // while leaving most of the phone empty, especially at large text sizes.
        list = if rest.is_empty() {
            list.flex_1().min_h_0()
        } else {
            list.flex_none().max_h(relative(0.4))
        };
        if searching && visible.is_empty() {
            list = list.child(
                div()
                    .px(px(16.))
                    .py(px(12.))
                    .text_size(crate::system::fs(12.))
                    .text_color(t.text_muted)
                    .child("No matching sessions"),
            );
        }
        let row = |s: &SessionInfo, cx: &mut Context<Self>| -> AnyElement {
            let selected = current.as_deref() == Some(s.session_id.as_str());
            let is_open = selected || open.contains(&s.session_id);
            let working = s.status == "running";
            let live = is_open || working || s.user_connected;
            let sid = s.session_id.clone();
            let meta = session_meta(s, now_ms, agents.get(&s.session_id).copied().unwrap_or(0));
            let edits = s.edit_stats.as_ref().filter(|e| e.added + e.removed > 0).cloned();
            let todo_dots = self.session_todo_dots(&s.session_id);
            div()
                .id(gpui::SharedString::from(format!("drawer-session-{}", s.session_id)))
                .debug_selector({ let sid = s.session_id.clone(); move || format!("drawer-session-{sid}") })
                .mx(px(8.))
                .min_h(px(SESSION_ROW_MIN))
                .px(px(10.))
                .py(px(3.))
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(1.))
                .rounded(px(10.))
                .cursor_pointer()
                .when(selected, |d| d.bg(t.surface))
                .ink_border(10., if selected { t.text } else { t.text_muted })
                .active(|el| el.bg(t.surface))
                .on_click(cx.listener(move |this, _, _, cx| this.drawer_open_session(sid.clone(), cx)))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(session_status_indicator(working, is_open, &self.sidebar_orb, t))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::system::fs(13.))
                                .line_height(relative(1.2))
                                .text_color(if live { t.text_strong } else { t.text })
                                .child(session_title(s)),
                        ),
                )
                .child(
                    div()
                        .pl(px(12.))
                        .flex()
                        .gap(px(6.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(crate::system::fs(10.5))
                        .line_height(relative(1.15))
                        .text_color(t.text_muted)
                        .when_some(meta, |d, m| d.child(m))
                        .when_some(edits, |d, e| {
                            d.child(div().text_color(t.ok).child(format!("+{}", e.added)))
                                .child(div().text_color(t.error).child(format!("−{}", e.removed)))
                        })
                        .when_some(todo_dots, |d, dots| d.child(div().flex_1()).child(dots)),
                )
                .into_any_element()
        };
        if !pinned.is_empty() {
            list = list.child(section_label("Pinned", t));
            for s in &pinned {
                list = list.child(row(s, cx));
            }
        }
        if sessions.is_empty() {
            list = list.child(
                div()
                    .px(px(16.))
                    .py(px(12.))
                    .text_size(crate::system::fs(12.))
                    .text_color(t.text_muted)
                    .child(if self.session.phase == jcode_mobile_core::ConnectionPhase::Connected {
                        "Loading sessions…"
                    } else {
                        "Sessions appear once connected."
                    }),
            );
        }
        // Only the expanded directory's sessions scroll. Its siblings remain
        // compact, reachable headers above the account footer.
        let mut directories = div().flex_1().min_h_0().flex().flex_col();
        for (index, (dir, rows)) in group_by_dir(&rest).into_iter().enumerate() {
            let (name, parent) = crate::labels::cloud_location(dir.as_deref());
            let new_dir = dir.clone();
            let toggle_dir = dir.clone();
            let header_selector = format!("drawer-directory-{}", dir.as_deref().unwrap_or(""));
            let sessions_selector = format!("drawer-directory-sessions-{}", dir.as_deref().unwrap_or(""));
            let expanded = searching || self.drawer_directory.expanded(&dir, index == 0);
            directories = directories.child(
                directory_header(header_selector, expanded, name, parent, "icons/cloud.svg", t)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        crate::haptics::play(crate::haptics::Haptic::Selection);
                        this.drawer_directory = if expanded {
                            DirectorySelection::Collapsed
                        } else {
                            DirectorySelection::Expanded(toggle_dir.clone())
                        };
                        cx.notify();
                    }))
                    .child(
                        // Compact directory action, with a wide horizontal target.
                        div()
                            .id(gpui::SharedString::from(format!("drawer-new-in-{}", dir.as_deref().unwrap_or(""))))
                            .debug_selector({ let dir = dir.clone(); move || format!("drawer-new-in-{}", dir.as_deref().unwrap_or("")) })
                            .flex_none()
                            .w(px(ROW_MIN))
                            .h(px(GROUP_ROW_MIN))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(crate::system::fs(17.))
                            .text_color(t.text_muted)
                            .cursor_pointer()
                            .active(|el| el.text_color(t.text_strong))
                            .child("+")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.new_tab_in_dir(new_dir.clone(), cx);
                            })),
                    ),
            );
            if expanded {
                let mut contents = div().flex().flex_col();
                for s in rows {
                    contents = contents.child(row(s, cx));
                }
                directories = directories.child(
                    div().id(gpui::SharedString::from(format!("drawer-directory-sessions-{}", dir.as_deref().unwrap_or(""))))
                        .debug_selector(move || sessions_selector.clone())
                        .flex_1().min_h_0().overflow_y_scroll().child(contents),
                );
            }
        }
        div().id("drawer-sessions").debug_selector(|| "drawer-sessions".into())
            .flex_1().min_h_0().flex().flex_col().overflow_hidden().child(list)
            .when(!rest.is_empty(), |d| d.child(directories))
    }

    /// Compact todo status dots for any loaded session (active or parked tab).
    pub(super) fn session_todo_dots(&self, session_id: &str) -> Option<AnyElement> {
        use jcode_mobile_core::todos::{self, Mark};
        let state = std::iter::once(&self.session)
            .chain(self.parked.iter().map(|p| &p.session))
            .find(|s| s.session_id.as_deref() == Some(session_id));
        let synced = || {
            self.synced
                .sessions
                .iter()
                .find(|s| s.session_id == session_id)
                .and_then(|s| s.todo_snapshot())
        };
        // Loaded sessions win. Otherwise use the list the computer synced.
        let snapshot = match state {
            Some(st) => match &st.todo_state {
                Some(s) => Some(s.clone()),
                None => {
                    let t = todos::from_transcript(&st.transcript);
                    if t.todos.is_empty() { synced().or(Some(t)) } else { Some(t) }
                }
            },
            None => synced(),
        }?;
        let board = todos::board(&snapshot);
        if board.is_empty() {
            return None;
        }
        let c = |r: u8, g: u8, b: u8| -> gpui::Hsla {
            gpui::Rgba {
                r: r as f32 / 255.,
                g: g as f32 / 255.,
                b: b as f32 / 255.,
                a: 1.,
            }
            .into()
        };
        let pips = board.items().take(8).map(|item| {
            let (glyph, color) = match todos::mark(item) {
                Mark::Done => ("●", c(100, 180, 100)),
                Mark::Cancelled => ("✗", c(190, 105, 115)),
                Mark::SelfActive => ("●", c(255, 200, 100)),
                Mark::Active => ("●", c(110, 160, 245)),
                Mark::Blocked => ("⊘", c(225, 165, 90)),
                Mark::CompletelyBlocked => ("✋", c(225, 165, 90)),
                Mark::Open => ("○", c(90, 90, 105)),
            };
            div()
                .flex_none()
                .text_size(crate::system::fs(9.5))
                .line_height(relative(1.1))
                .text_color(color)
                .child(glyph)
        });
        Some(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(1.))
                .children(pips)
                .into_any_element(),
        )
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

pub(super) fn session_status_indicator(
    working: bool,
    open: bool,
    _orb: &gpui::Entity<gpui_thinking_orbs::ThinkingOrb>,
    t: &Theme,
) -> AnyElement {
    if working {
        div()
            .flex_none()
            .size(px(14.))
            .flex()
            .items_center()
            .justify_center()
            .child(crate::ink_border::ink_object_spinner(crate::ink::Shape::Gear, 14., t.text))
            .into_any_element()
    } else {
        div()
            .flex_none()
            .size(px(6.))
            .rounded_full()
            .bg(if open {
                t.text_secondary
            } else {
                with_alpha(t.text_muted, 0.)
            })
            .into_any_element()
    }
}

pub(super) fn section_label(text: &'static str, t: &Theme) -> impl IntoElement {
    div()
        .px(px(16.))
        .pt(px(5.))
        .pb(px(2.))
        .text_size(crate::system::fs(11.))
        .text_color(t.text_muted)
        .child(text)
}

/// Last activity: transcript update, then process activity, then creation.
fn activity_ms(s: &SessionInfo) -> u64 {
    s.updated_at_ms
        .or(s.last_active_at_ms)
        .map(|v| v.max(0) as u64)
        .or_else(|| created_ms(&s.session_id))
        .unwrap_or(0)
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

fn matches_query(s: &SessionInfo, q: &str) -> bool {
    session_title(s).to_lowercase().contains(q)
        || s.save_label.as_deref().is_some_and(|l| l.to_lowercase().contains(q))
        || s.working_dir.as_deref().is_some_and(|d| d.to_lowercase().contains(q))
}

/// Swarm agents reporting to each owner session.
fn agent_counts(sessions: &[SessionInfo]) -> std::collections::HashMap<String, usize> {
    let mut out = std::collections::HashMap::new();
    for s in sessions {
        if let Some(p) = &s.parent_session_id {
            *out.entry(p.clone()).or_insert(0) += 1;
        }
    }
    out
}

/// Sessions grouped by working directory, groups ordered by their latest activity.
fn group_by_dir(sessions: &[SessionInfo]) -> Vec<(Option<String>, Vec<&SessionInfo>)> {
    let mut groups: Vec<(Option<String>, Vec<&SessionInfo>)> = Vec::new();
    let mut ordered: Vec<&SessionInfo> = sessions.iter().filter(|s| s.parent_session_id.is_none()).collect();
    ordered.sort_by_key(|s| std::cmp::Reverse(activity_ms(s)));
    for s in ordered {
        let dir = s.working_dir.clone().filter(|d| !d.trim().is_empty());
        match groups.iter_mut().find(|(d, _)| *d == dir) {
            Some((_, rows)) => rows.push(s),
            None => groups.push((dir, vec![s])),
        }
    }
    groups
}

pub(super) fn session_title(s: &SessionInfo) -> String {
    if let Some(t) = s.title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        return t.to_string();
    }
    // `session_<name>_<millis>[_<hex>]` → "Name", like the TUI picker.
    s.session_id
        .strip_prefix("session_")
        .and_then(|rest| rest.split('_').next())
        .map(|name| {
            let mut c = name.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .unwrap_or_else(|| s.session_id.clone())
}

/// Desktop's `sidebar_session_meta`: "3m ago · 12k tok · 2 agents".
fn session_meta(s: &SessionInfo, now_ms: u64, agents: usize) -> Option<String> {
    let when = Some(activity_ms(s)).filter(|ms| *ms > 0).map(|ms| time_ago(ms, now_ms));
    let tokens = s.transcript_bytes.filter(|b| *b > 0).map(|b| estimated_tokens(b / 4));
    let agents = (agents > 0).then(|| format!("{agents} agent{}", if agents == 1 { "" } else { "s" }));
    let parts: Vec<String> = [when, tokens, agents].into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

pub(super) fn created_ms(session_id: &str) -> Option<u64> {
    session_id
        .split('_')
        .filter_map(|part| part.parse::<u64>().ok())
        .find(|v| (1_000_000_000_000..10_000_000_000_000).contains(v))
}

pub(super) fn time_ago(created_ms: u64, now_ms: u64) -> String {
    let seconds = now_ms.saturating_sub(created_ms) / 1_000;
    let minutes = seconds / 60;
    let hours = minutes / 60;
    let days = hours / 24;
    match () {
        _ if seconds < 60 => format!("{seconds}s ago"),
        _ if minutes < 60 => format!("{minutes}m ago"),
        _ if hours < 24 => format!("{hours}h ago"),
        _ if days < 7 => format!("{days}d ago"),
        _ if days < 30 => format!("{}w ago", days / 7),
        _ => format!("{}mo ago", days / 30),
    }
}

pub(super) fn estimated_tokens(tokens: u64) -> String {
    match tokens {
        t if t < 1_000 => format!("{t} tok"),
        t if t < 100_000 => format!("{:.1}k tok", t as f64 / 1_000.),
        t if t < 1_000_000 => format!("{}k tok", t / 1_000),
        t => format!("{:.1}M tok", t as f64 / 1_000_000.),
    }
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

    #[test]
    fn directory_selection_keeps_only_one_group_expanded() {
        let a = Some("/a".into());
        let b = Some("/b".into());
        assert!(DirectorySelection::Automatic.expanded(&a, true));
        assert!(!DirectorySelection::Automatic.expanded(&b, false));
        let selected = DirectorySelection::Expanded(b.clone());
        assert!(!selected.expanded(&a, true));
        assert!(selected.expanded(&b, false));
        assert!(!DirectorySelection::Collapsed.expanded(&a, true));
        assert!(DirectorySelection::Expanded(None).expanded(&None, false));
    }

    #[gpui::test]
    fn directory_headers_remain_visible_below_long_session_list(cx: &mut gpui::TestAppContext) {
        use super::super::{SafeArea, init};
        cx.update(init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut app = MobileApp::new_offline(SafeArea { top: 20., bottom: 0. }, window, cx);
            app.screen = Screen::Chat;
            app.device = Some((390., 844.));
            app.drawer_open = true;
            app.drawer_t = 1.;
            for (dir, count) in [("/a", 100), ("/b", 4), ("/c", 2)] {
                for index in 0..count {
                    app.session.session_list.push(serde_json::from_value(serde_json::json!({
                        "session_id": format!("{dir}-{index}"), "status": "idle",
                        "title": format!("Session {index}"), "working_dir": dir,
                    })).unwrap());
                }
            }
            app
        });
        for (width, height) in [(390., 844.), (320., 568.), (430., 932.)] {
            view.update(cx, |app, cx| { app.device = Some((width, height)); cx.notify(); });
            cx.simulate_resize(gpui::size(px(width), px(height)));
            cx.update(|window, cx| { window.draw(cx).clear(cx); });
            let account = cx.debug_bounds("drawer-account").unwrap();
            let expanded = cx.debug_bounds("drawer-directory-sessions-/a").unwrap();
            let b = cx.debug_bounds("drawer-directory-/b").unwrap();
            let c = cx.debug_bounds("drawer-directory-/c").unwrap();
            assert!(expanded.size.height > px(0.));
            assert!(expanded.bottom() <= b.top());
            assert!(b.bottom() <= c.top());
            assert!(c.bottom() <= account.top(), "directory headers must not disappear under the footer");
            assert!(cx.debug_bounds("drawer-directory-sessions-/b").is_none());
        }
        let b = cx.debug_bounds("drawer-directory-/b").unwrap();
        let (_, events) = crate::haptics::capture(|| cx.simulate_click(b.center(), gpui::Modifiers::default()));
        assert_eq!(events, [crate::haptics::Haptic::Selection]);
        cx.update(|window, cx| { window.draw(cx).clear(cx); });
        assert!(cx.debug_bounds("drawer-directory-sessions-/a").is_none());
        assert!(cx.debug_bounds("drawer-directory-sessions-/b").is_some());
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
        assert_eq!(estimated_tokens(1_234), "1.2k tok");
        assert_eq!(created_ms("session_fox_1700000000000_ab"), Some(1_700_000_000_000));
    }

    #[test]
    fn search_matches_title_label_and_dir() {
        let s: SessionInfo = serde_json::from_value(serde_json::json!({
            "session_id": "session_fox_1700000000000_ab",
            "status": "idle",
            "title": "Fix Turkey parser",
            "save_label": "Pinned Work",
            "working_dir": "/home/j/jcode-mobile",
        }))
        .expect("session json");
        for q in ["turkey", "pinned", "mobile"] {
            assert!(matches_query(&s, q), "{q}");
        }
        assert!(!matches_query(&s, "zebra"));
    }

    #[test]
    fn drawer_closes_past_threshold() {
        assert!(should_close_drawer(-0.31 * 300., 300.));
        assert!(!should_close_drawer(-0.29 * 300., 300.));
        assert!(!should_close_drawer(0., 300.));
    }
}
