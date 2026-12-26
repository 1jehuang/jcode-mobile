//! Hold menus and map gaps insert beside the source. Computer suggestions reuse
//! the current empty editor. Loss of a computer heartbeat must never turn a
//! queued tap into a Cloud request (or vice versa).
use super::*;
use crate::app::{SessionShortcut, Workspace, label, recent_dirs, session_facts::clean};
use crate::text_input::{TextInput, TextInputEvent};
use gpui::{AnyElement, Entity, Window};
use jcode_mobile_core::{ConnectionPhase, prefs::normalize_dir, timing};
use std::time::{Duration, Instant};

#[derive(Clone, PartialEq)]
enum Target {
    Unavailable,
    Computer(Option<String>),
    CloudFork,
    Fresh(Workspace, Option<String>),
    ChooseRepo(Workspace),
    OfferCloud,
}

#[derive(Clone, PartialEq)]
pub(in crate::app) struct Shortcut {
    tab: u64,
    generation: u64,
    session: Option<String>,
    action: SessionShortcut,
    target: Target,
}

impl Shortcut {
    pub(in crate::app) fn needs_repo(&self) -> bool {
        matches!(self.target, Target::ChooseRepo(_))
    }

    pub(in crate::app) fn targets_computer(&self) -> bool {
        matches!(self.target, Target::Computer(_))
    }

    pub(in crate::app) fn available(&self) -> bool {
        self.target != Target::Unavailable
    }

    pub(in crate::app) fn label(&self, compact: bool) -> String {
        use SessionShortcut::*;
        if let Target::Computer(host) = &self.target {
            let machine = clean(host.as_deref()).unwrap_or("computer");
            return match self.action {
                Repo if compact => format!("New on {machine}"),
                Home if compact => format!("Home on {machine}"),
                Repo => format!("New in repo on {machine}"),
                Home => format!("New in home on {machine}"),
                Fork => format!("Fork on {machine}"),
            };
        }
        match (&self.target, self.action) {
            (Target::OfferCloud, Fork) => "Fork in Cloud…",
            (Target::OfferCloud, Home) if compact => "Cloud home…",
            (Target::OfferCloud, Repo) if compact => "Cloud repo…",
            (Target::OfferCloud, Home) => "New in Cloud home…",
            (Target::OfferCloud, Repo) => "Choose Cloud repo…",
            (Target::ChooseRepo(_), Repo) => "Choose a repo…",
            (_, Fork) => "Fork session",
            (_, Home) if compact => "New in home",
            (_, Repo) if compact => "New in this repo",
            (_, Home) => "New session in home",
            (_, Repo) => "New session in this repo",
        }.into()
    }
}

pub(in crate::app) struct Sheet {
    shortcut: Shortcut,
    input: Option<Entity<TextInput>>,
}

const CHANGED: &str = "Session changed. Check your computer before retrying.";

// The first few foreground checks are a cadence, not a sleep added to every
// cellular round trip. Keep one GET in flight, a minimum rest, and the old
// idle cadence for parked editors, failed reads and prolonged waits.
fn check_delay(attempt: usize, foreground: bool, elapsed: Duration) -> Duration {
    // Ramp through the first few seconds of publication. A jump straight to
    // one second *plus* network time can miss the end of a large upload.
    if foreground && attempt < 6 {
        let target = Duration::from_millis(150 + 175 * attempt as u64);
        return target.saturating_sub(elapsed).max(Duration::from_millis(30));
    }
    Duration::from_millis([150, 300, 600, 1000][attempt.min(3)])
}

#[test]
fn fast_checks_budget_in_flight_time_only_while_foreground_and_progressing() {
    let ms = Duration::from_millis;
    assert_eq!(check_delay(0, true, ms(0)), ms(150));
    assert_eq!(check_delay(0, true, ms(240)), ms(30));
    assert_eq!(check_delay(2, true, ms(180)), ms(320));
    assert_eq!(check_delay(5, true, ms(500)), ms(525));
    assert_eq!(check_delay(6, true, ms(500)), ms(1000));
    for (index, delay) in [150, 300, 600, 1000, 1000].into_iter().enumerate() {
        assert_eq!(check_delay(index, false, ms(600)), ms(delay));
    }
}

