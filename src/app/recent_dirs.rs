//! Empty-session quick nav. Start in a Cloud or supported live computer repo.
//! Other computer folders can only resume a chat on the publishing machine.

use crate::ink_border::InkBorder;
use crate::platform::PanInput;
use crate::theme::Theme;
use gpui::{AnyElement, Context, Focusable, Window, div, prelude::*, px};
use jcode_mobile_core::{Request, Workspace, jcode_sdk::SessionInfo, mobile_sync::SyncedSession};
use std::cell::Cell;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::time::Instant;

use super::MobileApp;
use super::a11y::A11yExt as _;
use super::session_facts::clean;

const MAX_ACTIVE_COMPUTER_CHATS: usize = 5;
const COMMON_REPOS: usize = 4;
const FOLDER_PAGE: usize = 12;

/// The phone synthesizes a click at lift, possibly after a new inventory
/// reordered the list. Keep the time this specific row took its position.
struct Placement {
    origin: (u64, u64),
    key: usize,
    since: Rc<Cell<Option<Instant>>>,
}

impl Placement {
    fn new(app: &MobileApp, target: impl Hash) -> Self {
        let origin = (app.auth_generation, app.active_tab);
        let mut key = DefaultHasher::new();
        (origin, target).hash(&mut key);
        Self { origin, key: key.finish() as usize, since: Rc::default() }
    }

    fn marker(&self) -> gpui::Canvas<()> {
        let since = self.since.clone();
        gpui::canvas(move |bounds, window, cx| {
            // Scoped to the parent row's identity, not its position in the list.
            let state = window.use_keyed_state("suggestion-position", cx, |_, _| Cell::new((bounds, Instant::now())));
            let last = state.read(cx);
            if last.get().0 != bounds {
                last.set((bounds, Instant::now()));
            }
            since.set(Some(last.get().1));
        }, |_, _, _, _| {}).absolute().inset_0()
    }

    fn accepts(&self, app: &MobileApp, cx: &gpui::App) -> bool {
        self.origin == (app.auth_generation, app.active_tab)
            && cx.try_global::<PanInput>().and_then(PanInput::tap_started)
                .is_none_or(|down| self.since.get().is_some_and(|since| since <= down))
    }
}

/// A folder may have hundreds of chats. Only borrow its best resume target
/// while laying out the list, never copy a transcript or a live context.
struct Directory<'a> {
    path: &'a str,
    uses: usize,
    latest: u64,
    resume: Option<&'a SyncedSession>,
    start: Option<&'a SyncedSession>,
}

impl<'a> Directory<'a> {
    fn new(path: &'a str) -> Self {
        Self { path, uses: 0, latest: 0, resume: None, start: None }
    }

    // A home folder is a useful destination but not a repo shortcut.
    fn project(&self) -> bool {
        !matches!(self.path, "/" | "~" | "/root") && !["/home/", "/Users/"].iter().any(|prefix| {
            self.path.strip_prefix(prefix).is_some_and(|rest| !rest.contains('/'))
        })
    }

    fn record(&mut self, activity: u64) {
        self.uses += 1;
        self.latest = self.latest.max(activity);
    }

    fn location(&self) -> (String, Option<String>) {
        if self.resume.is_none() && self.path != "/" {
            return crate::labels::cloud_location(Some(self.path));
        }
        // A linked computer has its own home, not the Cloud VM's `~`.
        match self.path.rsplit_once(['/', '\\']) {
            Some((parent, name)) if !name.is_empty() => {
                (name.into(), Some(if parent.is_empty() { "/" } else { parent }.into()))
            }
            _ => (self.path.into(), None),
        }
    }

    fn placement(&self, app: &MobileApp, workspace: Workspace) -> Placement {
        Placement::new(app, (std::mem::discriminant(&workspace), self.path,
            self.resume.map(|s| (&s.host, &s.session_id))))
    }
}

fn folder(path: Option<&str>) -> Option<&str> {
    let path = clean(path)?.trim_end_matches('/');
    Some(if path.is_empty() { "/" } else { path })
}

fn activity(id: &str, updated: Option<i64>) -> u64 {
    updated.filter(|&ms| ms > 0).map(|ms| ms as u64)
        .or_else(|| super::sidebar::created_ms(id)).unwrap_or(0)
}

fn resume_rank(s: &SyncedSession) -> (bool, u64) {
    (s.can_message(), activity(&s.session_id, s.updated_at_ms))
}

