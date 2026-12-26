//! A single feed for the sliding (phone) and docked (tablet) sidebars.
//! Presence, ownership of an open tab, and active work are different things:
//! a parked history preview must not turn an old conversation into a live one.

use super::{created_ms, now_ms, session_title, time_ago};
use crate::app::session_facts::{Ink, Location, Machine, Runtime, clean};
use crate::app::{MobileApp, Screen, Workspace, a11y::A11yExt as _, composer_environments, label, synced_sessions::LIVE_FOR_MS};
use crate::ink_border::{Icon, ink_icon};
use crate::theme::Theme;
use gpui::{AnyElement, Context, SharedString, div, prelude::*, px, relative};
use jcode_mobile_core::{
    ConnectionPhase, SessionState, jcode_sdk::SessionInfo, mobile_sync::SyncedSession, todos,
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy)]
enum Source<'a> {
    Computer(&'a SyncedSession),
    Cloud(&'a SessionInfo),
    // An unlisted open conversation, including a new, not-yet-attached tab.
    Tab(u64, &'a SessionState),
}

type Tab<'a> = (u64, &'a SessionState);

struct Row<'a> {
    source: Source<'a>,
    tab: Option<Tab<'a>>,
    branch: Option<&'a str>,
    live: bool,
    working: bool,
    activity: Option<u64>,
}

struct Details<'a> {
    repo: String,
    machine: Machine<'a>,
    machine_until: Option<u64>,
    runtime: Option<Runtime>,
    edits: Option<(u64, u64)>,
}

fn timestamp(ms: Option<i64>) -> Option<u64> {
    ms.filter(|ms| *ms > 0).map(|ms| ms as u64)
}

