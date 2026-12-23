//! Read-only, per-chat tool locations. Nothing in a name, message or model
//! response can route a request or cause the phone to contact a device.
use super::composer_context::{FONT_SIZE, line_height};
use super::*;
use crate::ink_border::Icon;
use jcode_mobile_core::{EnvironmentKind, EnvironmentState, ExecutionEnvironment, mobile_sync::SyncedSession};
use std::ops::Range;

fn live_chat(session: &SessionState, row: &SyncedSession) -> bool {
    session.session_id.as_ref() == Some(&row.session_id) && !row.session_id.trim().is_empty()
        && session.computer_draft.is_none()
        && matches!(session.phase, ConnectionPhase::Connected | ConnectionPhase::Provisioning { .. })
}

/// `Some([])` still supersedes the legacy executor label.
/// Don't borrow the active chat's facts for a parked or unbound editor.
pub(super) fn rows<'a>(
    session: &'a SessionState,
    computer: Option<&'a SyncedSession>,
) -> Option<&'a [ExecutionEnvironment]> {
    if let Some(row) = computer {
        return row.live_environments().filter(|_| live_chat(session, row));
    }
    session.session_id.as_deref().filter(|id| !id.trim().is_empty())?;
    if session.computer_draft.is_some() {
        return None;
    }
    // Retain history in the reducer on a transient disconnect, but don't
    // show it as an attached environment without a live link.
    session.execution_environments.as_deref().filter(|_| session.phase == ConnectionPhase::Connected)
}

fn status(state: EnvironmentState, words: bool) -> &'static str {
    match (state, words) {
        (EnvironmentState::Busy, true) => "Busy",
        (EnvironmentState::Idle, true) => "Idle",
        (EnvironmentState::Offline, true) => "Offline",
        (EnvironmentState::Busy, false) => "●",
        (EnvironmentState::Idle, false) => "○",
        (EnvironmentState::Offline, false) => "×",
    }
}

fn color(state: EnvironmentState, t: &Theme) -> Hsla {
    let (dark, light) = match state {
        EnvironmentState::Busy => (0x63e5ad, 0x006442),
        EnvironmentState::Idle => (0xadc0d4, 0x465b70),
        EnvironmentState::Offline => (0xff9a85, 0x9c3822),
    };
    gpui::rgb(if t.background.l < 0.5 { dark } else { light }).into()
}

fn details(rows: &[ExecutionEnvironment]) -> String {
    rows.iter()
        .map(|row| {
            let kind = if row.kind == EnvironmentKind::Device { "Device " } else { "" };
            format!("{kind}{}, {}", row.name, status(row.state, true))
        })
        .collect::<Vec<_>>()
        .join(". ")
}

const GAP: f32 = 12.;
const INNER: f32 = 3.;

/// A short device name and a state mark normally share the space with
/// the route. At minimum keep the mark and next-page arrow distinct.
pub(super) fn compact_width(em: f32, room: f32) -> f32 {
    let cell = em * 0.6;
    let short = (em * 1.35).ceil() + 2. * INNER + (6. * cell).ceil() + 3.;
    short.min((room / 2.).max(2. * cell.ceil() + INNER + 6.))
}

struct Layout {
    icon: f32,
    cell: f32,
    words: bool,
    numbered: bool,
    pages: Vec<Range<usize>>,
    available: f32,
}

impl Layout {
    // Wire names are ASCII and the bundled JetBrains Mono advances by 0.6em.
    fn width(&self, row: &ExecutionEnvironment) -> f32 {
        let cells = row.name.len() + status(row.state, self.words).chars().count();
        self.icon + 2. * INNER + (cells as f32 * self.cell).ceil() + 3.
    }

    fn total(&self, rows: &[ExecutionEnvironment]) -> f32 {
        rows.iter().map(|row| self.width(row) + GAP).sum::<f32>() - GAP
    }

    fn gap(&self) -> f32 {
        if self.numbered { GAP } else { INNER }
    }

