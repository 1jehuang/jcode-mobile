//! A new tab offers places to start. Conversations belong in the drawer.

use crate::ink_border::InkBorder;
use crate::platform::PanInput;
use crate::theme::Theme;
use gpui::{AnyElement, Context, Focusable, Window, div, prelude::*, px};
use jcode_mobile_core::{Request, Workspace, jcode_sdk::SessionInfo, mobile_sync::SyncedSession};
use jcode_mobile_core::startup_sessions::{ReviewSession, TabHistory};
use std::cell::Cell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::time::Instant;

use super::{MobileApp, SessionShortcut};
use super::a11y::A11yExt as _;
use super::session_facts::clean;

const COMMON_REPOS: usize = 7;
const FOLDER_PAGE: usize = 12;
const WEEK_MS: u64 = 7 * 24 * 60 * 60 * 1000;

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

/// Only the new tab personalizes its shortcuts. Other pickers keep their
/// frequency order (default clock, no phone history).
#[derive(Default)]
struct Ranking<'a> {
    now: u64,
    // None is Cloud. A computer prompt without a host must never match it.
    prompts: HashMap<(Option<&'a str>, &'a str), u64>,
    messaged: HashSet<(&'a str, &'a str)>,
}

impl<'a> Ranking<'a> {
    fn new(now: u64, history: &'a TabHistory, messaged: impl Iterator<Item = (&'a str, &'a str)>) -> Self {
        let mut prompts = HashMap::new();
        for (source, at) in history.mobile_prompts() {
            let key = match source {
                ReviewSession::Cloud(id) => (None, id.as_str()),
                ReviewSession::Computer { host, id } => {
                    let Some(host) = clean(host.as_deref()) else { continue };
                    (Some(host), id.as_str())
                }
            };
            *prompts.entry(key).or_default() += Self::weight(now, at);
        }
        Self { now, prompts, messaged: messaged.collect() }
    }

    // Each chat loses half its weight per week. Old or undated chats still
    // contribute to the all-time frequency tie-breaker.
    fn weight(now: u64, at: u64) -> u64 {
        1024 >> (now.saturating_sub(at) / WEEK_MS).min(11)
    }

    fn score(&self, host: Option<&str>, id: &str, at: u64) -> u64 {
        let chat = Self::weight(self.now, at);
        // On upgrade, a completed mobile message receipt is evidence of one
        // phone use. Never count it again once we have device timestamps.
        let mobile = self.prompts.get(&(host, id)).copied().unwrap_or_else(|| {
            if host.is_some_and(|h| self.messaged.contains(&(h, id))) { chat } else { 0 }
        });
        chat + 4 * mobile
    }
}

/// A folder's identity survives the last live session closing. Only a verified
/// receiver can start another chat there, never a path supplied by the phone.
struct Directory<'a> {
    path: &'a str,
    host: Option<&'a str>, // None only for Cloud
    uses: usize,
    latest: u64,
    score: u64,
    receiver: Option<&'a SyncedSession>,
}

enum Destination<'a> {
    Folder(&'a Directory<'a>),
    // A computer resolves its own home. None means the selected Cloud workspace.
    Home(Option<&'a SyncedSession>),
}

enum FolderAction {
    Cloud(Option<String>),
    Computer(Box<SyncedSession>, SessionShortcut),
    ViewChats(String, String),
}

impl<'a> Directory<'a> {
    fn new(path: &'a str, host: Option<&'a str>) -> Self {
        Self { path, host, uses: 0, latest: 0, score: 0, receiver: None }
    }

    // A home folder is a useful destination but not a repo shortcut.
    fn project(&self) -> bool {
        !matches!(self.path, "/" | "~" | "/root") && !["/home/", "/Users/"].iter().any(|prefix| {
            self.path.strip_prefix(prefix).is_some_and(|rest| !rest.contains('/'))
        })
    }

    fn record(&mut self, activity: u64, score: u64) {
        self.uses += 1;
        self.latest = self.latest.max(activity);
        self.score += score;
    }

