//! Synced computer history and delivery to sessions still running there.
use super::{MobileApp, same_account};
use crate::app::connection_feedback::ReadOutage;
#[path = "synced_history.rs"]
mod history;
#[path = "native_continuity.rs"]
mod native;
use history::{History, Tail};
#[cfg(test)]
use jcode_mobile_core::mobile_sync::SyncedTranscript;
use crate::app::niri_layout::Tile;
use gpui::{AppContext, Context};
use jcode_mobile_core::{
    SessionImage,
    mobile_sync::{self, Command, ReadFailure, SyncedSession},
    session::{ConnectionPhase, LinkHealth, SessionState},
};
use std::time::{Duration, Instant, SystemTime};

const DELIVERY_UNCERTAIN: &str = "Delivery is uncertain. Check the computer before sending again. This message will not be retried automatically.";

#[cfg(test)]
#[path = "synced_chat_tests.rs"]
mod tests;

enum LocalPoll {
    Transcript(Result<Tail, ReadFailure>),
    Command {
        expected: String,
        result: Result<Command, ReadFailure>,
    },
}

/// A ready child's bounded first window, reduced on the HTTP executor just
/// like an ordinary history poll. Only the owning active draft can install it.
pub(super) struct ComputerStart {
    pub(super) session: SyncedSession,
    initial: Option<(Instant, Tail)>,
}

impl ComputerStart {
    pub(super) fn probe(
        account: &jcode_mobile_core::Account,
        id: &str,
        foreground: bool,
    ) -> Result<Option<Self>, String> {
        let started = Instant::now();
        let Some(open) = mobile_sync::probe_computer_open(account, id, foreground)? else {
            return Ok(None);
        };
        Ok(Some(match open {
            mobile_sync::ComputerOpen::Metadata(session) => session.into(),
            mobile_sync::ComputerOpen::Window(window) => Self {
                session: window.session.clone(),
                initial: Some((started, Tail::from(window))),
            },
        }))
    }
}

impl From<SyncedSession> for ComputerStart {
    fn from(session: SyncedSession) -> Self {
        Self { session, initial: None }
    }
}

// Relay history and the follow-up hosted read can each stall. Race only
// the existing GET against a timer, never a probe or a second request. The
// command loop remains independent so receipts can arrive while we wait.
async fn observe_read<T: Unpin + 'static>(
    request: gpui::Task<T>,
    this: &gpui::WeakEntity<MobileApp>,
    cx: &mut gpui::AsyncApp,
    tab: u64,
    account: &jcode_mobile_core::Account,
    generation: u64,
    poll_generation: u64,
) -> T {
    use futures::future::{Either, select};
    let delay = cx.background_executor().timer(crate::app::connection_feedback::SLOW_AFTER);
    match select(request, delay).await {
        Either::Left((result, _)) => result,
        Either::Right((_, pending)) => {
            let _ = this.update(cx, |app, cx| {
                if app.active_tab == tab && app.local_chat_current(tab, account, generation)
                    && app.synced.chats[&tab].poll_generation == poll_generation
                    && app.session.phase == ConnectionPhase::Connected
                {
                    app.session.link_health = LinkHealth::Slow;
                    cx.notify();
                }
            });
            pending.await
        }
    }
}

async fn fetch_local_poll(
    account: jcode_mobile_core::Account,
    id: String,
    pending: Option<String>,
    command_poll: bool,
    metadata_only: bool,
    revision: Option<String>,
) -> LocalPoll {
    let request = move || {
        if command_poll {
            let expected = pending.expect("command polls require a pending command");
            LocalPoll::Command {
                result: mobile_sync::read_command(&account, &expected),
                expected,
            }
        } else if metadata_only {
            // Parked chats and verified hosted histories only need presence.
            LocalPoll::Transcript(mobile_sync::read_lookup(&account, &id).map(Tail::metadata))
        } else {
            LocalPoll::Transcript(mobile_sync::read_transcript_window(
                &account, &id, None, revision.as_deref(),
            ).map(Tail::from))
        }
    };
    #[cfg(not(test))]
    {
        request()
    }
    #[cfg(test)]
    {
        // GPUI's deterministic scheduler runs background futures inline.
        // Keep real blocking HTTP off that thread so loop tests can hold a
        // history response open while pumping command completion callbacks.
        let (send, receive) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let _ = send.send(request());
        });
        receive.await.expect("HTTP fixture request worker panicked")
    }
}

pub(super) struct LocalChat {
    session: SyncedSession,
    // The relay can be reachable while the computer is no longer accepting
    // messages. Neither is evidence about a hosted gateway or the phone.
    relay_outage: Option<ReadOutage>,
    receipt_outage: Option<ReadOutage>,
    inactive_since: Option<SystemTime>,
    // Transcript polls can carry a newer account report than the catalog.
    // A swipe-only history read never renews the displayed route or limits.
    context_poll_ms: Option<u64>,
    // Only an explicit report (typed list or legacy sandbox) renews this.
    environments_until_ms: Option<u64>,
    // A transcript can predate the last live inventory. It must not move a
    // window back to an old workspace or erase a newer position.
    tile: Option<Tile>,
    submitting: bool,
    pending: Option<String>,
    uncertain: bool,
    delivery_error: Option<String>,
    poll_generation: u64,
    history: History,
    native: native::NativeChat,
    submitted_images: Vec<SessionImage>,
    // A pulled message, unlike a typed one, never borrows the composer.
    // Preserve the single submission until receipt or explicit review.
    submitted_voice: Option<String>,
    voice_review: Option<(String, Vec<SessionImage>)>,
    // A reopened tab has a new draft lifetime even when its text happens to
    // match the message submitted before closure.
    submission_closed: bool,
}