    fn name(&self, row: &ExecutionEnvironment) -> String {
        if row.kind == EnvironmentKind::Sandbox
            && self.width(row) > self.available
            && let Some(number) = row.name.strip_prefix("Sandbox ")
        {
            // At the very largest Dynamic Type sizes the box already gives
            // the type. Keep the distinguishing number, not "Sandb…".
            return format!("#{number}");
        }
        row.name.clone()
    }

    fn fit(rows: &[ExecutionEnvironment], available: f32, em: f32) -> Self {
        let mut line = Self {
            icon: (em * 1.35).ceil(),
            cell: em * 0.6,
            words: true,
            numbered: true,
            pages: vec![],
            available,
        };
        // Keep the complete names before stepping down to distinct shapes.
        if line.total(rows) > available {
            line.words = false;
        }
        if rows.len() <= 1 || line.total(rows) <= available {
            line.pages.push(0..rows.len());
            return line;
        }
        // A horizontal drag already belongs to tab navigation. Page by tap
        // instead, reserving space for the largest possible page indicator.
        let digits = rows.len().to_string().len();
        let cells = (2 * digits + 2) as f32;
        line.numbered = available > line.icon + GAP + 2. * INNER + (cells + 4.) * line.cell + 6.;
        let pager = if line.numbered { cells } else { 1. };
        line.available = (available - line.gap() - (pager * line.cell).ceil() - 3.).max(0.);
        let mut start = 0;
        let mut used = 0.;
        for (index, row) in rows.iter().enumerate() {
            let width = line.width(row);
            if index > start && used + width > line.available {
                line.pages.push(start..index);
                start = index;
                used = 0.;
            }
            used += width + GAP;
        }
        line.pages.push(start..rows.len());
        line
    }
}