/// `cloud` is one workspace's catalog. Keep computer paths in a separate
/// namespace even when the strings are identical to the current Cloud cwd.
fn common_dirs<'a>(cloud: &'a [SessionInfo], computers: impl IntoIterator<Item = &'a SyncedSession>) -> Vec<Directory<'a>> {
    let mut seen = HashSet::new();
    let mut cloud_dirs = HashMap::new();
    for s in cloud.iter().filter(|s| !s.archived && s.parent_session_id.is_none()) {
        let Some(path) = folder(s.working_dir.as_deref()) else { continue };
        if s.session_id.trim().is_empty() || !seen.insert(&s.session_id) { continue; }
        cloud_dirs.entry(path).or_insert_with(|| Directory::new(path))
            .record(activity(&s.session_id, s.updated_at_ms.max(s.last_active_at_ms)));
    }

    // Open tabs may also be listed in the inventory. Count each chat once,
    // and don't let an empty placeholder hide a real conversation.
    seen.clear();
    let mut computer_dirs = HashMap::new();
    for s in computers {
        if !s.can_transfer() || !s.has_history() || s.session_id.trim().is_empty() { continue; }
        let Some(path) = folder(s.cwd.as_deref()) else { continue };
        if !seen.insert(&s.session_id) { continue; }
        let key = (clean(s.host.as_deref()), path);
        let dir = computer_dirs.entry(key).or_insert_with(|| Directory::new(path));
        let rank = resume_rank(s);
        dir.record(rank.1);
        if dir.resume.is_none_or(|previous| rank > resume_rank(previous)) {
            dir.resume = Some(s);
        }
        if s.supports_session_actions() && key.0.is_some()
            && dir.start.is_none_or(|previous| rank > resume_rank(previous))
        {
            dir.start = Some(s);
        }
    }

    let mut dirs: Vec<_> = cloud_dirs.into_values().chain(computer_dirs.into_values()).collect();
    dirs.sort_unstable_by_key(|d| (
        Reverse((d.uses, d.latest)), d.path, d.resume.map(|s| clean(s.host.as_deref())),
    ));
    dirs
}