// A POST and a parked draft share the original allocation. A fresh pick of
// the same clip gets a new one, even though its content-based id is identical.
fn same_pick(a: &SessionImage, b: &SessionImage) -> bool {
    std::sync::Arc::ptr_eq(&a.bytes, &b.bytes)
}

impl LocalChat {
    fn new(session: SyncedSession, observed_ms: u64) -> Self {
        Self {
            tile: Tile::from_session(&session),
            environments_until_ms: (session.live_environments().is_some()
                || crate::app::session_facts::live_legacy_sandbox(&session))
                .then(|| observed_ms.saturating_add(super::LIVE_FOR_MS)),
            session,
            relay_outage: None,
            receipt_outage: None,
            inactive_since: None,
            context_poll_ms: None,
            submitting: false,
            pending: None,
            uncertain: false,
            delivery_error: None,
            poll_generation: 0,
            history: History::default(),
            native: native::NativeChat::default(),
            submitted_images: Vec::new(),
            submitted_voice: None,
            voice_review: None,
            submission_closed: false,
        }
    }

    /// The caller has already matched the session id. Missing (including
    /// malformed) metadata is not an empty snapshot. Don't keep a previous
    /// report through a host/runtime change or a lapse in live presence.
    fn merge_environments(&mut self, live: Option<&mut mobile_sync::LiveContext>, host: Option<&str>, now: u64) {
        let Some(next) = live.filter(|c| c.runtime.as_deref() == Some("serverless")) else {
            self.environments_until_ms = None;
            return;
        };
        if next.execution_environments.is_some() {
            self.environments_until_ms = Some(now.saturating_add(super::LIVE_FOR_MS));
        } else if self.session.host.as_deref() == host && self.environments_until_ms.is_some_and(|end| end > now)
            && let Some(rows) = self.session.live_environments()
        {
            next.execution_environments = Some(rows.to_vec());
        } else if crate::app::session_facts::legacy_sandbox(next, host) {
            self.environments_until_ms = Some(now.saturating_add(super::LIVE_FOR_MS));
        } else {
            self.environments_until_ms = None;
        }
    }

    fn finish_voice_submission(&mut self, delivered: bool) {
        if let Some(text) = self.submitted_voice.take() {
            let images = std::mem::take(&mut self.submitted_images);
            if !delivered {
                self.voice_review = Some((text, images));
            }
        }
    }
}

impl MobileApp {
    pub(in crate::app) fn relay_outage(&self, tab: u64) -> Option<ReadOutage> {
        self.synced.chats.get(&tab)?.relay_outage
    }

    pub(in crate::app) fn receipt_outage(&self, tab: u64) -> Option<ReadOutage> {
        let chat = self.synced.chats.get(&tab)?;
        if chat.pending.is_some() { return chat.receipt_outage; }
        let transfer = self.synced.polling.as_ref()?;
        self.synced.transfer_outage.filter(|_| self.synced.commands.iter().any(|c| {
            c.command_id == *transfer && c.kind == "transfer"
                && c.session_id.as_ref() == Some(&chat.session.session_id)
                && matches!(c.status.as_str(), "queued" | "running")
        }))
    }

    pub(in crate::app) fn computer_inactive_since(&self, tab: u64) -> Option<SystemTime> {
        self.synced.chats.get(&tab)?.inactive_since
    }

    pub(in crate::app) fn computer_session(&self, tab: u64) -> Option<&SyncedSession> {
        let chat = self.synced.chats.get(&tab)?;
        Some(&chat.session)
    }

    pub(in crate::app) fn computer_context_poll_ms(&self, tab: u64) -> Option<u64> {
        self.synced.chats.get(&tab)?.context_poll_ms
    }

    pub(in crate::app) fn computer_environments_until_ms(&self, tab: u64) -> Option<u64> {
        self.synced.chats.get(&tab)?.environments_until_ms
    }

    pub(in crate::app) fn laptop_tile(&self, tab: u64) -> Option<&Tile> {
        self.synced.chats.get(&tab)?.tile.as_ref()
    }