impl MobileApp {
    pub(super) fn composer_environments<'a>(
        &self,
        session: &'a SessionState,
        computer: Option<&'a SyncedSession>,
        preview_tab: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<&'a [ExecutionEnvironment]> {
        let Some(row) = computer else {
            // GPUI drops the subscription when this composer leaves the frame.
            // Neither a parked preview nor a sleeping workspace polls metadata.
            if preview_tab.is_none() && self.screen == Screen::Chat && !self.offline
                && session.phase == ConnectionPhase::Connected && session.computer_draft.is_none()
                && window.is_window_active()
                && let Some(link) = &self.connection
            {
                window.use_keyed_state(("composer-watch", session.connection_epoch), cx, |window, _| {
                    let show = link.watch_composer();
                    show(window.is_visible());
                    window.observe_window_visibility(move |visibility, _, _| show(visibility.is_visible()))
                });
            }
            return rows(session, None);
        };
        if self.shows_native_context(preview_tab.unwrap_or(self.active_tab)) {
            let now = sidebar::now_ms();
            let Some(end) = self.native_deadline(preview_tab.unwrap_or(self.active_tab), now)
                .filter(|_| !self.offline && live_chat(session, row)) else { return Some(&[]) };
            if preview_tab.is_none() {
                composer_context::expire_at("serverless-expiry", now, end, window, cx);
            }
            return Some(session.execution_environments.as_deref().unwrap_or_default());
        }
        let snapshot = row.live_environments();
        if snapshot.is_none() && !session_facts::live_legacy_sandbox(row) { return None; }
        let now = sidebar::now_ms();
        let Some(end) = self.computer_environments_until_ms(preview_tab.unwrap_or(self.active_tab))
            .filter(|end| *end > now && live_chat(session, row)) else {
            // Suppress a stale legacy label just like an empty report, without
            // changing the snapshot kept for recovery.
            return Some(&[]);
        };
        if preview_tab.is_none() {
            composer_context::expire_at("environments-expiry", now, end, window, cx);
        }
        snapshot
    }

    pub(super) fn render_environments(
        &self,
        rows: &[ExecutionEnvironment],
        preview: bool,
        available: f32,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (gpui::Stateful<gpui::Div>, f32) {
        let em = f32::from(crate::system::fs(FONT_SIZE));
        let mut layout = Layout::fit(rows, available, em);
        let width = layout.total(rows).min(available);
        let count = layout.pages.len();
        let pager = (count > 1 && !preview)
            .then(|| window.use_keyed_state(("execution-page", self.active_tab), cx, |_, _| 0usize));
        let page = pager.as_ref().map_or(0, |p| *p.read(cx) % count);
        let range = layout.pages[page].clone();
        let visible = &rows[range.clone()];
        // Paging can leave room for the full state on an otherwise tight line.
        if count > 1 {
            layout.words = true;
            layout.words = layout.total(visible) <= layout.available;
        }
        let spoken = details(visible);
        let prefix = if preview { "preview-" } else { "" };
        let mut strip = div()
            .id("chat-environments")
            .debug_selector(|| format!("{prefix}chat-environments"))
            .min_w_0()
            .w(px(width))
            .flex_none()
            .h(px(line_height()))
            .line_height(px(line_height()))
            .flex()
            .items_center()
            .gap(px(layout.gap()))
            .whitespace_nowrap()
            .overflow_hidden()
            .when(!preview && self.keyboard_up, |d| {
                d.on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            });
        if let Some(pager) = pager {
            let next = (page + 1) % count;
            let next_rows = &rows[layout.pages[next].clone()];
            let explain = (layout.total(next_rows) > layout.available).then(|| details(next_rows));
            strip = strip
                .cursor_pointer()
                .a11y_button(format!("Environments, page {} of {count}. {spoken}. Show next page", page + 1))
                .on_click(cx.listener(move |app, _, _, cx| {
                    pager.update(cx, |value, _| *value = next);
                    if let Some(text) = &explain { app.toast(text); }
                    cx.notify();
                }));
        } else if !preview && !layout.words {
            strip = strip.cursor_pointer().a11y_button(format!("Execution environments. {spoken}")).on_click(
                cx.listener(move |app, _, _, cx| {
                    app.toast(&spoken);
                    cx.notify();
                }),
            );
        } else if !preview {
            strip = strip.role(gpui::Role::Status).aria_label(format!("Execution environments. {spoken}"));
        }
        // Keep the state shape intact before fitting an icon or a name. Full
        // names and states remain available on tap and to screen readers.
        let side = layout.icon.min(layout.available - layout.cell.ceil() - INNER - 3.);
        let show_name = layout.available >= layout.icon + 2. * INNER + (3. * layout.cell).ceil() + 3.;
        for index in range {
            let row = &rows[index];
            let ink = color(row.state, t);
            let (icon, h) = match row.kind {
                EnvironmentKind::Sandbox => (Icon::Kernel { active: row.state != EnvironmentState::Offline }, side),
                EnvironmentKind::Device => (Icon::Svg("icons/laptop.svg"), side * 0.75),
            };
            let word = status(row.state, true);
            let chip = div()
                .debug_selector(|| format!("{prefix}environment-{index}-{word}"))
                .w(px(layout.width(row).min(layout.available)))
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(INNER))
                .overflow_hidden()
                .when(side >= 10., |d| d.child(crate::ink_border::ink_icon(icon, side, h, ink)))
                .when(show_name, |d| d.child(label(layout.name(row), t.text, FONT_SIZE).min_w_0().truncate()))
                .child(
                    label(status(row.state, layout.words), ink, FONT_SIZE)
                        .flex_none()
                        .font_weight(gpui::FontWeight::BOLD),
                );
            strip = strip.child(chip);
        }
        if count > 1 {
            let next = if layout.numbered { format!("{}/{count}→", page + 1) } else { "→".into() };
            strip = strip.child(
                label(next, t.text_secondary, FONT_SIZE)
                    .debug_selector(|| format!("{prefix}environments-page"))
                    .flex_none(),
            );
        }
        (strip, width)
    }
}

#[cfg(test)]
#[path = "composer_environments_tests.rs"]
mod tests;