    fn location(&self) -> (String, Option<String>) {
        if self.host.is_none() && self.path != "/" {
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
        match (self.host, self.receiver) {
            (_, Some(s)) => Placement::new(app, ("start-repo", &s.session_id, &s.host, &s.cwd)),
            (Some(host), None) => Placement::new(app, ("folder-chats", host, self.path)),
            (None, None) => Placement::new(app, ("cloud-dir", std::mem::discriminant(&workspace), self.path)),
        }
    }
}

pub(super) fn folder(path: Option<&str>) -> Option<&str> {
    let path = clean(path)?.trim_end_matches('/');
    Some(if path.is_empty() { "/" } else { path })
}

fn activity(id: &str, updated: Option<i64>) -> u64 {
    updated.filter(|&ms| ms > 0).map(|ms| ms as u64)
        .or_else(|| super::sidebar::created_ms(id)).unwrap_or(0)
}

/// Keep the machine list stable as activity changes. Unlike a repo start,
/// a home start needs neither a published cwd nor any previous messages.
fn computer_homes<'a>(
    computers: impl IntoIterator<Item = &'a SyncedSession>,
    current: impl Fn(&SyncedSession) -> bool,
) -> Vec<&'a SyncedSession> {
    let mut homes = BTreeMap::<_, &SyncedSession>::new();
    for s in computers {
        let Some(host) = clean(s.host.as_deref()) else { continue };
        if !s.supports_session_actions() || s.session_id.trim().is_empty() { continue; }
        if homes.get(host).is_none_or(|old| {
            activity(&s.session_id, s.updated_at_ms) > activity(&old.session_id, old.updated_at_ms)
        }) && current(s) {
            homes.insert(host, s);
        }
    }
    homes.into_values().collect()
}

/// History determines frequency, not whether we can start a new chat. A live
/// receiver may itself be empty. Check each candidate before choosing the
/// newest so conflicting reports can't mask another usable source in the repo.
fn computer_dirs<'a>(
    computers: impl IntoIterator<Item = &'a SyncedSession>,
    ranking: &Ranking<'_>,
    current: impl Fn(&SyncedSession) -> bool,
) -> impl Iterator<Item = Directory<'a>> {
    let mut seen = HashSet::new();
    let mut dirs = HashMap::new();
    for s in computers {
        if !s.can_transfer() || s.session_id.trim().is_empty() { continue; }
        let Some(host) = clean(s.host.as_deref()) else { continue };
        let Some(path) = folder(s.cwd.as_deref()) else { continue };
        let dir = dirs.entry((host, path)).or_insert_with(|| Directory::new(path, Some(host)));
        let time = activity(&s.session_id, s.updated_at_ms);
        // Open tabs can also appear in the inventory. Count each chat once.
        if s.has_history() && seen.insert((host, &s.session_id)) {
            dir.record(time, ranking.score(Some(host), &s.session_id, time));
        }
        if s.supports_session_actions()
            && dir.receiver.is_none_or(|old| time > activity(&old.session_id, old.updated_at_ms))
            && current(s)
        {
            dir.receiver = Some(s);
        }
    }
    dirs.into_values().filter(|d| d.uses > 0 && (d.project() || d.receiver.is_some()))
}

/// `cloud` is one workspace's catalog. Keep computer paths in a separate
/// namespace even when the strings are identical to the current Cloud cwd.
fn common_dirs<'a>(
    cloud: &'a [SessionInfo],
    computers: impl IntoIterator<Item = Directory<'a>>,
    ranking: &Ranking<'_>,
) -> Vec<Directory<'a>> {
    let mut seen = HashSet::new();
    let mut cloud_dirs = HashMap::new();
    for s in cloud.iter().filter(|s| !s.archived && s.parent_session_id.is_none()) {
        let Some(path) = folder(s.working_dir.as_deref()) else { continue };
        if s.session_id.trim().is_empty() || !seen.insert(&s.session_id) { continue; }
        let time = activity(&s.session_id, s.updated_at_ms.max(s.last_active_at_ms));
        cloud_dirs.entry(path).or_insert_with(|| Directory::new(path, None))
            .record(time, ranking.score(None, &s.session_id, time));
    }

    let mut dirs: Vec<_> = cloud_dirs.into_values().chain(computers).collect();
    dirs.sort_unstable_by_key(|d| (
        Reverse((d.score, d.uses, d.latest)), d.path, d.host,
    ));
    dirs
}