    pub(super) fn refresh_laptop_tiles(&mut self, sessions: &[SyncedSession]) {
        let by_id: std::collections::HashMap<_, _> = sessions.iter()
            .filter(|s| s.can_message())
            .map(|s| (s.session_id.as_str(), s)).collect();
        for chat in self.synced.chats.values_mut() {
            chat.tile = by_id.get(chat.session.session_id.as_str())
                .and_then(|session| Tile::from_session(session));
        }
        // A lazy or idle tab has no transcript poll. Keep the cheap summary
        // current without attaching it or making the preview a network client.
        let now = crate::app::sidebar::now_ms();
        for parked in &mut self.parked {
            let Some(chat) = self.synced.chats.get_mut(&parked.id) else { continue };
            if chat.native.protected() { continue; }
            let Some(row) = by_id.get(chat.session.session_id.as_str()) else {
                chat.environments_until_ms = None;
                continue;
            };
            if row.updated_at_ms < chat.session.updated_at_ms { continue; }
            // Preview metadata can change while a parked tab has no poll.
            // Neither the list nor the preview owns that tab's delivery state.
            let mut context = row.context.clone();
            chat.merge_environments(context.as_mut(), row.host.as_deref(), now);
            chat.session.context = context;
            chat.context_poll_ms = None;
            chat.session.host.clone_from(&row.host);
            chat.session.model.clone_from(&row.model);
            chat.session.cwd.clone_from(&row.cwd);
            chat.session.transcript_bytes = row.transcript_bytes;
            chat.session.message_count = row.message_count;
            parked.session.working_dir.clone_from(&row.cwd);
            if chat.session.todos != row.todos {
                parked.session.todo_state = row.todo_snapshot();
                chat.session.todos.clone_from(&row.todos);
            }
        }
        self.order_laptop_tabs();
    }

    fn opening_computer_session(session: &SyncedSession) -> SessionState {
        let mut state = SessionState::default();
        state.session_id = Some(session.session_id.clone());
        state.session_title = Some(session.display_title());
        state.working_dir = session.cwd.clone();
        state.todo_state = session.todo_snapshot();
        state.is_processing = session.busy;
        state.phase = ConnectionPhase::Provisioning { message: "Opening computer session…".into() };
        state
    }

    /// The editor already owns its tab, draft, and attachments. Only install
    /// the confirmed identity and transport. A parked editor stays parked.
    pub(super) fn bind_computer_draft(
        &mut self,
        tab: u64,
        start: ComputerStart,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let ComputerStart { session, initial } = start;
        let id = &session.session_id;
        if self.synced.layout.history.dismissed(id) {
            return Err("Computer session closed".into());
        }
        // Inventory can beat the receipt. Absorb only a new, unopened row
        // from this same computer. Never replace a user-owned or Cloud tab,
        // or take over an unresolved delivery from a previously closed chat.
        let conflict = "Session already open. Your draft was not sent.";
        if self.session.session_id.as_ref() == Some(id) {
            return Err(conflict.into());
        }
        let mut discovered_tile = None;
        if let Some(p) = self.parked.iter().find(|p| p.session.session_id.as_ref() == Some(id)) {
            let other = p.id;
            if other <= tab || !p.lazy_startup || p.connection.is_some()
                || p.auto_send.is_some() || !p.attachments.is_empty() || self.media_owns_tab(other)
                || !p.preview_composer.read(cx).text().is_empty()
                || !self.computer_session(other).is_some_and(|s| s.session_id == *id && s.host == session.host)
                || self.pending_computer_delivery(other)
            {
                return Err(conflict.into());
            }
            discovered_tile = self.synced.chats.get_mut(&other).and_then(|chat| chat.tile.take());
            self.remove_tab(other, false, cx);
        }
        if self.synced.chats.values().any(|chat| chat.session.session_id == *id) {
            return Err("Session already has a pending delivery".into());
        }
        let state = self.local_session_mut(tab).ok_or("Session closed")?;
        *state = Self::opening_computer_session(&session);
        self.synced.remember_runtime(&session);
        let mut chat = LocalChat::new(session, crate::app::sidebar::now_ms());
        chat.tile = discovered_tile.or(chat.tile);
        self.synced.chats.insert(tab, chat);
        self.order_laptop_tabs();
        if tab == self.active_tab {
            self.remember_active_tab();
            self.poll_local_chat(tab, initial, cx);
        }
        Ok(())
    }

    pub(super) fn seed_startup_local(&mut self, session: &SyncedSession, cx: &mut Context<Self>) {
        self.synced.remember_runtime(session);
        let state = Self::opening_computer_session(session);
        // An unresolved send can retain ownership even after its tab closes.
        if self
            .synced
            .chats
            .values()
            .any(|chat| chat.session.session_id == session.session_id)
        {
            return;
        }
        // Cloud and computer lists can arrive in either order. An unopened
        // placeholder has no transport to tear down. Never take ownership of
        // an already attached cloud connection or replace its conversation.
        let placeholder = self
            .parked
            .iter_mut()
            .find(|p| p.lazy_startup && p.session.session_id.as_ref() == Some(&session.session_id));
        let tab = if let Some(p) = placeholder {
            p.session = state;
            Some(p.id)
        } else {
            self.seed_startup_tab(state, cx)
        };
        if let Some(tab) = tab {
            self.synced
                .chats
                .entry(tab)
                .or_insert_with(|| LocalChat::new(session.clone(), crate::app::sidebar::now_ms()));
        }
    }

    pub(in crate::app) fn activate_startup_local(&mut self, cx: &mut Context<Self>) {
        self.reconnect_local_chat(cx);
    }