impl<'a> Source<'a> {
    fn session_id(self) -> Option<&'a str> {
        match self {
            Self::Computer(s) => Some(&s.session_id),
            Self::Cloud(s) => Some(&s.session_id),
            Self::Tab(_, s) => s.session_id.as_deref(),
        }
    }

    fn title(self) -> String {
        match self {
            Self::Computer(s) => s.display_title(),
            Self::Cloud(s) => session_title(s),
            Self::Tab(_, s) => clean(s.session_title.as_deref())
                .unwrap_or("New session")
                .into(),
        }
    }

    fn matches(self, query: &str) -> bool {
        let contains = |s: &str| s.to_lowercase().contains(query);
        if query.is_empty()
            || self.session_id().is_some_and(contains)
            || contains(&self.title())
            || (query.starts_with('/') && contains(&self.details(None).repo))
        {
            return true;
        }
        match self {
            Self::Computer(s) => {
                let context = s.context.as_ref().filter(|_| s.can_message());
                [
                    s.host.as_deref(),
                    s.cwd.as_deref(),
                    context.and_then(|c| c.repo.as_deref()),
                    context.and_then(|c| c.execution_machine.as_deref()),
                ]
                .into_iter()
                .flatten()
                .any(contains)
            }
            Self::Cloud(s) => {
                s.save_label.as_deref().is_some_and(contains)
                    || s.working_dir.as_deref().is_some_and(contains)
            }
            Self::Tab(_, s) => s.computer_draft.as_deref().or(s.working_dir.as_deref()).is_some_and(contains)
                || (s.computer_draft.is_some() && s.selected_repo.as_deref().is_some_and(contains)),
        }
    }

    // Computer context has its own host and liveness checks. Never borrow a
    // Cloud checkout for a computer or infer a ref from a folder name.
    fn branch(self, tab: Option<Tab<'a>>) -> Option<&'a str> {
        if let Self::Computer(s) = self {
            return Some(&s.live_git()?.branch);
        }
        let (_, state) = tab?;
        if state.computer_draft.is_some() {
            return None;
        }
        let (cwd, branch) = state.git_branch.as_ref()?;
        if state.working_dir.as_ref() != Some(cwd)
            || matches!(self, Self::Cloud(s) if s.working_dir.as_ref().is_some_and(|d| d != cwd))
        {
            return None;
        }
        clean(Some(branch))
    }

    fn details(self, open: Option<&'a SessionState>) -> Details<'a> {
        let open = match self {
            Self::Tab(_, s) => Some(s),
            Self::Cloud(s) => open.filter(|state| state.session_id.as_ref() == Some(&s.session_id)),
            Self::Computer(_) => None,
        };
        let (location, edits) = match self {
            Self::Computer(s) => (
                Location::computer(s),
                s.edit_stats.map(|e| (e.added, e.removed)),
            ),
            Self::Cloud(s) => (
                Location::cloud(
                    Workspace::for_session(&s.session_id),
                    s.working_dir.as_deref(),
                    open.is_some_and(SessionState::sandbox_active),
                ),
                s.edit_stats.map(|e| (e.added, e.removed)),
            ),
            Self::Tab(_, s) => {
                let location = match s.computer_draft.as_deref() {
                    Some(host) => Location { repo: s.selected_repo.clone(), machine: Machine::Named(host), runtime: None },
                    None => Location::cloud(
                        s.cloud_workspace(),
                        s.repo_root.as_deref().or(s.working_dir.as_deref()),
                        s.sandbox_active(),
                    ),
                };
                (location, None)
            }
        };
        let report = open.filter(|s| s.cloud_workspace() == Workspace::Execution)
            .and_then(|s| composer_environments::rows(s, None));
        Details {
            repo: location.repo.unwrap_or_else(|| "No folder".into()),
            machine: report.map_or(location.machine, Machine::summary),
            machine_until: None,
            runtime: location.runtime,
            edits,
        }
    }
}

impl Row<'_> {
    fn details<'a>(&'a self, app: &'a MobileApp, now: u64) -> Details<'a> {
        let mut details = self.source.details(self.tab.map(|(_, state)| state));
        let Source::Computer(s) = self.source else { return details };
        if let Some((tab, state)) = self.tab.filter(|(tab, _)| app.shows_native_context(*tab)) {
            details.runtime = Some(Runtime::Serverless);
            details.machine_until = app.native_deadline(tab, now).filter(|_| !app.offline);
            details.machine = details.machine_until.and(state.execution_environments.as_deref())
                .map_or(Machine::Empty, Machine::summary);
            return details;
        }
        if details.runtime != Some(Runtime::Serverless) { return details; }
        // The open chat can have a newer snapshot than the sidebar catalog.
        // Never give either source extra lifetime just because it was drawn.
        let seen_until = app.synced.last_live(&s.session_id).map(|seen| seen.saturating_add(LIVE_FOR_MS));
        let catalog = seen_until.zip(s.live_environments());
        let chat = self.tab.and_then(|(id, state)| {
            let row = app.computer_session(id)?;
            if row.session_id != s.session_id || row.host != s.host { return None; }
            Some((app.computer_environments_until_ms(id)?, state, row))
        });
        let report = chat.and_then(|(end, state, row)| Some((end, composer_environments::rows(state, Some(row))?)));
        if let Some((end, rows)) = catalog.into_iter().chain(report).max_by_key(|(end, _)| *end) {
            details.machine = Machine::summary(rows);
            details.machine_until = Some(end);
        } else if details.machine == Machine::Sandbox {
            // Legacy selections are live indications, not the host's name.
            let local = chat.filter(|(_, _, row)| crate::app::session_facts::live_legacy_sandbox(row));
            details.machine_until = seen_until.max(local.map(|(end, _, _)| end));
            if details.machine_until.is_none() { details.machine = Machine::Empty; }
        }
        if details.machine_until.is_some_and(|end| end <= now) {
            details.machine = Machine::Empty;
            details.machine_until = None;
        }
        details
    }

    fn presence(&self, now: u64) -> String {
        if self.live {
            "Live".into()
        } else if let Some(time) = self.activity {
            time_ago(time, now)
        } else if self.source.session_id().is_none() {
            "New".into()
        } else {
            "Last active unknown".into()
        }
    }

    fn todo_dots(&self) -> Option<AnyElement> {
        use todos::Mark;
        // Only decode the displayed slice. Avoid rescanning the whole computer
        // inventory for each row, or replaying history for unmounted tabs.
        let state = self.tab.map(|(_, s)| s);
        let fallback;
        let snapshot = if let Some(snapshot) = state.and_then(|s| s.todo_state.as_ref()) {
            snapshot
        } else {
            fallback = state
                .map(|s| todos::from_transcript(&s.transcript))
                .filter(|s| !s.todos.is_empty())
                .or_else(|| match self.source {
                    Source::Computer(s) => s.todo_snapshot(),
                    _ => None,
                })?;
            &fallback
        };
        let board = todos::board(snapshot);
        if board.is_empty() {
            return None;
        }
        let pips = board.items().take(12).map(|item| {
            let (glyph, color) = match todos::mark(item) {
                Mark::Done => ("●", 0x64b464),
                Mark::Cancelled => ("✗", 0xbe6973),
                Mark::SelfActive => ("●", 0xffc864),
                Mark::Active => ("●", 0x6ea0f5),
                Mark::Blocked => ("⊘", 0xe1a55a),
                Mark::CompletelyBlocked => ("✋", 0xe1a55a),
                Mark::Open => ("○", 0x858594),
            };
            label(glyph, gpui::rgb(color).into(), 10.5).flex_none()
        });
        Some(
            div()
                .flex()
                .min_w_0()
                .overflow_hidden()
                .items_center()
                .gap(px(1.))
                .children(pips)
                .into_any_element(),
        )
    }
}

impl MobileApp {
    // An unsent draft stays in its open tab and is never written to history.
    // Preserve a way back to it even before an attach returns an ID.
    fn tab_has_work(&self, id: u64, state: &SessionState, cx: &gpui::App) -> bool {
        if state.is_processing || !state.transcript.is_empty() || !state.images.is_empty()
            || state.owns_recall()
        {
            return true;
        }
        if id == self.active_tab {
            !self.composer.read(cx).text().trim().is_empty()
                || !self.attach.pending.is_empty()
                || self.auto_send.is_some()
        } else {
            self.parked.iter().find(|p| p.id == id).is_some_and(|p| {
                !p.preview_composer.read(cx).text().trim().is_empty()
                    || !p.attachments.is_empty()
                    || p.auto_send.is_some()
            })
        }
    }