/// Keep the full project ranking together as the list expands, without
/// letting root or home paths take up common repo slots.
fn promote_repos(dirs: &mut [Directory<'_>]) -> usize {
    dirs.sort_by_key(|dir| !dir.project());
    dirs.partition_point(Directory::project)
}

impl MobileApp {
    fn open_computer_sessions(&self) -> impl Iterator<Item = &SyncedSession> {
        self.tab_order.iter().filter_map(|&tab| self.computer_session(tab))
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
    fn start_in_dir(&mut self, dir: Option<String>, workspace: Workspace, cx: &mut Context<Self>) {
        if self.is_local_chat() || !self.session.transcript.is_empty() || self.session.is_processing { return; }
        let current = self.session.cloud_workspace();
        if current != Workspace::Discover && current != workspace { return; }
        if self.session.owns_recall() {
            self.new_tab_on_workspace(dir, workspace, cx);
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
        self.open_chosen_dir(dir, workspace, cx);
        cx.notify();
    }

    /// None here means an explicit Home tap, not a request for the saved default.
    pub(super) fn open_chosen_dir(&mut self, dir: Option<String>, workspace: Workspace, cx: &mut Context<Self>) {
        if dir.is_none() {
            self.session.requested_home = true;
            self.session.selected_repo = Some("~".into());
        }
        self.session.working_dir = dir.clone();
        self.open_cloud_connection(None, dir, None, false, workspace, cx);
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
            self.start_in_dir(Some(dir), workspace, cx);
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
        let dirs = common_dirs(list, [], &Ranking::default());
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
        // A failed history read is not a new tab. Leave room for its retry
        // control even when the workspace has a home or cached folders.
        if session.history_failed_at.is_some() { return None; }
        let list = self.cloud_catalog(session);
        let workspace = list.first().map(|s| Workspace::for_session(&s.session_id))
            .unwrap_or_else(|| session.cloud_workspace());
        let current = folder(session.working_dir.as_deref());
        let computers = || self.synced.sessions.iter().chain(self.open_computer_sessions());
        let homes = computer_homes(computers(), |s| self.computer_start_current(s, SessionShortcut::Home));
        let cloud_home = workspace != Workspace::Discover;
        let ranking = Ranking::new(
            super::sidebar::now_ms(), &self.synced.layout.history, self.synced.messaged_sessions(),
        );
        let projects = computer_dirs(computers(), &ranking, |s| {
            self.computer_start_current(s, SessionShortcut::Repo)
        });
        let mut dirs = common_dirs(list, projects, &ranking);
        // Don't infer a linked computer's home from a path like /home/alex.
        // Only suppress destinations known to be the same as an explicit home.
        dirs.retain(|d| d.path != "~" && (d.host.is_some()
            || (Some(d.path) != current && d.path != crate::labels::CLOUD_HOME)));
        let top = promote_repos(&mut dirs);
        let accounts = self.home_accounts(session, t, cx);
        if dirs.is_empty() && homes.is_empty() && !cloud_home && accounts.is_none() && !self.synced.loading {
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
        // A home tap is a different action even when the receiver happens
        // to be in its home. Include that action in the held-touch identity.
        let card = |destination: Destination<'_>| {
            let (host, action, placement) = match destination {
                Destination::Folder(dir) => {
                    let action = match (dir.host, dir.receiver) {
                        (_, Some(s)) => FolderAction::Computer(Box::new(s.clone()), SessionShortcut::Repo),
                        (Some(host), None) => FolderAction::ViewChats(host.to_owned(), dir.path.to_owned()),
                        (None, None) => FolderAction::Cloud(Some(dir.path.to_owned())),
                    };
                    (dir.host, action, dir.placement(self, workspace))
                }
                Destination::Home(Some(s)) => (clean(s.host.as_deref()), FolderAction::Computer(Box::new(s.clone()), SessionShortcut::Home),
                    Placement::new(self, ("computer-home", &s.session_id, &s.host))),
                Destination::Home(None) => (None, FolderAction::Cloud(None), Placement::new(self, ("cloud-home", std::mem::discriminant(&workspace)))),
            };
            let (machine, icon) = match host {
                Some(host) => (host, "icons/laptop.svg"),
                None => (match workspace {
                    Workspace::Execution => "Cloud · Serverless",
                    Workspace::Persistent => "Cloud VM",
                    Workspace::Discover => "Jcode Cloud",
                }, "icons/cloud.svg"),
            };
            let (name, detail, spoken, label) = match destination {
                Destination::Folder(dir) => {
                    let (name, parent) = dir.location();
                    let detail = match parent {
                        Some(parent) => format!("{machine} · {parent}"),
                        None => machine.to_owned(),
                    };
                    let (label, verb) = if matches!(action, FolderAction::ViewChats(..)) {
                        ("View chats", "View chats")
                    } else {
                        ("Start", "Start new chat")
                    };
                    (name, Some(detail), format!("{verb} in {} on {machine}", dir.path), label)
                }
                Destination::Home(_) => (machine.to_owned(), None,
                    format!("Start new chat in the home directory on {machine}"), "Start in ~"),
            };
            div()
                .id(("start-place", placement.key))
                .a11y_button(spoken)
                .flex_none()
                .min_h(px(if detail.is_some() { 52. } else { 44. }))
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
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(3.))
                    .child(div().flex().items_center().gap(px(8.))
                        .child(super::label(name, t.text, 13.5).flex_1().min_w_0().truncate())
                        .child(super::label(label, t.text_secondary, 12.).flex_none()))
                    .when_some(detail, |d, text| d.child(super::label(text, t.text_muted, 11.5).min_w_0().truncate())))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if !active || !placement.accepts(this, cx) || this.session.selected_repo.is_some() { return; }
                    match &action {
                        FolderAction::ViewChats(host, path) => {
                            this.open_folder_chats(host.clone(), path.clone(), window, cx);
                            return;
                        }
                        FolderAction::Computer(source, shortcut) => this.start_in_computer(source, *shortcut, cx),
                        FolderAction::Cloud(path) => this.start_in_dir(path.clone(), workspace, cx),
                    }
                    // Focus belongs to this tap, not to a receipt that can
                    // arrive after the user has already switched tabs.
                    if this.session.selected_repo.is_some() && !this.attach.menu {
                        window.focus(&this.composer.focus_handle(cx), cx);
                        window.request_virtual_keyboard();
                    }
                }))
        };
        // Keep the first page bounded and the quick starts above late usage
        // reports. Inert previews don't inherit another tab's paging.
        let pages = if active { self.synced.folder_pages } else { 0 };
        let limit = COMMON_REPOS + FOLDER_PAGE * pages;
        let row = |(i, dir): (usize, &Directory<'_>)| {
            card(Destination::Folder(dir)).debug_selector(move || format!("recent-dir-{i}"))
        };
        if top > 0 {
            col = col.child(header("Common folders & repos", true).debug_selector(|| "common-repos".into()))
                .children(dirs[..top].iter().enumerate().take(limit).map(row));
        }
        let show_more = || {
            let placement = Placement::new(self, ("more-folders", limit));
            super::outline_button("more-folders", "Show more", true, t)
                .flex_none()
                .debug_selector(|| "more-folders".into())
                .a11y_button("Show more folders and repos")
                .relative().child(placement.marker())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if active && placement.accepts(this, cx) {
                        this.synced.folder_pages += 1;
                        cx.notify();
                    }
                }))
        };
        if top > limit {
            col = col.child(show_more());
        }
        if !homes.is_empty() || cloud_home {
            col = col.child(header("Home directories", top == 0));
            for (i, source) in homes.into_iter().enumerate() {
                col = col.child(card(Destination::Home(Some(source))).debug_selector(move || format!("computer-home-{i}")));
            }
            if cloud_home {
                col = col.child(card(Destination::Home(None)).debug_selector(|| "cloud-home".into()));
            }
        } else if self.synced.loading && self.synced.sessions.is_empty() {
            col = col.child(super::label("Looking for computers…", t.text_muted, 12.5).pl(px(2.)));
        }
        col = col.children(accounts);
        if top < dirs.len() {
            let folders = FOLDER_PAGE * (1 + pages);
            col = col.child(header("More folders", false))
                .children(dirs.iter().enumerate().skip(top).take(folders).map(row));
            if top <= limit && dirs.len() - top > folders {
                col = col.child(show_more());
            }
        }
        Some(col.into_any_element())
    }
}

/// A confirmed Cloud-only shortcut may start a new chat, never resume a
/// computer session. Share ranking and normalization with the main picker.
pub(super) fn recent_dirs(sessions: &[SessionInfo]) -> Vec<String> {
    common_dirs(sessions, [], &Ranking::default()).into_iter().map(|dir| dir.path.to_owned()).collect()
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
}