    pub(in crate::app) fn forget_local_chat(&mut self, tab: u64, cx: &Context<Self>) {
        self.retain_native_draft(tab, cx);
        if let Some(chat) = self.synced.chats.get_mut(&tab) {
            // Closing UI is not a delivery acknowledgement. Keep unresolved
            // commands account-scoped so reopening cannot issue duplicates.
            chat.poll_generation = chat.poll_generation.wrapping_add(1);
            chat.environments_until_ms = None;
            // A retained send does not retain the displayed transcript. Never
            // validate a newly created, empty tab with the discarded page.
            chat.history = History::default();
            chat.native.end_poll(true);
            if chat.submitting {
                chat.submission_closed = true;
            }
            if chat.submitting || chat.pending.is_some() || chat.uncertain || chat.voice_review.is_some()
                || chat.native.protected()
            {
                return;
            }
        }
        self.synced.chats.remove(&tab);
    }

    pub(in crate::app) fn local_delivery_uncertain(&self, session: &SessionState) -> bool {
        self.synced.chats.values().any(|chat| {
            session.session_id.as_ref() == Some(&chat.session.session_id) && chat.uncertain
        })
    }

    /// An ordinary send in flight or waiting for a command receipt. An
    /// ambiguous POST, a transfer and a hosted send have separate controls.
    pub(in crate::app) fn awaiting_message_receipt(&self, tab: u64) -> bool {
        self.synced.chats.get(&tab).is_some_and(|chat| chat.submitting || chat.pending.is_some())
    }

    pub(in crate::app) fn pending_computer_delivery(&self, tab: u64) -> bool {
        self.synced.chats.get(&tab).is_some_and(|chat| {
            chat.uncertain || chat.submitting || chat.pending.is_some() || chat.native.pending()
                || self.local_transfer_in_flight(&chat.session.session_id)
                || (self.synced.uncertain_submission
                    && (self.synced.submitted_draft.as_ref()
                        .is_some_and(|(id, _)| *id == chat.session.session_id)
                        || self.synced.uncertain_command.as_ref()
                            .is_some_and(|(_, id)| *id == chat.session.session_id)))
        })
    }

    /// Acknowledge uncertainty without resending anything. The user must check
    /// the computer and explicitly press send again if still needed.
    pub(in crate::app) fn acknowledge_local_delivery(&mut self, cx: &mut Context<Self>) {
        if let Some(chat) = self.synced.chats.get_mut(&self.active_tab) {
            chat.uncertain = false;
            // Acknowledging an uncertain delivery cannot clear a read outage.
            if self.session.error_banner.as_deref().is_some_and(|error| {
                error == DELIVERY_UNCERTAIN || error.starts_with("Message delivery uncertain: ")
            }) {
                self.session.error_banner = None;
            }
            cx.notify();
        }
    }

    /// Returning true means the local target was handled without SSH attach.
    pub(in crate::app) fn route_known_local_chat(
        &mut self,
        id: &str,
        reply: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        // Drawer and notification opens both pass here before taking their
        // same-ID shortcut. A deferred session behind an empty Inbox is hidden.
        if self.session.session_id.as_deref() == Some(id) {
            self.reveal_review_tab(cx);
        }
        let session = self
            .synced
            .chats
            .values()
            .find(|chat| chat.session.session_id == id)
            .map(|chat| chat.session.clone())
            .or_else(|| {
                self.synced
                    .sessions
                    .iter()
                    .find(|session| session.session_id == id && session.can_transfer())
                    .cloned()
            });
        let Some(session) = session else {
            return false;
        };
        self.open_local_chat(session, reply, cx);
        true
    }

    pub(in crate::app) fn session_is_local_chat(&self, session: &SessionState) -> bool {
        if session.computer_draft.is_some() {
            return true;
        }
        session.session_id.as_ref().is_some_and(|id| {
            self.synced
                .chats
                .values()
                .any(|chat| &chat.session.session_id == id)
        })
    }

    pub(in crate::app) fn local_transfer_in_flight(&self, session_id: &str) -> bool {
        if self.synced.submitting
            && self
                .synced
                .submitted_draft
                .as_ref()
                .is_some_and(|(id, _)| id == session_id)
        {
            return true;
        }
        self.synced.commands.iter().any(|c| {
            c.kind == "transfer"
                && c.session_id.as_deref() == Some(session_id)
                && matches!(c.status.as_str(), "queued" | "running")
        })
    }

    pub(in crate::app) fn local_chat_cloud_failover(&self, session: &SessionState) -> bool {
        // A stale catalog row or a failed read must never route a draft to Cloud.
        if session.phase != ConnectionPhase::Connected {
            return false;
        }
        self.synced
            .chats
            .values()
            .find(|chat| session.session_id.as_ref() == Some(&chat.session.session_id))
            .is_some_and(|chat| {
                !chat.session.live
                    && !self.synced.known_serverless(&chat.session)
                    && chat.session.can_transfer()
                    && !chat.submitting
                    && chat.pending.is_none()
                    && !chat.uncertain
            })
    }