/// Move up to four project rows to the top. Reserve space for real starts,
/// then fill gaps with explicitly labeled Resume choices. Keep both groups
/// in use-count order and leave homes in the scrollable folder list.
fn promote_repos(dirs: &mut [Directory<'_>]) -> usize {
    let starts = dirs.iter().filter(|d| d.project() && (d.resume.is_none() || d.start.is_some()))
        .take(COMMON_REPOS).count();
    let mut resumes = COMMON_REPOS - starts;
    let mut top = 0;
    for i in 0..dirs.len() {
        if !dirs[i].project() { continue; }
        if dirs[i].resume.is_some() && dirs[i].start.is_none() {
            if resumes == 0 { continue; }
            resumes -= 1;
        }
        dirs[top..=i].rotate_right(1);
        top += 1;
        if top == COMMON_REPOS { break; }
    }
    top
}

impl MobileApp {
    fn open_computer_sessions(&self) -> impl Iterator<Item = &SyncedSession> {
        self.tab_order.iter().filter_map(|&tab| self.computer_session(tab))
    }

    /// Recheck ownership on tap. `open_local_chat` reuses an existing tab by
    /// ID, so validate that tab first. A vanished target never falls back to
    /// starting a Cloud session in a path from the computer.
    fn resume_in_dir(&mut self, id: &str, host: Option<&str>, path: &str, cx: &mut Context<Self>) {
        let target = self.open_computer_sessions()
            .find(|s| s.session_id == id)
            .or_else(|| self.synced.sessions.iter().find(|s| s.session_id == id && s.can_transfer() && s.has_history()))
            .filter(|s| s.host.as_deref() == host && folder(s.cwd.as_deref()) == Some(path))
            .cloned();
        if let Some(target) = target {
            self.open_local_chat(target, None, cx);
        }
    }

    /// Ask once per connected session for the session list the dirs come from.
    pub(super) fn ensure_recent_dirs(&mut self) {
        let Some(id) = self.session.session_id.clone() else { return };
        if self.recent_dirs_asked.as_deref() == Some(id.as_str()) {
            return;
        }
        self.recent_dirs_asked = Some(id);
        self.send(|id| Request::ListSessions { id });
    }

    /// An empty transcript can still own a draft outside the visible composer.
    fn start_in_dir(&mut self, dir: String, workspace: Workspace, cx: &mut Context<Self>) {
        if self.is_local_chat() || !self.session.transcript.is_empty() || self.session.is_processing { return; }
        let current = self.session.cloud_workspace();
        if current != Workspace::Discover && current != workspace { return; }
        if self.session.owns_recall() {
            self.new_tab_on_workspace(Some(dir), workspace, cx);
            return;
        }
        crate::haptics::play(crate::haptics::Haptic::Selection);
        if let Some(c) = self.connection.take() {
            c.stop();
        }
        // Never reroute a deferred external prompt with the user's draft.
        self.auto_send = None;
        let list = std::mem::take(&mut self.session.session_list);
        self.session = Default::default();
        self.session.session_list = list;
        self.session.working_dir = Some(dir.clone());
        self.open_cloud_connection(None, Some(dir), None, false, workspace, cx);
        cx.notify();
    }

    /// Open the directory sheet from the composer's location label.
    pub(super) fn open_dir_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_local_chat() { return; }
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

    fn change_dir_on_workspace(&mut self, dir: String, workspace: Workspace, cx: &mut Context<Self>) {
        if self.is_local_chat() { return; }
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
        let workspace = list.first().map(|s| Workspace::for_session(&s.session_id))
            .unwrap_or_else(|| self.directory_workspace());
        let dirs = common_dirs(list, []);
        let current = folder(self.session.working_dir.as_deref());
        let mut rows = div().flex().flex_col().gap(px(2.));
        for (i, dir) in dirs.into_iter().enumerate() {
            let selected = current == Some(dir.path);
            let (name, parent) = dir.location();
            let path = dir.path.to_owned();
            let placement = dir.placement(self, workspace);
            rows = rows.child(
                super::picker_row(("dir", placement.key), name, parent.unwrap_or_default(), selected, true, t)
                    .debug_selector(move || format!("dir-row-{i}"))
                    .relative()
                    .child(placement.marker())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if placement.accepts(this, cx) { this.change_dir_on_workspace(path.clone(), workspace, cx); }
                    })),
            );
        }
        let note = if self.session.transcript.is_empty() && !self.session.owns_recall() {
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
        let workspace = list.first().map(|s| Workspace::for_session(&s.session_id))
            .unwrap_or_else(|| session.cloud_workspace());
        let current = folder(session.working_dir.as_deref());
        let computers = self.synced.sessions.iter().chain(self.open_computer_sessions());
        let mut dirs = common_dirs(list, computers);
        dirs.retain(|d| d.resume.is_some() || Some(d.path) != current);
        let top = promote_repos(&mut dirs);
        let open_sessions: Vec<_> = std::iter::once(self.session.session_id.as_deref())
            .chain(self.parked.iter().map(|p| p.session.session_id.as_deref()))
            .chain(std::iter::once(session.session_id.as_deref()))
            .flatten()
            .collect();
        let sessions: Vec<_> = suggested_sessions(list, &open_sessions).into_iter()
            .filter(|s| s.status == "running" || s.user_connected).collect();
        let local: Vec<_> = self.synced.sessions.iter().filter(|s| s.can_message() && s.has_history())
            .filter(|s| !open_sessions.contains(&s.session_id.as_str())).take(MAX_ACTIVE_COMPUTER_CHATS).cloned().collect();
        let accounts = self.home_accounts(session, t, cx);
        if dirs.is_empty() && sessions.is_empty() && local.is_empty() && !self.synced.loading && accounts.is_none() {
            return None;
        }
        let active = std::ptr::eq(session, &self.session);
        let mut col = div()
            .id("start-suggestions")
            .debug_selector(|| "start-suggestions".into())
            .min_h_0()
            .flex_1()
            .overflow_y_scroll()
            // Only the live panel's list decides whether a pull may begin.
            .when(active, |d| d.track_scroll(&self.suggestions_scroll))
            .flex()
            .flex_col()
            .gap(px(6.));
        let header = |text: &'static str, first: bool| {
            super::label(text, t.text_muted, 11.).pl(px(2.)).pb(px(2.)).when(!first, |d| d.pt(px(14.)))
        };
        // Build a bounded first page, even for accounts with hundreds of repos.
        // Never put controls above the quick starts as late usage and live
        // session replies arrive. Previews don't inherit another tab's paging.
        let pages = if active { self.synced.folder_pages } else { 0 };
        let limit = FOLDER_PAGE * (1 + pages);
        let has_more = dirs.len() > limit;
        let mut more = Vec::new();
        if top > 0 {
            col = col.child(header("Common repos", true).debug_selector(|| "common-repos".into()));
        }
        for (i, dir) in dirs.into_iter().take(limit).enumerate() {
            let start = dir.start.filter(|s| self.computer_repo_current(s));
            let (name, parent) = dir.location();
            let (machine, icon, action) = match dir.resume {
                Some(s) => (clean(s.host.as_deref()).unwrap_or("Computer"), "icons/laptop.svg", if start.is_some() { "Start" } else { "Resume" }),
                None => (match workspace {
                    Workspace::Execution => "Cloud · Serverless",
                    Workspace::Persistent => "Cloud VM",
                    Workspace::Discover => "Jcode Cloud",
                }, "icons/cloud.svg", "Start"),
            };
            let detail = match parent {
                Some(parent) => format!("{machine} · {parent}"),
                None => machine.to_owned(),
            };
            let path = dir.path.to_owned();
            let resume = dir.resume.map(|s| (s.session_id.clone(), s.host.clone()));
            let placement = match start {
                Some(s) => Placement::new(self, ("start-repo", &s.session_id, &s.host, &s.cwd)),
                None => dir.placement(self, workspace),
            };
            let start = start.cloned();
            let card = div()
                    .id(("recent-dir", placement.key))
                    .debug_selector(move || format!("recent-dir-{i}"))
                    .a11y_button(format!("{action} chat in {path} on {machine}"))
                    .flex_none()
                    .min_h(px(52.))
                    .px(px(12.))
                    .py(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(12.))
                    .ink_border(12., t.text_muted)
                    .cursor_pointer()
                    .active(|d| d.opacity(0.7))
                    .relative()
                    .child(placement.marker())
                    .child(crate::ink_border::ink_icon(icon, 14., 14., t.text_muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(div().flex().items_center().gap(px(8.))
                                .child(super::label(name, t.text, 13.5).flex_1().min_w_0().truncate())
                                .child(super::label(action, t.text_secondary, 12.).flex_none()))
                            .child(super::label(detail, t.text_muted, 11.5).min_w_0().truncate()),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !active || !placement.accepts(this, cx) || this.session.selected_repo.is_some() { return; }
                        if let Some(source) = &start {
                            this.start_in_computer_repo(source, cx);
                        } else if let Some((id, host)) = &resume {
                            this.resume_in_dir(id, host.as_deref(), &path, cx);
                            return;
                        } else {
                            this.start_in_dir(path.clone(), workspace, cx);
                        }
                        // Focus belongs to this tap, not to a receipt that can
                        // arrive after the user has already switched tabs.
                        if this.session.selected_repo.is_some() && !this.attach.menu {
                            window.focus(&this.composer.focus_handle(cx), cx);
                            window.request_virtual_keyboard();
                        }
                    }));
            if i < top { col = col.child(card); } else { more.push(card); }
        }
        col = col.children(accounts);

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
                        .child(super::label(repo, t.text_muted, 11.).min_w_0().truncate())))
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
            let placement = Placement::new(self, (i, &s.host, &s.session_id));
            col = col.child(
                row(("local-session", placement.key).into(), s.busy, title.clone(), status, location, "icons/laptop.svg")
                    .debug_selector(move || format!("local-session-{i}"))
                    .a11y_button(format!("Open {title}"))
                    .child(placement.marker())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if active && placement.accepts(this, cx) { this.open_local_chat(s.clone(), None, cx); }
                    })),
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
            let placement = Placement::new(self, (i, &sid));
            col = col.child(
                row(("suggested-session", placement.key).into(), busy, title.to_string(), status, location, "icons/cloud.svg")
                    .debug_selector(move || format!("suggested-session-{i}"))
                    .a11y_button(format!("Attach {title}"))
                    .child(placement.marker())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if active && placement.accepts(this, cx) { this.drawer_open_session(sid.clone(), cx); }
                    })),
            );
        }
        if !more.is_empty() {
            col = col.child(header("More folders", false)).children(more);
        }
        if has_more {
            let placement = Placement::new(self, ("more-folders", limit));
            col = col.child(
                super::outline_button("more-folders", "Show more folders", true, t)
                    .flex_none()
                    .debug_selector(|| "more-folders".into())
                    .a11y_button("Show more folders")
                    .relative().child(placement.marker())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if active && placement.accepts(this, cx) {
                            this.synced.folder_pages += 1;
                            cx.notify();
                        }
                    })),
            );
        }
        Some(col.into_any_element())
    }
}

/// What a local session is doing: its latest activity line while busy.
fn local_status(s: &SyncedSession) -> String {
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

/// Keep running agents ahead of ready/connected sessions, then sort by activity.
/// Sessions already represented by any open tab are never suggestions.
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

/// A confirmed Cloud-only shortcut may start a new chat, never resume a
/// computer session. Share ranking and normalization with the main picker.
pub(super) fn recent_dirs(sessions: &[SessionInfo]) -> Vec<String> {
    common_dirs(sessions, []).into_iter().map(|dir| dir.path.to_owned()).collect()
}

#[cfg(test)]
#[path = "recent_dirs_tests.rs"]
mod folder_tests;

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