    fn drawer_rows(&self, query: &str, cx: &gpui::App) -> Vec<Row<'_>> {
        let tabs = self
            .tab_order
            .iter()
            .filter_map(|&id| self.tab_session(id).map(|s| (id, s)));
        let open: HashMap<_, _> = tabs
            .clone()
            .filter_map(|tab| Some((tab.1.session_id.as_deref()?, tab)))
            .collect();
        let mut seen = HashSet::new();
        let mut rows = Vec::new();
        // Prefer computer inventory over a matching cloud placeholder, exactly
        // as the resume path does. Save labels and repo names only affect search.
        let computers = self
            .synced
            .sessions
            .iter()
            .filter(|s| s.can_transfer())
            .map(Source::Computer);
        let computer_tabs = tabs
            .clone()
            .filter_map(|(id, _)| self.computer_session(id))
            .map(Source::Computer);
        // Unlike the directory picker, resuming a session is not restricted to
        // the current workspace. Its ID determines which environment to open.
        let cloud = std::iter::once(&self.session)
            .chain(self.parked.iter().map(|p| &p.session))
            .flat_map(|s| &s.session_list)
            .map(Source::Cloud);
        let unlisted = tabs
            .filter(|(id, s)| self.tab_has_work(*id, s, cx))
            .map(|(id, s)| Source::Tab(id, s));
        for source in computers.chain(computer_tabs).chain(cloud).chain(unlisted) {
            if let Some((host, path)) = &self.synced.folder_scope {
                let Source::Computer(s) = source else { continue };
                if !s.can_transfer() || clean(s.host.as_deref()) != Some(host.as_str())
                    || crate::app::recent_dirs::folder(s.cwd.as_deref()) != Some(path.as_str())
                {
                    continue;
                }
            }
            let id = source.session_id();
            // Skip blanks before deduplication: a stale zero-count placeholder
            // must not hide a real tab or a populated catalog from another source.
            if matches!(source, Source::Computer(s) if !s.has_history())
                || matches!(source, Source::Cloud(s) if !jcode_mobile_core::startup_sessions::has_history(s))
                || id.is_some_and(|id| id.trim().is_empty() || !seen.insert(id))
                || matches!(source, Source::Cloud(s) if s.archived || s.parent_session_id.is_some())
            {
                continue;
            }
            let tab = match source {
                Source::Tab(id, state) => Some((id, state)),
                _ => id.and_then(|id| open.get(id).copied()),
            };
            // A newly bound computer can still report zero messages. Only
            // the open tab's unsent work qualified it for this list, but its
            // verified computer still owns the location and search terms.
            let source = match source {
                Source::Tab(tab, _) => self.computer_session(tab)
                    .filter(|s| Some(s.session_id.as_str()) == id)
                    .map_or(source, Source::Computer),
                _ => source,
            };
            let hosted = tab.is_some_and(|(tab, _)| self.shows_native_context(tab));
            let branch = source.branch(tab).filter(|_| !hosted);
            if !source.matches(query) && !branch.is_some_and(|b| b.to_lowercase().contains(query)) {
                continue;
            }
            let processing = tab.is_some_and(|(_, s)| s.is_processing);
            let connected = tab.is_some_and(|(_, s)| s.phase == ConnectionPhase::Connected);
            let (live, working, activity) = match source {
                Source::Computer(s) => {
                    let live = if hosted {
                        tab.and_then(|(tab, _)| self.computer_session(tab)).is_some_and(SyncedSession::can_message)
                    } else { s.can_message() };
                    let updated = timestamp(s.updated_at_ms);
                    // Older sync servers don't expose the last heartbeat time.
                    // Prefer observed presence to a possibly much older message.
                    let activity = if live {
                        updated
                    } else {
                        updated.max(self.synced.last_live(&s.session_id))
                    };
                    (live, if hosted { processing } else { live && s.busy }, activity)
                }
                Source::Cloud(s) => {
                    let working = processing || s.status == "running";
                    (
                        working || connected || s.user_connected,
                        working,
                        timestamp(s.last_active_at_ms).or_else(|| timestamp(s.updated_at_ms)),
                    )
                }
                Source::Tab(..) => (processing || connected, processing, None),
            };
            rows.push(Row {
                source,
                tab,
                branch,
                live,
                working,
                activity: activity.or_else(|| id.and_then(created_ms)),
            });
        }
        rows.sort_by_key(|row| std::cmp::Reverse((row.live, row.activity)));
        rows
    }

    pub(in crate::app) fn render_session_list(
        &mut self,
        t: &Theme,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if let Some(start) = self.drawer_tab_swipe.as_ref().and_then(|s| s.returning) {
            if start.elapsed() >= crate::swipe::SETTLE {
                self.drawer_tab_swipe = None;
            } else {
                window.request_animation_frame();
            }
        }
        let query = self.drawer_search.read(cx).text().trim().to_lowercase();
        let rows = self.drawer_rows(&query, cx);
        // Never hide live work behind older history. Filter the full catalog,
        // not just the pages that happened to be visible before a search.
        let limit = if query.is_empty() {
            rows.partition_point(|s| s.live)
                .saturating_add(self.synced.visible_limit())
        } else {
            rows.len()
        };
        let mut list = div()
            .id("drawer-overview")
            .debug_selector(|| "drawer-overview".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.drawer_scroll)
            .flex()
            .flex_col()
            .py(px(5.))
            .when(query.is_empty() && self.synced.folder_scope.is_none(), |d| d.child(self.drawer_accounts(t, cx)));
        if rows.is_empty() && !self.synced.loading {
            let text = if self.synced.folder_scope.is_some() {
                "No chats in this folder"
            } else if !query.is_empty() {
                "No matching sessions"
            } else if self.session.phase == ConnectionPhase::Connected {
                "No sessions yet"
            } else {
                "Sessions appear once connected."
            };
            list = list.child(label(text, t.text_secondary, 12.).px(px(16.)).py(px(12.)));
        }
        let now = now_ms();
        let mut deadline = u64::MAX;
        for row in rows.iter().take(limit) {
            let details = row.details(self, now);
            if let Some(end) = details.machine_until {
                deadline = deadline.min(end);
            }
            list = list.child(self.render_drawer_row(row, details, now, t, cx));
            if let Source::Computer(s) = row.source {
                list = list.children(self.drawer_continuation(s, t, cx));
            }
        }
        // One timer for the visible list, including an idle docked sidebar.
        if deadline != u64::MAX {
            crate::app::composer_context::expire_at("drawer-environments-expiry", now, deadline, window, cx);
        }
        if rows.len() > limit {
            list = list.child(
                div()
                    .id("drawer-see-more")
                    .debug_selector(|| "drawer-see-more".into())
                    .a11y_text_button()
                    .flex_none()
                    .min_h(px(44.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(label(
                        format!("Show older sessions ({})", rows.len() - limit),
                        t.text_secondary,
                        12.,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.synced.visible_pages = this.synced.visible_pages.saturating_add(1);
                        crate::haptics::play(crate::haptics::Haptic::Selection);
                        cx.notify();
                    })),
            );
        }
        div()
            .id("drawer-sessions")
            .debug_selector(|| "drawer-sessions".into())
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(list)
            .children(self.drawer_sync_status(t, window, cx))
    }

    fn render_drawer_row(
        &self,
        row: &Row<'_>,
        details: Details<'_>,
        now: u64,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selector = match row.source {
            Source::Computer(s) => format!("drawer-local-session-{}", s.session_id),
            Source::Cloud(s) => format!("drawer-session-{}", s.session_id),
            Source::Tab(tab, _) => format!("drawer-tab-{tab}"),
        };
        let sid = row.source.session_id().map(str::to_owned);
        let tab = row.tab.map(|(id, _)| id);
        let selected = tab == Some(self.active_tab);
        let closable = tab.filter(|_| self.tab_order.len() > 1);
        let swipe = self.drawer_tab_swipe.as_ref().filter(|s| Some(s.tab) == closable);
        let reveal = swipe.map_or(0., super::TabSwipe::reveal);
        let title = row.source.title().replace(['\n', '\r'], " ");
        let ink = Ink::new(t, details.runtime);
        let when = row.presence(now);
        let line = || {
            div()
                .w_full()
                .flex()
                .items_center()
                .min_w_0()
                .gap(px(6.))
                .whitespace_nowrap()
                .overflow_hidden()
        };
        // Truncate inside the final flex cell, not at an intrinsic glyph width.
        let field = |value: gpui::Div| {
            div()
                .flex()
                .flex_col()
                .items_start()
                .min_w_0()
                .child(value.max_w_full().truncate())
        };
        let heading = line()
            .when(row.working, |d| {
                d.child(crate::ink_border::ink_spinner(14., t.text_strong))
            })
            .child(
                field(
                    label(
                        title.clone(),
                        if row.live || selected {
                            t.text_strong
                        } else {
                            t.text
                        },
                        14.,
                    )
                    .font_weight(gpui::FontWeight::MEDIUM),
                )
                .flex_1(),
            )
            .when(tab.is_some() && !selected, |d| {
                d.child(label("Open", t.text_muted, 11.).flex_none())
            });
        // Keep the path and runtime legible on small phones and with larger
        // type. The status line has room for counters without adding a row.
        let edits = details.edits.map(|(added, removed)| {
            div().ml_auto().flex().flex_none().gap(px(2.))
                .text_size(crate::system::fs(11.))
                .child(div().text_color(t.ok).child(format!("+{added}")))
                .child(div().text_color(t.error).child(format!("−{removed}")))
        });
        let compact = row.branch.is_some() || self.drawer_width() < 310. || crate::system::text_scale() > 1.1
            || details.edits.is_some_and(|(a, b)| a >= 1000 || b >= 1000);
        let mut meta = line()
            .gap(px(2.))
            .text_color(t.text_secondary)
            .text_size(crate::system::fs(11.))
            .child(field(
                div().text_color(ink.repo).child(details.repo.clone()),
            ))
            .when_some(row.branch, |d, branch| {
                let color = crate::app::git_info::ref_color();
                d.child(crate::ink_border::ink_icon("icons/git-branch.svg", 12., 12., color))
                    .child(field(div().text_color(color).child(branch.to_owned()))
                        .debug_selector(|| "drawer-branch".into())
                        .max_w(relative(0.36)))
            })
            .child("·")
            .child(match details.machine.icon() {
                icon @ Icon::Kernel { active } => {
                    let side = (f32::from(crate::system::fs(11.)) * 1.3).clamp(16., 28.);
                    let color = if active { ink.machine } else { t.text_secondary };
                    div().flex_none().size(px(side)).child(ink_icon(icon, side, side, color))
                }
                Icon::Svg(_) => field(div().text_color(ink.machine).child(details.machine.label().to_owned()))
                    .flex_shrink(0.5),
            })
            .when_some(details.runtime, |d, runtime| {
                d.child("·").child(
                    field(div().text_color(ink.runtime).child(runtime.label())).flex_shrink(0.3),
                )
            });
        let mut status = line()
            .gap(px(10.))
            .child(
                label(
                    when.clone(),
                    if row.live { t.ok } else { t.text_secondary },
                    11.,
                )
                .flex_none(),
            )
            .children(row.todo_dots());
        if compact {
            status = status.children(edits);
        } else {
            meta = meta.children(edits);
        }
        let mut description = format!("{title}, {}", details.repo);
        if let Some(branch) = row.branch {
            description.push_str(&format!(", branch {branch}"));
        }
        description.push_str(&format!(", {}", details.machine.label()));
        if let Some(runtime) = details.runtime {
            description.push_str(&format!(", {}", runtime.label()));
        }
        description.push_str(&format!(", {when}"));
        if row.working {
            description.push_str(", working");
        }
        if let Some((added, removed)) = details.edits {
            description.push_str(&format!(", {added} added, {removed} removed"));
        }
        if tab.is_some() {
            description.push_str(if selected { ", current tab" } else { ", open tab" });
        }
        if closable.is_some() {
            description.push_str(", swipe left to close tab");
        }
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .a11y_button(description)
            .relative()
            .overflow_hidden()
            .mx(px(5.))
            .flex_none()
            .min_h(px(64.))
            .flex()
            .items_center()
            .rounded(px(10.))
            .cursor_pointer()
            .when(selected, |d| d.bg(t.surface_elevated))
            .active(|d| d.bg(t.surface))
            .when_some(closable, |d, id| {
                d.on_scroll_wheel(cx.listener(move |this, ev, window, cx| {
                    this.begin_drawer_tab_swipe(id, ev, window, cx);
                }))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.screen = Screen::Chat;
                if let Some(id) = tab {
                    if this.computer_session(id).is_some() && let Some(sid) = &sid
                        && this.route_known_local_chat(sid, None, cx)
                    {
                        return;
                    }
                    if id != this.active_tab {
                        this.focus_tab(id, cx);
                    }
                    this.close_drawer(cx);
                } else if let Some(sid) = &sid {
                    this.drawer_open_session(sid.clone(), cx);
                }
            }))
            .child(
                div()
                    .relative()
                    .left(px(-reveal))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .line_height(relative(1.22))
                    .px(px(8.))
                    .py(px(9.))
                    .child(heading)
                    .child(meta)
                    .child(status),
            )
            .when(reveal > 0., |d| {
                let ready = reveal >= super::TAB_CLOSE && swipe.is_some_and(|s| s.returning.is_none());
                d.child(
                    div()
                        .debug_selector(|| "drawer-close-cue".into())
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .w(px(reveal))
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(if ready { t.error } else { t.error.opacity(0.15) })
                        .when(reveal >= 48., |d| {
                            let size = f32::from(crate::system::fs(12.));
                            let text = if reveal >= 6. * size { "Close tab" } else { "Close" };
                            d.child(label(text, if ready { t.background } else { t.error }, 12.)
                                .max_w_full().truncate())
                        }),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Machine, Runtime};
    use crate::app::navigation_coverage::mount;
    use serde_json::json;

    #[gpui::test]
    fn folder_chats_isolate_computer_history_and_restore_all_chats(cx: &mut gpui::TestAppContext) {
        use crate::app::navigation_coverage::{draw, tap};
        use gpui::px;
        let (view, cx) = mount(cx);
        for width in [390., 1024.] {
            cx.simulate_resize(gpui::size(px(width), px(844.)));
            cx.update(|window, cx| view.update(cx, |app, cx| {
                app.device = Some((width, 844.));
                app.synced.sessions = serde_json::from_value(json!([
                    {"session_id":"match","source":"local","host":"Desktop","cwd":"/repo"},
                    {"session_id":"match","source":"local","host":" Mac ","cwd":" /repo/// ","message_count":2},
                    {"session_id":"other","source":"local","host":"mac","cwd":"/repo"},
                    {"session_id":"nested","source":"local","host":"Mac","cwd":"/repo/sub"},
                    {"session_id":"empty","source":"local","host":"Mac","cwd":"/repo","message_count":0}
                ])).unwrap();
                app.session.session_list = serde_json::from_value(json!([
                    {"session_id":"cloud","status":"idle","working_dir":"/repo"}
                ])).unwrap();
                let tab = app.active_tab;
                app.composer.update(cx, |i, cx| i.set_text("draft", cx));
                app.drawer_search.update(cx, |i, cx| i.set_text("other", cx));
                app.drawer_scroll.set_offset(gpui::point(px(0.), px(-80.)));
                app.open_folder_chats(" Mac".into(), "/repo/".into(), window, cx);
                assert_eq!(app.active_tab, tab);
                assert_eq!(app.composer.read(cx).text(), "draft");
                assert!(app.drawer_search.read(cx).text().is_empty());
                assert_eq!(app.drawer_scroll.offset().y, px(0.));
                assert_eq!(app.drawer_open, width == 390.);
                app.drawer_t = if app.drawer_open { 1. } else { 0. };
                let rows = app.drawer_rows("", cx);
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].source.session_id(), Some("match"));
            }));
            draw(cx);
            assert!(cx.debug_bounds("drawer-local-session-match").is_some());
            tap(cx, "drawer-all-chats");
            draw(cx);
            assert!(cx.debug_bounds("drawer-search-input").is_some());
            assert!(cx.debug_bounds("drawer-local-session-other").is_some());
            cx.update(|window, cx| view.update(cx, |app, cx| {
                app.open_folder_chats("Mac".into(), "/repo".into(), window, cx);
                app.close_drawer(cx);
                assert!(app.synced.folder_scope.is_none());
            }));
        }
    }

    #[gpui::test]
    fn execution_snapshot_does_not_use_the_publishing_computer_as_an_executor(cx: &mut gpui::TestAppContext) {
        let (view, cx) = mount(cx);
        let row = |rows| serde_json::from_value(json!({
            "session_id":"source", "source":"local", "host":"Publisher", "live":true,
            "context":{"runtime":"serverless", "execution_machine":"sandbox", "execution_environments":rows}
        })).unwrap();
        let idle = json!({"kind":"sandbox", "name":"Sandbox 1", "state":"idle"});
        let offline = json!({"kind":"sandbox", "name":"Sandbox 2", "state":"offline"});
        let busy = json!({"kind":"device", "name":"box", "state":"busy"});
        view.update(cx, |app, cx| {
            for (snapshot, machine) in [
                (json!([]), Machine::Empty),
                (json!([offline]), Machine::Empty),
                (json!([offline, idle]), Machine::Sandbox),
                (json!([idle, busy]), Machine::Named("box")),
            ] {
                app.synced.replace_sessions(vec![row(snapshot)]);
                let observed = app.synced.last_live("source").unwrap();
                let rows = app.drawer_rows("", cx);
                let live = rows[0].details(app, observed);
                assert_eq!(live.machine, machine);
                assert_eq!(live.machine_until, Some(observed + super::LIVE_FOR_MS));
                let expired = rows[0].details(app, observed + super::LIVE_FOR_MS);
                assert_eq!(expired.machine, Machine::Empty);
                assert_eq!(expired.machine_until, None);
            }
        });
    }

    #[gpui::test]
    fn active_chat_cannot_lend_its_sandbox_to_a_changed_runtime_or_host(cx: &mut gpui::TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            let row = |host: &str, runtime: &str| serde_json::from_value::<super::SyncedSession>(json!({
                "session_id":"source", "source":"local", "host":host, "live":true,
                "context":{"runtime":runtime}
            })).unwrap();
            let mut chat = row("Publisher", "serverless");
            chat.context.as_mut().unwrap().execution_environments = Some(serde_json::from_value(json!([
                {"kind":"sandbox", "name":"Sandbox 1", "state":"busy"}
            ])).unwrap());
            app.open_local_chat(chat, None, cx);
            for (host, runtime, machine) in [
                ("Publisher", "serverless", Machine::Sandbox),
                ("Other", "serverless", Machine::Named("Other")),
                ("Publisher", "local", Machine::Named("Publisher")),
            ] {
                app.synced.replace_sessions(vec![row(host, runtime)]);
                let rows = app.drawer_rows("", cx);
                assert_eq!(rows[0].details(app, super::now_ms()).machine, machine);
            }
        });
    }

    #[test]
    fn catalog_never_borrows_another_tabs_sandbox() {
        use super::Source;
        let live = crate::app::session_facts::sandbox_session("session_exec-live");
        let row = |id| serde_json::from_value(json!({"session_id": id, "status":"running"})).unwrap();
        let same = row("session_exec-live");
        let other = row("session_exec-other");
        assert_eq!(Source::Cloud(&same).details(None).machine, Machine::Empty);
        assert_eq!(Source::Cloud(&other).details(Some(&live)).machine, Machine::Empty);
        assert_eq!(Source::Cloud(&same).details(Some(&live)).machine, Machine::Sandbox);
        assert_eq!(Source::Tab(1, &live).details(None).machine, Machine::Sandbox);
    }

    #[gpui::test]
    fn pending_computer_tab_never_borrows_cloud_metadata(cx: &mut gpui::TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.session.computer_draft = Some("Laptop".into());
            app.session.working_dir = Some("/old".into());
            app.session.git_branch = Some(("/old".into(), "stale".into()));
            assert!(app.drawer_rows("laptop", cx).is_empty(), "keep blank tabs out of history");
            app.composer.update(cx, |i, cx| i.set_text("draft", cx));
            assert!(app.drawer_rows("old", cx).is_empty());
            let rows = app.drawer_rows("laptop", cx);
            assert_eq!(rows.len(), 1);
            let details = rows[0].details(app, super::now_ms());
            assert_eq!(details.machine, Machine::Named("Laptop"));
            assert_eq!(details.repo, "No folder");
            assert_eq!(details.runtime, None);
            assert_eq!(rows[0].branch, None);
            app.session.selected_repo = Some("/studio".into());
            let rows = app.drawer_rows("studio", cx);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].details(app, super::now_ms()).repo, "/studio");
        });
    }

    #[gpui::test]
    fn empty_computer_chat_with_unsent_work_keeps_its_destination(cx: &mut gpui::TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            let child = serde_json::from_value(json!({
                "session_id":"new-child", "source":"local", "host":"Laptop", "live":true,
                "cwd":"/work/studio", "message_count":0
            })).unwrap();
            app.open_local_chat(child, None, cx);
            let tab = app.active_tab;
            assert!(app.drawer_rows("", cx).is_empty());
            app.composer.update(cx, |i, cx| i.set_text("keep typing", cx));
            app.new_tab(cx);
            let rows = app.drawer_rows("laptop", cx);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].tab.unwrap().0, tab);
            let details = rows[0].details(app, super::now_ms());
            assert_eq!(details.machine, Machine::Named("Laptop"));
            assert_eq!(details.repo, "/studio");
            assert_eq!(details.runtime, None);
        });
    }

    #[gpui::test]
    fn drawer_branches_follow_their_checkout_not_the_active_tab(cx: &mut gpui::TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.session.session_list = serde_json::from_value(json!([
                {"session_id":"cloud", "status":"idle", "working_dir":"/repo"},
                {"session_id":"closed", "status":"idle", "working_dir":"/repo"}
            ])).unwrap();
            app.session.session_id = Some("cloud".into());
            app.session.git_branch = Some(("/repo".into(), "fix/Sidebar".into()));
            app.new_tab(cx);
            app.synced.sessions = serde_json::from_value(json!([{
                "session_id":"desk", "source":"local", "host":"laptop", "live":true,
                "context":{"execution_machine":"laptop", "repo":"repo", "runtime":"local",
                    "git":{"branch":"release/chat", "changed":1, "untracked":0, "ahead":0, "behind":0}}
            }])).unwrap();
            let rows = app.drawer_rows("sidebar", cx);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].branch, Some("fix/Sidebar"));
            assert_eq!(rows[0].tab.unwrap().0, 0);
            assert_eq!(app.drawer_rows("release", cx)[0].branch, Some("release/chat"));
            app.synced.sessions[0].live = false;
            assert!(app.drawer_rows("release", cx).is_empty());
            app.synced.sessions[0].live = true;
            app.synced.sessions[0].host = Some("unrelated".into());
            assert!(app.drawer_rows("release", cx).is_empty());
            app.parked[0].session.working_dir = Some("/different".into());
            assert!(app.drawer_rows("sidebar", cx).is_empty());
        });
    }

    #[gpui::test]
    fn drawer_branch_fits_second_line_on_small_phones(cx: &mut gpui::TestAppContext) {
        use crate::app::navigation_coverage::{draw, drawer};
        use gpui::{px, size};
        let _settings = crate::system::settings_fixture(1.3, false, false);
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.device = Some((320., 720.));
            app.synced.sessions = serde_json::from_value(json!([{
                "session_id":"desk", "source":"local", "host":"laptop", "live":true,
                "context":{"execution_machine":"laptop", "repo":"long-project-name", "runtime":"serverless",
                    "git":{"branch":"feature/a-very-long-branch-which-must-not-wrap", "changed":1,
                        "untracked":0, "ahead":0, "behind":0}}, "edit_stats":{"added":5321,"removed":135}
            }])).unwrap();
            cx.notify();
        });
        cx.simulate_resize(size(px(320.), px(720.)));
        drawer(&view, cx);
        draw(cx);
        let row = cx.debug_bounds("drawer-local-session-desk").unwrap();
        let branch = cx.debug_bounds("drawer-branch").unwrap();
        assert!(branch.size.width >= px(30.) && row.intersect(&branch) == branch, "{row:?} {branch:?}");
        assert!((row.center().y - branch.center().y).abs() < px(6.), "{row:?} {branch:?}");
        view.update(cx, |app, cx| {
            app.synced.sessions[0].live = false;
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("drawer-branch").is_none());
    }

    #[gpui::test]
    fn drawer_interleaves_repos_and_workspaces_by_activity(cx: &mut gpui::TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.session.session_list = serde_json::from_value(json!([
                {"session_id":"old", "status":"idle", "working_dir":"/a", "saved":true, "save_label":"pinned", "last_active_at_ms":60000, "updated_at_ms":300000},
                {"session_id":"new", "status":"idle", "working_dir":"/a", "last_active_at_ms":180000},
                {"session_id":"agent", "status":"running", "parent_session_id":"new"},
                {"session_id":"hidden", "status":"idle", "archived":true}
            ])).unwrap();
            app.session.session_id = Some("old".into());
            app.new_tab(cx);
            app.session.session_id = Some("session_exec-middle".into());
            app.session.session_list = serde_json::from_value(json!([
                {"session_id":"session_exec-middle", "status":"idle", "working_dir":"/z", "updated_at_ms":120000}
            ])).unwrap();
            let rows = app.drawer_rows("", cx);
            assert_eq!(rows.iter().map(|row| row.source.session_id().unwrap()).collect::<Vec<_>>(),
                ["new", "session_exec-middle", "old"]);
            assert_eq!(rows[1].details(app, super::now_ms()).machine, Machine::Empty);
            assert_eq!(rows[2].presence(240000), "3m ago");
            assert_eq!(app.drawer_rows("pinned", cx).len(), 1);
            assert_eq!(app.drawer_rows("/a", cx).len(), 2);
        });
    }

    #[gpui::test]
    fn drawer_separates_executor_runtime_and_presence(cx: &mut gpui::TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.synced.sessions = serde_json::from_value(json!([
                {"session_id":"work", "source":"local", "host":"laptop", "cwd":"/src/subdir", "live":true, "busy":true,
                 "context":{"execution_machine":"buildbox", "runtime":"serverless", "repo":"widgets"},
                 "edit_stats":{"added":42, "removed":7}},
                {"session_id":"idle", "source":"local", "busy":true, "updated_at_ms":1000}
            ])).unwrap();
            app.session.session_list = serde_json::from_value(json!([
                {"session_id":"work", "status":"idle"}
            ])).unwrap();
            let rows = app.drawer_rows("", cx);
            assert_eq!(rows.len(), 2);
            let details = rows[0].details(app, super::now_ms());
            assert_eq!((details.repo.as_str(), details.machine, details.runtime), ("/widgets", Machine::Named("buildbox"), Some(Runtime::Serverless)));
            assert_eq!(details.edits, Some((42, 7)));
            assert!(rows[0].working && rows[0].presence(61000) == "Live");
            assert!(!rows[1].working && rows[1].presence(61000) == "1m ago");
            assert_eq!(app.drawer_rows("buildbox", cx).len(), 1);
            assert_eq!(app.drawer_rows("/widgets", cx).len(), 1);
        });
    }

    #[gpui::test]
    fn drawer_omits_empty_sessions_without_losing_real_drafts_or_older_rows(
        cx: &mut gpui::TestAppContext,
    ) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.synced.sessions = serde_json::from_value(json!([
                {"session_id":"empty","source":"local","title":"Empty","message_count":0,"transcript_bytes":1800,"live":true},
                {"session_id":"history","source":"local","message_count":0},
                {"session_id":"picture","source":"local","message_count":1,"live":true},
                {"session_id":"legacy","source":"local"}
            ])).unwrap();
            app.session.session_list = serde_json::from_value(json!([
                {"session_id":"blank","status":"attached"},
                {"session_id":"history","status":"idle","transcript_bytes":123}
            ])).unwrap();
            app.session.session_id = Some("blank".into());
            app.new_tab(cx);
            assert_eq!(app.drawer_rows("", cx).len(), 3);
            assert!(app.drawer_rows("empty", cx).is_empty());
            assert_eq!(app.drawer_rows("history", cx).len(),1);
            assert!(app.drawer_rows("picture", cx)[0].details(app, super::now_ms()).runtime.is_none());
            app.composer.update(cx, |text,cx|text.set_text("Draft", cx));
            assert_eq!(app.drawer_rows("", cx).len(), 4);
            app.focus_tab(0,cx);
            assert_eq!(app.drawer_rows("", cx).len(), 4);
            app.close_tab(1,cx);
            assert_eq!(app.drawer_rows("", cx).len(), 3);
        });
    }
}