    pub(in crate::app) fn local_chat_ready(&self, session: &SessionState) -> bool {
        if let Some(status) = self.native_status_for(session) {
            return status.ready();
        }
        if !matches!(
            session.phase,
            ConnectionPhase::Connected | ConnectionPhase::Provisioning { .. }
        ) {
            return false;
        }
        self.synced
            .chats
            .values()
            .find(|chat| session.session_id.as_ref() == Some(&chat.session.session_id))
            .is_some_and(|chat| {
                !chat.submitting
                    && chat.pending.is_none()
                    && !chat.uncertain
                    && (chat.session.can_message()
                        || (session.phase == ConnectionPhase::Connected
                            && chat.session.can_transfer()
                            && !self.synced.known_serverless(&chat.session)
                            && !self.synced.submitting
                            && !self.synced.uncertain_submission
                            && !self.local_transfer_in_flight(&chat.session.session_id)))
            })
    }

    pub(in crate::app) fn is_local_chat(&self) -> bool {
        self.session.computer_draft.is_some() || self.synced.chats.contains_key(&self.active_tab)
    }

    pub(in crate::app) fn local_chat_host(&self) -> Option<&str> {
        self.session.computer_draft.as_deref()
            .or_else(|| self.computer_session(self.active_tab)?.host.as_deref())
    }

    pub(in crate::app) fn open_local_chat(
        &mut self,
        session: SyncedSession,
        reply: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.account.is_none() || !session.can_transfer() {
            return;
        }
        self.synced.remember_runtime(&session);
        self.keep_current_tab();
        // Archived sessions use the same transcript renderer as live/cloud
        // chats. Sending remains separately gated on the computer being live.
        if !session.can_message() || self.synced.known_serverless(&session) {
            self.synced.selected = Some(session.session_id.clone());
        }
        let existing = self
            .synced
            .chats
            .iter()
            .find(|(tab, chat)| {
                self.tab_order.contains(tab) && chat.session.session_id == session.session_id
            })
            .map(|(tab, _)| *tab);
        let activates_on_focus = existing.is_some_and(|tab| tab != self.active_tab);
        if let Some(tab) = existing {
            if tab != self.active_tab {
                self.focus_tab(tab, cx);
            }
        } else {
            let retained = self
                .synced
                .chats
                .iter()
                .find(|(_, chat)| chat.session.session_id == session.session_id)
                .map(|(tab, _)| *tab);
            let tab = retained.unwrap_or_else(|| {
                let tab = self.next_tab;
                self.next_tab += 1;
                tab
            });
            self.tab_order.push(tab);
            self.park_active(cx);
            self.active_tab = tab;
            self.follow = true;
            self.stream_motion.reset();
            self.session = SessionState::default();
            self.session.session_id = Some(session.session_id.clone());
            self.session.session_title = Some(session.display_title());
            self.session.todo_state = session.todo_snapshot();
            self.session.working_dir.clone_from(&session.cwd);
            self.session.phase = ConnectionPhase::Provisioning { message: "Opening computer session…".into() };
            let seen = self.synced.last_live(&session.session_id).unwrap_or_else(crate::app::sidebar::now_ms);
            self.synced
                .chats
                .entry(tab)
                .or_insert_with(|| LocalChat::new(session, seen));
            self.order_laptop_tabs();
            // Closing an in-flight tab is not proof of delivery. Its retained
            // command owns the submitted photos until an actual acknowledgement.
            if let Some(chat) = self.synced.chats.get(&tab)
                && chat.submitted_voice.is_none()
            {
                self.attach.pending = chat.submitted_images.clone();
            }
            self.restore_native_draft(tab, cx);
        }
        // Existing tabs may have been opened while offline, or their old
        // polling generation may have ended. Opening is also a read-only
        // reconnect, never a resend of a retained command.
        if !activates_on_focus {
            self.reveal_review_tab(cx);
            self.remember_active_tab();
            self.reconnect_local_chat(cx);
        }
        // A notification reply is a draft, never an automatic command.
        if let Some(reply) = reply {
            if self.composer.read(cx).text().is_empty() {
                self.composer
                    .update(cx, |input, cx| input.set_text(reply, cx));
            }
        }
        self.screen = super::Screen::Chat;
        self.model_picker = false;
        self.dir_picker = false;
        self.close_drawer(cx);
        cx.notify();
    }

    pub(super) fn local_session_mut(&mut self, tab: u64) -> Option<&mut SessionState> {
        if self.active_tab == tab {
            Some(&mut self.session)
        } else {
            self.parked
                .iter_mut()
                .find(|p| p.id == tab)
                .map(|p| &mut p.session)
        }
    }

    fn remove_submitted_photos(&mut self, tab: u64, images: &[jcode_mobile_core::SessionImage]) {
        let pending = if self.active_tab == tab {
            Some(&mut self.attach.pending)
        } else {
            self.parked
                .iter_mut()
                .find(|p| p.id == tab)
                .map(|p| &mut p.attachments)
        };
        if let Some(pending) = pending {
            pending.retain(|photo| !images.iter().any(|sent| same_pick(sent, photo)));
        }
    }

