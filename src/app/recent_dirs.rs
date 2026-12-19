//! Empty-session quick nav: resume recent/live conversations or start in a
//! recently used cloud directory.

use crate::ink_border::InkBorder;
use gpui::{AnyElement, Context, Window, div, prelude::*, px};
use jcode_mobile_core::Request;
use jcode_mobile_core::jcode_sdk::SessionInfo;

use super::MobileApp;
use super::a11y::A11yExt as _;
use crate::theme::Theme;

const MAX_DIRS: usize = 5;

impl MobileApp {
    /// Ask once per connected session for the session list the dirs come from.
    pub(super) fn ensure_recent_dirs(&mut self) {
        let Some(id) = self.session.session_id.clone() else { return };
        if self.recent_dirs_asked.as_deref() == Some(id.as_str()) {
            return;
        }
        self.recent_dirs_asked = Some(id);
        self.send(|id| Request::ListSessions { id });
    }

    /// Fresh session in `dir`, replacing the current (still empty) one.
    fn start_in_dir(&mut self, dir: String, workspace: super::Workspace, cx: &mut Context<Self>) {
        crate::haptics::play(crate::haptics::Haptic::Selection);
        if let Some(c) = self.connection.take() {
            c.stop();
        }
        let list = std::mem::take(&mut self.session.session_list);
        self.session = Default::default();
        self.session.session_list = list;
        self.session.working_dir = Some(dir.clone());
        self.open_cloud_connection(None, Some(dir), None, false, workspace, cx);
        cx.notify();
    }