/// Submit exactly once. A receipt may precede both the first sync and the
/// heartbeat. Retry reads only, and never sleep when switching to metadata.
async fn confirm_computer_start(
    action: SessionShortcut,
    source: &SyncedSession,
    account: &Account,
    started: Instant,
    foreground_if_current: impl Fn() -> Option<bool>,
    cx: &gpui::AsyncApp,
) -> Result<chat::ComputerStart, String> {
    foreground_if_current().ok_or(CHANGED)?;
    let parent = source.clone();
    let owner = account.clone();
    let command = cx
        .background_spawn(async move { action.start_on_computer(&owner, &parent) })
        .await?;
    timing::stage("ui_computer_start_to_submit", started.elapsed());
    let mut child = action.destination(&source.session_id, &command)?;
    if child.is_some() {
        timing::stage("ui_computer_start_to_ack", started.elapsed());
    }
    let mut attempt = 0usize;
    // A long queue or first upload can exhaust the fast polls. Give each
    // newly observed stage one fast check, not every pending reply.
    let mut running_seen = command.status == "running";
    let mut metadata_seen = false;
    for _ in 0..60 {
        if started.elapsed() >= Duration::from_secs(75) {
            break;
        }
        let foreground = foreground_if_current().ok_or(CHANGED)?;
        let reading = Instant::now();
        let mut progress_read = false;
        let owner = account.clone();
        if let Some(child) = child.clone() {
            if let Some(open) = cx
                .background_spawn(async move { chat::ComputerStart::probe(&owner, &child, foreground) })
                .await?
            {
                let session = &open.session;
                if !session.can_transfer() || (session.host.is_some() && session.host != source.host) {
                    return Err("Session returned by another machine".into());
                }
                if session.can_message() && session.host == source.host {
                    return Ok(open);
                }
                progress_read = true;
                if !metadata_seen {
                    metadata_seen = true;
                    attempt = 0;
                }
            }
        } else {
            let receipt = command.command_id.clone();
            if let Ok(next) = cx
                .background_spawn(async move { mobile_sync::command(&owner, &receipt) })
                .await
            {
                child = action.destination(&source.session_id, &next)?;
                if child.is_some() {
                    timing::stage("ui_computer_start_to_ack", started.elapsed());
                    attempt = 0;
                    continue;
                }
                // A queued receipt has not reached the computer yet. Keep the
                // normal backoff there. Spend the fast checks after pickup.
                progress_read = next.status == "running";
                if !running_seen && progress_read {
                    running_seen = true;
                    attempt = 0;
                }
            }
        }
        let delay = check_delay(attempt, foreground && progress_read, reading.elapsed());
        attempt += 1;
        cx.background_executor().timer(delay).await;
    }
    Err("No confirmation yet. Check your computer before retrying.".into())
}

impl MobileApp {
    pub(in crate::app) fn tab_shortcut(&self, tab: u64, action: SessionShortcut) -> Shortcut {
        let source = self.tab_session(tab);
        let session = source.and_then(|s| s.session_id.clone());
        let target = match (source, self.computer_session(tab)) {
            (None, _) => Target::Unavailable,
            _ if self.account.is_none() => Target::Unavailable,
            (_, Some(computer)) => {
                if session.as_ref() != Some(&computer.session_id) {
                    Target::Unavailable
                } else if computer.supports_session_actions() {
                    Target::Computer(computer.host.clone())
                } else {
                    Target::OfferCloud
                }
            }
            (Some(s), None) if self.session_is_local_chat(s) => Target::Unavailable,
            (Some(s), None) => match action {
                SessionShortcut::Fork if self.offline || session.is_none() => Target::Unavailable,
                SessionShortcut::Fork => Target::CloudFork,
                SessionShortcut::Home => Target::Fresh(s.cloud_workspace(), None),
                SessionShortcut::Repo => {
                    let dir = s
                        .repo_root
                        .as_deref()
                        .and_then(normalize_dir)
                        .or_else(|| s.working_dir.as_deref().and_then(normalize_dir));
                    match dir {
                        Some(dir) => Target::Fresh(s.cloud_workspace(), Some(dir)),
                        None => Target::ChooseRepo(s.cloud_workspace()),
                    }
                }
            },
        };
        Shortcut {
            tab,
            generation: self.auth_generation,
            session,
            action,
            target,
        }
    }