    fn local_chat_current(
        &self,
        tab: u64,
        account: &jcode_mobile_core::Account,
        generation: u64,
    ) -> bool {
        self.auth_generation == generation
            && same_account(self.account.as_ref(), account)
            && self.tab_order.contains(&tab)
            && self.synced.chats.get(&tab).is_some_and(|chat| {
                self.tab_session(tab).and_then(|state| state.session_id.as_ref())
                    == Some(&chat.session.session_id)
            })
    }

    fn poll_local_chat(&mut self, tab: u64, initial: Option<(Instant, Tail)>, cx: &mut Context<Self>) {
        for task in self.local_chat_poll_tasks(tab, initial, cx) {
            task.detach();
        }
    }

    pub(in crate::app) fn local_poll_generation(&self) -> Option<u64> {
        self.synced.chats.get(&self.active_tab).map(|chat| chat.poll_generation)
    }

    pub(in crate::app) fn reconnect_local_chat(&mut self, cx: &mut Context<Self>) {
        if self.offline || self.account.is_none() || !self.synced.chats.contains_key(&self.active_tab) {
            return;
        }
        // The session may have reopened on the computer while this tab was
        // parked. Revalidate the destination before offering a Cloud transfer.
        if self.session.phase == ConnectionPhase::Connected
            && !self.synced.chats[&self.active_tab].session.can_message()
        {
            self.session.phase = ConnectionPhase::Provisioning {
                message: "Checking session…".into(),
            };
        }
        self.poll_local_chat(self.active_tab, None, cx);
        cx.notify();
    }