    /// Open the directory sheet from the composer's location label.
    pub(super) fn open_dir_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.dir_picker {
            crate::haptics::play(crate::haptics::Haptic::Light);
        }
        self.ensure_recent_dirs();
        let current = self.session.working_dir.clone().unwrap_or_default();
        self.dir_input.update(cx, |t, cx| t.set_text(current, cx));
        self.dir_picker = true;
        window.blur(cx);
        cx.notify();
    }

    /// Move to `dir`. A session's working dir is fixed once it starts, so an
    /// empty tab restarts there and a tab with history opens a new tab instead
    /// of discarding the conversation.
    pub(super) fn change_dir(&mut self, dir: String, cx: &mut Context<Self>) {
        self.change_dir_on_workspace(dir, self.directory_workspace(), cx);
    }

    fn change_dir_on_workspace(&mut self, dir: String, workspace: super::Workspace, cx: &mut Context<Self>) {
        let dir = dir.trim().to_string();
        if dir.is_empty() {
            cx.notify();
            return;
        }
        self.dir_picker = false;
        let same = self.session.working_dir.as_deref().map(|d| d.trim_end_matches('/')) == Some(dir.trim_end_matches('/'));
        if same {
            cx.notify();
        } else if self.session.transcript.is_empty() {
            self.start_in_dir(dir, workspace, cx);
        } else {
            self.new_tab_on_workspace(Some(dir), workspace, cx);
        }
    }

    /// Bottom sheet: a path field plus recent cloud dirs.
    pub(super) fn render_dir_picker(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        // A directory offered before admission is tied to the catalog that
        // supplied it, not necessarily the account's newly chosen default.
        let list = self.cloud_catalog(&self.session);
        let workspace = list.first().map(|s| super::Workspace::for_session(&s.session_id))
            .unwrap_or_else(|| self.directory_workspace());
        let dirs = recent_dirs(list);
        let current = self.session.working_dir.as_deref().map(|d| d.trim_end_matches('/').to_string());
        let mut rows = div().flex().flex_col().gap(px(2.));
        for (i, dir) in dirs.into_iter().enumerate() {
            let selected = current.as_deref() == Some(dir.trim_end_matches('/'));
            let (name, parent) = crate::labels::cloud_location(Some(&dir));
            rows = rows.child(
                super::picker_row(("dir", i), name, parent.unwrap_or_default(), selected, true, t)
                    .debug_selector(move || format!("dir-row-{i}"))
                    .on_click(cx.listener(move |this, _, _, cx| this.change_dir_on_workspace(dir.clone(), workspace, cx))),
            );
        }
        let note = if self.session.transcript.is_empty() {
            "Restarts this tab in the chosen directory."
        } else {
            "Opens a new tab there. This conversation stays put."
        };
        div()
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .bg(gpui::black().opacity(0.5))
            .child(div().id("dir-dismiss").debug_selector(|| "dir-dismiss".into()).flex_1().on_click(cx.listener(|this, _, _, cx| {
                this.dir_picker = false;
                cx.notify()
            })))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .max_h(px(520.))
                    .bg(t.background)
                    .rounded_t(px(18.))
                    .ink_top(t.text_muted)
                    .pt(px(8.))
                    .pb(px(12.))
                    .child(div().w_full().flex().justify_center().child(div().w(px(36.)).h(px(5.)).rounded_full().bg(t.text_muted)))
                    .when(!self.keyboard_up, |d| d.child(super::label("Directory", t.text_strong, 16.).px(px(16.)).pt(px(8.))))
                    .child(
                        div()
                            .mx(px(12.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .pl(px(12.))
                            .pr(px(4.))
                            .min_h(px(40.))
                            .rounded(px(12.))
                            .ink_border(12., t.input_border)
                            .child(div().id("dir-input").debug_selector(|| "dir-input".into()).flex_1().min_w_0().child(self.dir_input.clone()))
                            .child(
                                div()
                                    .id("dir-go")
                                    .debug_selector(|| "dir-go".into())
                                    .px(px(10.))
                                    .py(px(6.))
                                    .rounded(px(10.))
                                    .ink_border(10., t.text_muted)
                                    .cursor_pointer()
                                    .child(super::label("Go", t.text_strong, 13.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let dir = this.dir_input.read(cx).text().to_string();
                                        this.change_dir(dir, cx)
                                    })),
                            ),
                    )
                    .when(!self.keyboard_up, |d| d.child(super::label(note, t.text_muted, 11.).px(px(16.))))
                    .child(
                        div()
                            .id("dir-list")
                            .debug_selector(|| "dir-list".into())
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(12.))
                            .child(rows),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_recent_dirs(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.render_recent_dirs_for(&self.session, t, cx)
    }

    pub(super) fn render_recent_dirs_for(&self, session: &jcode_mobile_core::SessionState, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let list = self.cloud_catalog(session);
        let workspace = list.first().map(|s| super::Workspace::for_session(&s.session_id))
            .unwrap_or_else(|| session.cloud_workspace());
        let current = session.working_dir.as_deref().map(|d| d.trim_end_matches('/'));
        let dirs: Vec<String> = recent_dirs(list).into_iter().filter(|d| Some(d.trim_end_matches('/')) != current).collect();
        let open_sessions: Vec<_> = std::iter::once(self.session.session_id.as_deref())
            .chain(self.parked.iter().map(|p| p.session.session_id.as_deref()))
            .chain(std::iter::once(session.session_id.as_deref()))
            .flatten()
            .collect();
        let sessions: Vec<_> = suggested_sessions(list, &open_sessions).into_iter()
            .filter(|s| s.status == "running" || s.user_connected).collect();
        let local: Vec<_> = self.synced.sessions.iter().filter(|s| s.can_message() && s.has_history())
            .filter(|s| !open_sessions.contains(&s.session_id.as_str())).take(MAX_DIRS).cloned().collect();
        let accounts = self.home_accounts(session, t, cx);
        if dirs.is_empty() && sessions.is_empty() && local.is_empty() && !self.synced.loading && accounts.is_none() {
            return None;
        }
        let mut col = div()
            .id("start-suggestions")
            .debug_selector(|| "start-suggestions".into())
            .min_h_0()
            .flex_1()
            .overflow_y_scroll()
            // Only the live panel's list decides whether a pull may begin.
            .when(std::ptr::eq(session, &self.session), |d| d.track_scroll(&self.suggestions_scroll))
            .flex()
            .flex_col()
            .gap(px(6.))
            .children(accounts);
        let header = |text: &'static str, first: bool| {
            super::label(text, t.text_muted, 11.).pl(px(2.)).pb(px(2.)).when(!first, |d| d.pt(px(14.)))
        };
        let empty_note = |text: &'static str| super::label(text, t.text_muted, 12.5).pl(px(2.)).opacity(0.7);
        // Two rows: the session's title, then what it is doing right now
        // (an ink spinner while busy) and the repo it is in.
        let row = |id: gpui::ElementId, busy: bool, title: String, status: String, repo: String, icon: &'static str| {
            div()
                .id(id)
                .flex_none()
                .min_h(px(52.))
                .px(px(14.))
                .py(px(8.))
                .flex()
                .items_center()
                .gap(px(10.))
                .relative()
                .rounded(px(14.))
                .cursor_pointer()
                .active(|d| d.opacity(0.7))
                .child(crate::ink_border::ink_frame(14., t.text_muted))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(4.))
                    .child(super::label(title, t.text, 13.5).truncate())
                    .child(div().flex().items_center().gap(px(6.)).min_w_0()
                        .when(busy, |d| d.child(crate::ink_border::ink_spinner(16., t.text)))
                        .child(super::label(status, if busy { t.text_secondary } else { t.text_muted }, 11.).min_w_0().truncate())
                        .child(super::label("·", t.text_muted, 11.).flex_none())
                        .child(super::label(repo, t.text_muted, 11.).flex_none())))
                .child(crate::ink_border::ink_icon(icon, 13., 13., t.text_muted))
        };

        // The quick links exclude all open tabs. No links doesn't mean
        // there are no live sessions on this computer.
        if !local.is_empty() {
            col = col.child(header("Active on your computers", true));
        } else if self.synced.loading && self.synced.sessions.is_empty() {
            col = col.child(empty_note("Looking for sessions…"));
        }
        for (i, s) in local.into_iter().enumerate() {
            let (location, _) = crate::labels::cloud_location(s.cwd.as_deref());
            let status = local_status(&s);
            let title = s.display_title();
            col = col.child(
                row(("local-session", i).into(), s.busy, title.clone(), status, location.to_string(), "icons/laptop.svg")
                    .debug_selector(move || format!("local-session-{i}"))
                    .a11y_button(format!("Open {title}"))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_local_chat(s.clone(), None, cx))),
            );
        }

        if !sessions.is_empty() {
            col = col.child(header("Active in the cloud", false));
        }
        for (i, session) in sessions.into_iter().enumerate() {
            let sid = session.session_id.clone();
            let title = super::sidebar::session_title(session);
            let (location, _) = crate::labels::cloud_location(session.working_dir.as_deref());
            let busy = session.status == "running";
            let status = if busy { "Working" } else { "Waiting for you" }.to_string();
            col = col.child(
                row(("suggested-session", i).into(), busy, title.to_string(), status, location.to_string(), "icons/cloud.svg")
                    .debug_selector(move || format!("suggested-session-{i}"))
                    .a11y_button(format!("Attach {title}"))
                    .on_click(cx.listener(move |this, _, _, cx| this.drawer_open_session(sid.clone(), cx))),
            );
        }
        if !dirs.is_empty() {
            col = col.child(header("Common directories", false));
        }
        for (i, dir) in dirs.into_iter().enumerate() {
            let (name, parent) = crate::labels::cloud_location(Some(&dir));
            col = col.child(
                div()
                    .id(("recent-dir", i))
                    .debug_selector(move || format!("recent-dir-{i}"))
                    .flex_none()
                    .h(px(44.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(12.))
                    .ink_border(12., t.text_muted)
                    .cursor_pointer()
                    .child(crate::ink_border::ink_icon("icons/cloud.svg", 14., 14., t.text_muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_baseline()
                            .gap(px(6.))
                            .child(div().flex_none().text_size(crate::system::fs(13.5)).text_color(t.text).child(name))
                            .when_some(parent, |d, p| {
                                d.child(div().min_w_0().truncate().text_size(crate::system::fs(11.)).text_color(t.text_muted).child(p))
                            }),
                    )
                    .child(div().flex_none().text_size(crate::system::fs(14.)).text_color(t.text_muted).child("›"))
                    .on_click(cx.listener(move |this, _, _, cx| this.start_in_dir(dir.clone(), workspace, cx))),
            );
        }
        Some(col.into_any_element())
    }
}