    pub(in crate::app) fn run_shortcut(
        &mut self,
        shortcut: &Shortcut,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = shortcut.tab;
        if self.tab_shortcut(tab, shortcut.action) != *shortcut {
            self.toast("Session changed. Open the menu again.");
            cx.notify();
            return;
        }
        match &shortcut.target {
            Target::Unavailable => return,
            Target::Computer(_) => {
                if let Some(source) = self.computer_session(tab).cloned() {
                    self.start_computer_session(source, shortcut.action, Some(shortcut.clone()), cx);
                }
            }
            Target::CloudFork => self.fork_tab(tab, cx),
            Target::Fresh(workspace, dir) => self.fresh_session(tab, *workspace, dir.clone(), cx),
            Target::ChooseRepo(_) | Target::OfferCloud => {
                window.blur(cx);
                window.dismiss_virtual_keyboard();
                let placeholder = match shortcut.action {
                    SessionShortcut::Fork => Some("First message"),
                    SessionShortcut::Repo => Some("/path/to/repo"),
                    SessionShortcut::Home => None,
                };
                let input = placeholder.map(|text| {
                    let input = cx.new(|cx| {
                        let mut input = TextInput::new(text, cx);
                        input.max_lines = if shortcut.action == SessionShortcut::Repo {
                            1
                        } else {
                            2
                        };
                        input
                    });
                    cx.subscribe(&input, |this, sender, event, cx| {
                        if matches!(event, TextInputEvent::Submit)
                            && this.shortcut_input() == Some(&sender)
                        {
                            this.confirm_shortcut(None, cx);
                        }
                        cx.notify();
                    })
                    .detach();
                    input
                });
                self.synced.shortcut_sheet = Some(Sheet {
                    shortcut: shortcut.clone(),
                    input,
                });
            }
        }
        cx.notify();
    }

    fn fresh_session(
        &mut self,
        tab: u64,
        workspace: Workspace,
        dir: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.insert_workspace_tab_after(tab, cx) {
            self.session.requested_home = dir.is_none();
            self.session.working_dir = dir.clone();
            self.open_cloud_connection(None, dir, None, false, workspace, cx);
        }
    }

    /// A suggestion can come from the inventory or an open chat. If both
    /// report the source, never guess between conflicting destinations.
    pub(in crate::app) fn computer_start_current(
        &self,
        source: &SyncedSession,
        action: SessionShortcut,
    ) -> bool {
        let needs_cwd = match action {
            SessionShortcut::Repo => true,
            SessionShortcut::Home => false,
            SessionShortcut::Fork => return false,
        };
        if !source.supports_session_actions()
            || source.session_id.trim().is_empty()
            || clean(source.host.as_deref()).is_none()
            || (needs_cwd && clean(source.cwd.as_deref()).is_none())
        {
            return false;
        }
        let inventory = self.synced.sessions.iter().map(|row| (None, row));
        let open = self.tab_order.iter().filter_map(|&tab| {
            Some((Some(tab), self.computer_session(tab)?))
        });
        let mut found = false;
        for (tab, row) in inventory.chain(open) {
            if row.session_id != source.session_id {
                continue;
            }
            if !row.supports_session_actions()
                || row.host != source.host
                || (needs_cwd && row.cwd != source.cwd)
                || tab.is_some_and(|tab| {
                    self.tab_session(tab).and_then(|s| s.session_id.as_ref()) != Some(&row.session_id)
                })
            {
                return false;
            }
            found = true;
        }
        found
    }

    pub(in crate::app) fn start_in_computer(
        &mut self,
        source: &SyncedSession,
        action: SessionShortcut,
        cx: &mut Context<Self>,
    ) {
        if self.is_local_chat()
            || !self.session.transcript.is_empty()
            || self.session.is_processing
            || !self.tab_order.contains(&self.active_tab)
        {
            return;
        }
        if self.session.owns_recall() {
            self.toast("Restore your message or open a new tab first.");
        } else if self.computer_start_current(source, action) {
            self.start_computer_session(source.clone(), action, None, cx);
        } else {
            self.toast("Session changed. Choose a destination again.");
        }
        cx.notify();
    }