    fn local_chat_poll_tasks(
        &mut self,
        tab: u64,
        initial: Option<(Instant, Tail)>,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::Task<()>> {
        if self.offline {
            return Vec::new();
        }
        let Some(account) = self.account.clone() else {
            return Vec::new();
        };
        let generation = self.auth_generation;
        let Some(chat) = self.synced.chats.get_mut(&tab) else {
            return Vec::new();
        };
        chat.poll_generation = chat.poll_generation.wrapping_add(1);
        let poll_generation = chat.poll_generation;
        chat.native.end_poll(false);
        chat.history.loading_before = None;
        if self.active_tab == tab {
            self.session.link_health = LinkHealth::Healthy;
            chat.history.begin_open(initial.as_ref().map_or_else(Instant::now, |(at, _)| *at));
        }
        // Joining requests would still block receipts behind slow history.
        let mut tasks = Vec::with_capacity(2);
        for command_poll in [false, true] {
            let account = account.clone();
            // A new poll generation never inherits the previous one's skip.
            // Receipt polling is always independent, even on that first tick.
            let mut seeded = !command_poll && initial.is_some();
            tasks.push(cx.spawn(async move |this, cx| {
                loop {
                    let state = this
                        .update(cx, |this, _| {
                            if !this.local_chat_current(tab, &account, generation) {
                                return None;
                            }
                            let chat = this.synced.chats.get(&tab)?;
                            if chat.poll_generation != poll_generation {
                                return None;
                            }
                            let parked = this.active_tab != tab;
                            let needed_while_parked = if command_poll {
                                chat.submitting || chat.pending.is_some()
                            } else {
                                chat.session.busy || chat.native.keep_polling()
                            };
                            if parked && !needed_while_parked {
                                return None;
                            }
                            Some((
                                chat.session.session_id.clone(),
                                chat.pending.clone(),
                                this.offline || this.phone_offline(),
                                parked || (chat.native.projected() && !chat.session.live),
                                chat.history.revision.clone(),
                            ))
                        })
                        .ok()
                        .flatten();
                    let Some((id, pending, offline, metadata_only, revision)) = state else {
                        break;
                    };
                    if !offline && !std::mem::take(&mut seeded) && (!command_poll || pending.is_some()) {
                        let request_account = account.clone();
                        let request = cx.background_spawn(fetch_local_poll(
                            request_account, id, pending, command_poll, metadata_only, revision,
                        ));
                        let result = if command_poll {
                            request.await
                        } else {
                            observe_read(request, &this, cx, tab, &account, generation, poll_generation).await
                        };
                        let next = this
                            .update(cx, |this, cx| {
                                if !this.local_chat_current(tab, &account, generation)
                                    || this.synced.chats[&tab].poll_generation != poll_generation
                                {
                                    return None;
                                }
                                match result {
                                    LocalPoll::Transcript(transcript) => {
                                        if this.apply_local_tail(tab, transcript, None) {
                                            cx.notify();
                                        }
                                        // Even an unchanged relay transcript can accompany a
                                        // new hosted turn. Read only after rechecking ownership.
                                        Some(this.begin_native_read(tab, &account))
                                    }
                                    LocalPoll::Command { expected, result } => {
                                        if this.synced.chats[&tab].pending.as_ref()
                                            == Some(&expected)
                                        {
                                            this.apply_local_command(tab, Some(result));
                                            cx.notify();
                                        }
                                        Some(None)
                                    }
                                }
                            })
                            .ok().flatten();
                        let Some(read) = next else { break };
                        if let Some(read) = read {
                            let owner = account.clone();
                            let request = cx.background_spawn(async move { read.fetch(&owner) });
                            let update = observe_read(request, &this, cx, tab, &account, generation, poll_generation).await;
                            if !this.update(cx, |this, cx| {
                                if !this.local_chat_current(tab, &account, generation)
                                    || this.synced.chats[&tab].poll_generation != poll_generation
                                {
                                    return false;
                                }
                                this.finish_native_read(tab, update, cx);
                                true
                            }).unwrap_or(false) {
                                break;
                            }
                        }
                    }
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                }
            }));
        }
        if let Some((_, tail)) = initial {
            self.apply_local_tail(tab, Ok(tail), None);
        }
        tasks
    }

    fn apply_local_command(
        &mut self,
        tab: u64,
        command: Option<Result<Command, ReadFailure>>,
    ) -> Option<String> {
        let chat = self.synced.chats.get_mut(&tab)?;
        let Some(result) = command else { return chat.delivery_error.clone() };
        let expected = chat.pending.as_ref()?;
        // A failed GET or malformed receipt cannot acknowledge, reject, or
        // authorize a second POST. Only a valid receipt clears this clock.
        let command = match result {
            Ok(command) if &command.command_id == expected => command,
            Ok(_) => return None, // Late reply for a different message.
            Err(failure) => {
                ReadOutage::record(&mut chat.receipt_outage, failure);
                return None;
            }
        };
        let outcome = command.message_complete(&chat.session.session_id);
        if outcome.is_err() && !(command.kind == "message" && command.status == "failed"
            && command.session_id.as_ref() == Some(&chat.session.session_id))
        {
            ReadOutage::record(&mut chat.receipt_outage, ReadFailure::Invalid);
            return None;
        }
        chat.receipt_outage = None;
        match outcome {
            Ok(false) => None,
            Ok(true) => {
                chat.pending = None;
                chat.finish_voice_submission(true);
                let delivered = std::mem::take(&mut chat.submitted_images);
                self.remove_submitted_photos(tab, &delivered);
                None
            }
            Err(error) => {
                chat.pending = None;
                chat.finish_voice_submission(false);
                chat.submitted_images.clear();
                chat.delivery_error = Some(error.clone());
                if let Some(state) = self.local_session_mut(tab) {
                    state.error_banner = Some(error.clone());
                }
                Some(error)
            }
        }
    }

    #[cfg(test)]
    pub(in crate::app) fn apply_local_poll(
        &mut self,
        tab: u64,
        transcript: Result<SyncedTranscript, String>,
        command: Option<Result<Command, String>>,
    ) {
        let error = self.apply_local_command(tab, command.map(|c| c.map_err(|_| ReadFailure::Unreachable)));
        let tail = transcript.map(|transcript| Tail::from(mobile_sync::TranscriptWindow {
            session: transcript.session,
            messages: Some(transcript.messages),
            older: false,
            revision: None,
            prior_prompt: None,
            prompt_count: None,
        }));
        self.apply_local_tail(tab, tail.map_err(|_| mobile_sync::ReadFailure::Unreachable), error);
    }

    pub(in crate::app) fn pending_local_voice(&self) -> Option<(&str, &[SessionImage])> {
        let chat = self.synced.chats.get(&self.active_tab)?;
        Some((chat.submitted_voice.as_deref()?, &chat.submitted_images))
    }

    pub(in crate::app) fn local_voice_review_ready(&self, cx: &Context<Self>) -> Option<bool> {
        let chat = self.synced.chats.get(&self.active_tab)?;
        if chat.uncertain || chat.voice_review.is_none() {
            return None;
        }
        Some(self.composer.read(cx).text().is_empty()
            && self.attach.pending.is_empty()
            && !self.attaching_media()
            && !self.voice.starting
            && self.voice.recording.is_none()
            && !self.voice.busy
            && !self.voice.sending())
    }

    pub(in crate::app) fn review_local_voice(&mut self, cx: &mut Context<Self>) {
        if self.local_voice_review_ready(cx) != Some(true) {
            return;
        }
        let Some(chat) = self.synced.chats.get_mut(&self.active_tab) else { return };
        if let Some((text, images)) = chat.voice_review.take() {
            self.composer.update(cx, |input, cx| input.set_text(text, cx));
            self.attach.pending = images;
            if self.session.error_banner == chat.delivery_error {
                self.session.error_banner = None;
            }
            chat.delivery_error = None;
            cx.notify();
        }
    }

    pub(in crate::app) fn local_voice_ready(&self) -> bool {
        !self.offline && self.account.is_some()
            && self.native_status_for(&self.session).is_none()
            && self.session.phase == ConnectionPhase::Connected
            && !self.session.is_processing
            && !self.pending_computer_delivery(self.active_tab)
            && self.synced.chats.get(&self.active_tab).is_some_and(|chat| {
                chat.session.can_message() && !chat.session.busy
                    && self.session.session_id.as_ref() == Some(&chat.session.session_id)
                    && chat.voice_review.is_none()
            })
    }

    pub(in crate::app) fn send_local_voice(
        &mut self,
        text: &str,
        images: &[SessionImage],
        cx: &mut Context<Self>,
    ) -> bool {
        self.local_voice_ready() && self.submit_local_message(text.to_owned(), images.to_vec(), true, cx)
    }

    pub(in crate::app) fn send_local_draft(&mut self, cx: &mut Context<Self>) {
        if self.native_status_for(&self.session).is_some() {
            self.send_native_draft(cx);
            return;
        }
        let submitted = self.composer.read(cx).text().trim().to_string();
        self.submit_local_message(submitted, self.attach.pending.clone(), false, cx);
    }

    fn submit_local_message(
        &mut self,
        submitted: String,
        images: Vec<SessionImage>,
        voice: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.offline || self.native_status_for(&self.session).is_some() || !self.local_chat_ready(&self.session)
            || (submitted.is_empty() && images.is_empty())
        {
            return false;
        }
        if let Err(error) = mobile_sync::validate_message_images(&images) {
            self.session.error_banner = Some(error);
            cx.notify();
            return false;
        }
        let text = if submitted.is_empty() {
            crate::app::attachments::caption(&images)
        } else {
            submitted.clone()
        };
        let Some(account) = self.account.clone() else {
            return false;
        };
        let tab = self.active_tab;
        let Some(chat) = self.synced.chats.get_mut(&tab) else {
            return false;
        };
        if chat.submitting || chat.pending.is_some() || chat.uncertain {
            return false;
        }
        if !chat.session.can_message() {
            // A pull may never authorize a Cloud transfer.
            if voice || !chat.session.can_transfer() {
                return false;
            }
            if !images.is_empty() {
                self.session.error_banner = Some(
                    "Move this session to the cloud with a text message before attaching media."
                        .into(),
                );
                cx.notify();
                return false;
            }
            let session = chat.session.clone();
            self.submit_local_chat_cloud_failover(session, submitted, cx);
            return false;
        }
        if self.session.phase != ConnectionPhase::Connected {
            return false;
        }
        #[cfg(any(test, all(target_os = "android", debug_assertions)))]
        {
            self.debug_share_probe.submitted_count += 1;
        }
        chat.submitting = true;
        chat.submission_closed = false;
        chat.submitted_images = images.clone();
        chat.submitted_voice = voice.then(|| submitted.clone());
        chat.delivery_error = None;
        self.session.error_banner = None;
        let session = chat.session.clone();
        self.prompt_returns_to_inbox(Self::computer_review_id(&session));
        let generation = self.auth_generation;
        let expected = account.clone();
        let task = cx.background_spawn(async move {
            mobile_sync::message_with_images(&account, &session, &text, &images)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.complete_local_submission(tab, &expected, generation, &submitted, result, cx);
            });
        })
        .detach();
        cx.notify();
        true
    }

    fn complete_local_submission(
        &mut self,
        tab: u64,
        account: &jcode_mobile_core::Account,
        generation: u64,
        submitted: &str,
        result: Result<Command, String>,
        cx: &mut Context<Self>,
    ) {
        // A POST already in flight still owns its retained delivery record
        // after tab closure. Account changes remain a hard fence.
        if self.auth_generation != generation
            || !same_account(self.account.as_ref(), account)
            || !self.synced.chats.contains_key(&tab)
        {
            return;
        }
        let picking = self.media_owns_tab(tab);
        let chat = self.synced.chats.get_mut(&tab).unwrap();
        chat.submitting = false;
        let submission_closed = chat.submission_closed;
        let voice = chat.submitted_voice.is_some();
        let result = result.and_then(|command| {
            let complete = command.message_complete(&chat.session.session_id)?;
            Ok((command, complete))
        });
        match result {
            Ok((command, complete)) => {
                // POST may already return a terminal acknowledgement. Only
                // queued/running commands need another status poll.
                chat.pending = (!complete).then_some(command.command_id);
                chat.receipt_outage = None;
                // Compare before a terminal POST removes its own attachments.
                // A new clip can reuse the caption, including while still picking.
                let owns_caption = |text: &str, draft: &[SessionImage]| {
                    !voice && !picking && text.trim() == submitted
                        && draft.len() == chat.submitted_images.len()
                        && draft.iter().zip(&chat.submitted_images).all(|(a, b)| same_pick(a, b))
                };
                let active = self.active_tab == tab && !submission_closed;
                if active {
                    if owns_caption(self.composer.read(cx).text(), &self.attach.pending) {
                        self.composer.update(cx, |input, cx| input.set_text("", cx));
                    }
                } else if let Some(p) = self
                    .parked
                    .iter_mut()
                    .find(|p| p.id == tab && !submission_closed)
                {
                    if owns_caption(p.preview_composer.read(cx).text(), &p.attachments) {
                        p.draft = Default::default();
                        p.preview_composer
                            .update(cx, |input, cx| input.set_text("", cx));
                    }
                }
                if complete {
                    chat.finish_voice_submission(true);
                    let images = std::mem::take(&mut chat.submitted_images);
                    self.remove_submitted_photos(tab, &images);
                }
                if active {
                    self.feel_sent();
                    self.follow = true;
                }
            }
            Err(e) => {
                chat.finish_voice_submission(false);
                chat.uncertain = true;
                if let Some(state) = self.local_session_mut(tab) {
                    state.error_banner = Some(format!(
                        "Message delivery uncertain: {e}. Check the computer before retrying."
                    ));
                }
            }
        }
        cx.notify();
    }
}