/// Keep running agents ahead of ready/connected sessions, then sort by activity.
/// Sessions already represented by any open tab are never suggestions.
/// What a local session is doing: its latest activity line while busy.
fn local_status(s: &jcode_mobile_core::mobile_sync::SyncedSession) -> String {
    if !s.busy {
        return if s.live { "Waiting for you" } else { "Idle" }.into();
    }
    s.last_message_preview
        .as_deref()
        .and_then(|p| p.lines().map(str::trim).find(|l| !l.is_empty()))
        // Drop the leading tool emoji; the spinner already says "busy".
        .map(|l| l.trim_start_matches(|c: char| !c.is_alphanumeric()).to_string())
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| "Working".into())
}

fn suggested_sessions<'a>(sessions: &'a [SessionInfo], open_sessions: &[&str]) -> Vec<&'a SessionInfo> {
    let mut rows: Vec<_> = sessions.iter()
        .filter(|s| !s.archived && s.parent_session_id.is_none() && !open_sessions.contains(&s.session_id.as_str()))
        .collect();
    rows.sort_by_key(|s| std::cmp::Reverse((
        s.status == "running",
        s.user_connected,
        s.updated_at_ms.or(s.last_active_at_ms).map(|v| v.max(0) as u64)
            .or_else(|| super::sidebar::created_ms(&s.session_id)).unwrap_or(0),
    )));
    rows.dedup_by(|a, b| a.session_id == b.session_id);
    rows.truncate(3);
    rows
}