    /// Hold and map actions insert a neighbor. An empty-editor choice
    /// already owns its destination tab, composer and pending attachments.
    fn start_computer_session(
        &mut self,
        source: SyncedSession,
        action: SessionShortcut,
        after: Option<Shortcut>,
        cx: &mut Context<Self>,
    ) {
        let started = Instant::now();
        let generation = self.auth_generation;
        let Some(account) = self.account.clone() else {
            return;
        };
        if self.offline || self.phone_offline() {
            self.toast("Connect to start a computer session");
            return;
        }
        let id = source.session_id.clone();
        if !self.synced.starting_sessions.insert(id.clone()) {
            self.toast("Still waiting for the computer…");
            return;
        }
        let mut existing = Vec::new();
        if let Some(shortcut) = &after {
            if !self.insert_workspace_tab_after(shortcut.tab, cx) {
                self.synced.starting_sessions.remove(&id);
                return;
            }
        } else {
            // The reused editor may predate a lazy tab. Only allow a receipt
            // to merge a newly discovered child, never a known session.
            existing.extend(self.synced.sessions.iter().map(|s| s.session_id.clone()));
            existing.extend(self.session.session_id.clone());
            existing.extend(self.parked.iter().filter_map(|p| p.session.session_id.clone()));
            haptics::play(Haptic::Selection);
            self.claim_cloud_tab();
            self.cancel_voice(cx);
            if let Some(connection) = self.connection.take() {
                connection.stop();
            }
            // Reset the Cloud pump epoch too: a stopped socket can still
            // deliver Attached/History or flush a pending external prompt.
            self.session = Default::default();
            self.open_started = None;
            self.waking_draft = None;
            self.auto_send = None;
            self.follow = true;
        }
        let draft = self.active_tab;
        let machine = clean(source.host.as_deref()).unwrap_or("Computer").to_owned();
        if action == SessionShortcut::Repo {
            // Show what was tapped, without giving this tab the source's
            // working directory, Git state, model, ID or sending authority.
            self.session.selected_repo = crate::app::session_facts::repo(source.cwd.as_deref());
        } else if after.is_none() && action == SessionShortcut::Home {
            // Leave the picker without treating the source cwd as home.
            self.session.selected_repo = Some("~".into());
        }
        self.session.computer_draft = Some(machine.clone());
        self.session.session_title = Some(format!("Starting on {machine}…"));
        self.session.phase = ConnectionPhase::Provisioning {
            message: format!("Starting session on {machine}…"),
        };
        self.stream_motion.reset();
        timing::stage("ui_computer_start_to_tab", started.elapsed());

        cx.spawn(async move |this, cx| {
            let waiting = |app: &MobileApp| {
                app.tab_order.contains(&draft)
                    && app.tab_session(draft).is_some_and(|s| {
                        s.computer_draft.as_ref() == Some(&machine)
                            && matches!(s.phase, ConnectionPhase::Provisioning { .. })
                            && s.session_id.is_none()
                            && s.connection_epoch == 0
                            && s.transcript.is_empty()
                    })
                    && app.computer_session(draft).is_none()
            };
            let current = |app: &MobileApp| {
                if app.offline || !app.synced_request_current(&account, generation) || !waiting(app) {
                    return false;
                }
                let Some(shortcut) = &after else {
                    return app.computer_start_current(&source, action);
                };
                // A parked chat may have no transcript poll. A newer
                // inventory can still withdraw its receiver or capability.
                app.tab_order.contains(&shortcut.tab)
                    && app.tab_shortcut(shortcut.tab, action) == *shortcut
                    && app.synced.sessions.iter().all(|s| s.session_id != id
                        || s.updated_at_ms < source.updated_at_ms
                        || (s.host == source.host && s.supports_session_actions()))
            };
            let result = confirm_computer_start(
                action,
                &source,
                &account,
                started,
                || this.read_with(&*cx, |app, _| {
                    current(app).then_some(app.active_tab == draft && app.screen == Screen::Chat)
                }).ok().flatten(),
                cx,
            )
            .await;
            let _ = this.update(cx, |app, cx| {
                if !app.synced_request_current(&account, generation)
                    || !app.synced.starting_sessions.remove(&id)
                    || !waiting(app)
                {
                    return;
                }
                let result = if current(app) {
                    result.and_then(|open| {
                        if existing.contains(&open.session.session_id) {
                            return Err("Computer did not return a new session".into());
                        }
                        app.bind_computer_draft(draft, open, cx)
                    })
                } else {
                    Err(CHANGED.to_owned())
                };
                match result {
                    Ok(()) => {
                        timing::stage("ui_computer_start_to_ready", started.elapsed());
                        if app.active_tab == draft && app.has_local_history(draft) {
                            let label = match action {
                                SessionShortcut::Fork => "ui_computer_fork_to_history",
                                SessionShortcut::Repo => "ui_computer_repo_to_history",
                                SessionShortcut::Home => "ui_computer_home_to_history",
                            };
                            timing::stage(label, started.elapsed());
                        }
                    }
                    Err(error) => {
                        // Even an uncertain POST must not become a Cloud tab,
                        // auto-retry, or discard typing made during the wait.
                        if let Some(s) = app.local_session_mut(draft) {
                            s.session_title = Some(format!("Draft · {machine}"));
                            s.phase = ConnectionPhase::Failed {
                                reason: error.clone(),
                            };
                            s.error_banner = Some(error);
                        }
                        haptics::play(Haptic::Error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::app) fn shortcut_input(&self) -> Option<&Entity<TextInput>> {
        self.synced.shortcut_sheet.as_ref()?.input.as_ref()
    }

    fn confirm_shortcut(&mut self, choice: Option<(Workspace, String)>, cx: &mut Context<Self>) {
        let Some(sheet) = self.synced.shortcut_sheet.as_ref() else {
            return;
        };
        let shortcut = &sheet.shortcut;
        let tab = shortcut.tab;
        if self.tab_shortcut(tab, shortcut.action) != *shortcut {
            self.dismiss_shortcut(cx);
            self.toast("Session changed. Open the menu again.");
            return;
        }
        let text = sheet
            .input
            .as_ref()
            .map(|i| i.read(cx).text().trim().to_string())
            .unwrap_or_default();
        match shortcut.action {
            SessionShortcut::Repo => {
                let workspace = match shortcut.target {
                    Target::ChooseRepo(workspace) => workspace,
                    _ => Workspace::Discover,
                };
                let (workspace, path) = choice.unwrap_or((workspace, text));
                let Some(dir) = normalize_dir(&path) else {
                    self.toast("Use an absolute path");
                    cx.notify();
                    return;
                };
                self.fresh_session(tab, workspace, Some(dir), cx);
            }
            SessionShortcut::Home => self.fresh_session(tab, Workspace::Discover, None, cx),
            SessionShortcut::Fork => {
                let Some(session) = self.computer_session(tab).cloned() else {
                    return;
                };
                let Some(account) = self.account.clone() else {
                    return;
                };
                if text.is_empty() {
                    self.toast("Enter a first message");
                } else if self.phone_offline() {
                    self.toast("Phone offline. First message kept for review.");
                } else if self.offline {
                    self.toast("Connect to fork in Cloud");
                } else if !self.copy_available(&session) {
                    self.toast("Wait for this chat to finish syncing");
                } else {
                    self.synced.fork_editor = self.shortcut_input().map(Entity::entity_id);
                    self.blur_on_render = true;
                    if !self.synced.known_serverless(&session) {
                        self.focus_tab(tab, cx);
                    }
                    self.start_explicit_copy(account, session, text, cx);
                    self.toast("Preparing Cloud copy…");
                }
                cx.notify();
                return;
            }
        }
        self.dismiss_shortcut(cx);
    }

    pub(super) fn dismiss_shortcut(&mut self, cx: &mut Context<Self>) {
        self.synced.shortcut_sheet = None;
        self.blur_on_render = true;
        cx.notify();
    }

    pub(in crate::app) fn render_shortcut_sheet(
        &self,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let sheet = self.synced.shortcut_sheet.as_ref()?;
        let shortcut = &sheet.shortcut;
        let sending = sheet
            .input
            .as_ref()
            .is_some_and(|i| self.synced.fork_editor == Some(i.entity_id()));
        let (title, note, button) = match shortcut.action {
            SessionShortcut::Fork if self.hosted_computer(shortcut.tab) => (
                "Copy to Cloud",
                "Start a separate chat from the last computer sync. Newer replies may be missing. Files and running tools stay where they are.",
                "Create Cloud copy",
            ),
            SessionShortcut::Fork => (
                "Fork in Cloud",
                "Send a first message to copy the synced text. Files and tools stay on your computer.",
                "Send in Cloud",
            ),
            SessionShortcut::Home => (
                "Cloud home",
                "Open a fresh tab in your Cloud home directory?",
                "Open in Cloud",
            ),
            SessionShortcut::Repo => (
                "Cloud repo",
                "Choose or enter a Cloud checkout. No files are copied.",
                "Open in Cloud",
            ),
        };
        let action = |key: &'static str, text: &'static str| {
            div()
                .id(key)
                .debug_selector(move || key.into())
                .a11y_button(text)
                .flex_none()
                .min_h(px(44.))
                .px(px(8.))
                .flex()
                .items_center()
                .cursor_pointer()
                .child(label(text, t.accent, 14.))
        };
        let mut body = div()
            .id("session-options")
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(16.))
            .pb(px(12.))
            .child(label(title, t.text_strong, 16.).flex_none());
        if !self.keyboard_up && shortcut.target == Target::OfferCloud {
            let reason = if self
                .computer_session(shortcut.tab)
                .is_some_and(SyncedSession::can_message)
            {
                "Update Jcode on your computer and reconnect to start sessions there. This action uses Cloud instead."
            } else {
                "This session isn’t running on your computer."
            };
            body = body.child(label(reason, t.text, 13.).flex_none());
        }
        if !self.keyboard_up {
            body = body.child(label(note, t.text_secondary, 13.).flex_none());
        }
        if !self.keyboard_up
            && shortcut.action == SessionShortcut::Repo
            && let Some(source) = self.tab_session(shortcut.tab)
        {
            let catalog = self.cloud_catalog(source);
            if let Some(first) = catalog.first() {
                let workspace = Workspace::for_session(&first.session_id);
                for (i, path) in recent_dirs::recent_dirs(catalog).into_iter().enumerate() {
                    body = body.child(
                        div()
                            .id(("shortcut-dir", i))
                            .debug_selector(move || format!("shortcut-dir-{i}"))
                            .a11y_button(format!("Open in Cloud: {path}"))
                            .min_h(px(44.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .child(label(path.clone(), t.accent, 13.).truncate())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm_shortcut(Some((workspace, path.clone())), cx)
                            })),
                    );
                }
            }
        }
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .flex_col()
                .bg(gpui::black().opacity(0.5))
                .child(
                    div()
                        .id("shortcut-dismiss")
                        .flex_1()
                        .min_h(px(8.))
                        .on_click(cx.listener(|this, _, _, cx| this.dismiss_shortcut(cx))),
                )
                .child(
                    div()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .bg(t.background)
                        .rounded_t(px(18.))
                        .pt(px(16.))
                        .child(body)
                        .when_some(sheet.input.clone().filter(|_| !sending), |d, input| {
                            d.child(
                                div()
                                    .id("shortcut-input")
                                    .debug_selector(|| "shortcut-input".into())
                                    .flex_none()
                                    .px(px(16.))
                                    .child(input),
                            )
                        })
                        .child(
                            div()
                                .flex_none()
                                .px(px(8.))
                                .flex()
                                .justify_between()
                                .child(
                                    action(
                                        "shortcut-cancel",
                                        if sending { "Hide" } else { "Cancel" },
                                    )
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.dismiss_shortcut(cx)),
                                    ),
                                )
                                .when(sending, |d| {
                                    d.items_center()
                                        .child(label("Forking in Cloud…", t.text, 13.))
                                })
                                .when(!sending, |d| {
                                    d.child(action("shortcut-confirm", button).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.confirm_shortcut(None, cx)
                                        }),
                                    ))
                                }),
                        ),
                )
                .into_any_element(),
        )
    }
}