/// Distinct working dirs, most used first, ties broken by recency.
pub(super) fn recent_dirs(sessions: &[SessionInfo]) -> Vec<String> {
    let mut rows: Vec<&SessionInfo> = sessions.iter().filter(|s| s.parent_session_id.is_none()).collect();
    rows.sort_by_key(|s| std::cmp::Reverse(super::sidebar::created_ms(&s.session_id).unwrap_or(0)));
    // (dir, uses, recency rank)
    let mut out: Vec<(String, usize, usize)> = vec![];
    for s in rows {
        let Some(d) = s.working_dir.as_deref().map(str::trim).filter(|d| !d.is_empty()) else { continue };
        if let Some(o) = out.iter_mut().find(|o| o.0.trim_end_matches('/') == d.trim_end_matches('/')) {
            o.1 += 1;
        } else {
            let rank = out.len();
            out.push((d.to_string(), 1, rank));
        }
    }
    out.sort_by_key(|o| (std::cmp::Reverse(o.1), o.2));
    out.into_iter().take(MAX_DIRS).map(|o| o.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn directory_haptics_confirm_changes_not_invalid_or_unchanged_paths(cx: &mut gpui::TestAppContext) {
        use crate::haptics::{capture, Haptic};
        cx.update(super::super::init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            MobileApp::new_offline(super::super::SafeArea { top: 20., bottom: 0. }, window, cx)
        });
        view.update(cx, |app, cx| {
            app.account = Some(jcode_mobile_core::Account {
                given_name: None,
                name: None,
                api_key: "offline-fixture".into(), api_base: "https://offline.invalid".into(), email: None,
            });
            app.session.working_dir = Some("/repo".into());
            let (_, events) = capture(|| {
                app.change_dir("  ".into(), cx);
                app.change_dir(" /repo/ ".into(), cx);
            });
            assert!(events.is_empty());
            let (_, events) = capture(|| app.change_dir("/other".into(), cx));
            assert_eq!(events, [Haptic::Selection]);
            assert_eq!(app.session.working_dir.as_deref(), Some("/other"));
        });
    }

    #[gpui::test]
    fn edge_swipe_opens_session_directly_and_preserves_draft(cx: &mut gpui::TestAppContext) {
        cx.update(super::super::init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            MobileApp::new_offline(super::super::SafeArea { top: 20., bottom: 0. }, window, cx)
        });
        view.update(cx, |app, cx| {
            app.account = Some(jcode_mobile_core::Account {
                given_name: None,
                name: None,
                api_key: "offline-fixture".into(), api_base: "https://offline.invalid".into(), email: None,
            });
            let original = app.active_tab;
            app.session.working_dir = Some("/repo".into());
            app.composer.update(cx, |input, cx| input.set_text("Keep my draft", cx));
            app.swipe.feed(-crate::swipe::COMMIT, 0., std::time::Instant::now());
            app.end_swipe(cx);
            assert!(!app.dir_picker);
            assert_eq!(app.active_tab, original);
            assert_eq!(app.tab_order.len(), 1);
            app.swipe.feed(-crate::swipe::NEW_SESSION_COMMIT, 0., std::time::Instant::now());
            app.end_swipe(cx);
            assert!(!app.dir_picker);
            assert_ne!(app.active_tab, original);
            assert_eq!(app.tab_order.len(), 2);
            assert!(app.session.working_dir.is_none());
            assert!(app.composer.read(cx).text().is_empty());
            assert!(app.connection.is_none());
            app.focus_tab(original, cx);
            assert_eq!(app.composer.read(cx).text(), "Keep my draft");
        });
    }

    #[test]
    fn suggestions_prioritize_live_then_activity_and_hide_ineligible_sessions() {
        let sessions: Vec<SessionInfo> = serde_json::from_value(serde_json::json!([
            {"session_id":"current", "status":"running", "updated_at_ms":1000},
            {"session_id":"archived", "status":"running", "archived":true},
            {"session_id":"agent", "status":"running", "parent_session_id":"owner"},
            {"session_id":"old", "status":"idle", "updated_at_ms":1},
            {"session_id":"recent", "status":"idle", "updated_at_ms":100},
            {"session_id":"running", "status":"running", "last_active_at_ms":2},
            {"session_id":"connected", "status":"idle", "user_connected":true, "updated_at_ms":3}
        ])).unwrap();
        let ids: Vec<_> = suggested_sessions(&sessions, &["current"])
            .iter().map(|s| s.session_id.as_str()).collect();
        assert_eq!(ids, ["running", "connected", "recent"]);
    }

    #[test]
    fn suggestions_exclude_all_open_tabs_before_limiting_results() {
        let sessions: Vec<SessionInfo> = serde_json::from_value(serde_json::json!([
            {"session_id":"active", "status":"running", "updated_at_ms":1000},
            {"session_id":"parked-running", "status":"running", "updated_at_ms":900},
            {"session_id":"parked-ready", "status":"idle", "user_connected":true, "updated_at_ms":800},
            {"session_id":"ready", "status":"idle", "user_connected":true, "updated_at_ms":700},
            {"session_id":"justrust-agent", "status":"running", "updated_at_ms":1},
            {"session_id":"recent", "status":"idle", "updated_at_ms":600},
            {"session_id":"older", "status":"idle", "updated_at_ms":500}
        ])).unwrap();
        let ids: Vec<_> = suggested_sessions(&sessions, &["active", "parked-running", "parked-ready"])
            .iter().map(|s| s.session_id.as_str()).collect();
        assert_eq!(ids, ["justrust-agent", "ready", "recent"]);
        let all_open: Vec<_> = sessions.iter().map(|s| s.session_id.as_str()).collect();
        assert!(suggested_sessions(&sessions, &all_open).is_empty());
    }

    #[test]
    fn suggestions_allow_missing_metadata_and_empty_lists() {
        assert!(suggested_sessions(&[], &[]).is_empty());
        let sessions = serde_json::from_value::<Vec<SessionInfo>>(serde_json::json!([
            {"session_id":"session_older_1700000000000", "status":"idle"},
            {"session_id":"session_newer_1700000001000", "status":"idle"}
        ])).unwrap();
        assert_eq!(suggested_sessions(&sessions, &[])[0].session_id, "session_newer_1700000001000");
    }
}
