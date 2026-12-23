//! A synced computer tab can follow its *original* serverless conversation.
//! The relay owns desktop presence and command receipts. Only an authenticated
//! gateway view owns hosted history and the revision used to submit a turn.
use super::*;
use crate::app::sidebar::now_ms;
use crate::text_input::InputDraft;
use jcode_mobile_core::{
    Account, ApiEvent,
    continuity::{self, SendOutcome, Snapshot, State},
    session::{Role, SyncedSnapshot},
};

#[cfg(test)]
#[path = "native_continuity_tests.rs"]
mod tests;

// Display availability is short-lived even if the app was suspended without
// closing its tab. Dispatch always does a separate network preflight.
const FRESH_MS: u64 = 15_000;

fn fresh(at: u64, now: u64) -> bool {
    now.checked_sub(at).is_some_and(|age| age < FRESH_MS)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Status {
    Checking,
    Working,
    Ready,
    Waiting,
    Sending,
    Confirming,
    Uncertain,
    CatchingUp,
    Unavailable,
    Blocked,
    Failed,
    UnknownOutcome,
}

impl Status {
    pub(in crate::app) fn ready(self) -> bool {
        self == Self::Ready
    }

    pub(in crate::app) fn can_copy(self) -> bool {
        matches!(self, Self::Ready | Self::Blocked)
    }

    // Keep the drawer and accessibility labels descriptive. The one-line
    // composer must not truncate the restriction or the paused state.
    pub(in crate::app) fn composer_label(self, cells: usize) -> &'static str {
        let full = self.label();
        if full.chars().count() <= cells {
            return full;
        }
        match self {
            Self::Checking => "Checking serverless…",
            Self::Working => "Working…",
            Self::Ready => "Same chat · text only",
            Self::Waiting => "Waiting for computer…",
            Self::Sending => "Sending…",
            Self::Confirming => "Sent · awaiting reply",
            Self::Uncertain => "Checking delivery…",
            Self::CatchingUp => "Computer catching up…",
            Self::Unavailable => "Unavailable · draft kept",
            Self::Blocked => "Serverless unavailable",
            Self::Failed => "Turn failed · paused",
            Self::UnknownOutcome => "Unconfirmed · paused",
        }
    }

    pub(in crate::app) fn label(self) -> &'static str {
        match self {
            Self::Checking => "Checking serverless chat…",
            Self::Working => "Working on serverless…",
            Self::Ready => "Serverless · same chat · text only",
            Self::Waiting => "Waiting for computer delivery",
            Self::Sending => "Sending in this chat…",
            Self::Confirming => "Sent · waiting for serverless…",
            Self::Uncertain => "Delivery uncertain · checking this turn",
            Self::CatchingUp => "Waiting for the computer to catch up",
            Self::Unavailable => "Serverless unavailable · draft kept",
            Self::Blocked => "Serverless continuation unavailable",
            Self::Failed => "Serverless turn failed · send paused",
            Self::UnknownOutcome => "Last turn unconfirmed · send paused",
        }
    }
}

// A tap during an in-flight GET waits for that specific read before preflight.
// No automatic POST retry, including on reconnect, closure or credential change.
enum Delivery {
    Waiting(Snapshot),
    Preparing,
    Posting(String),
    Accepted(String),
    Uncertain(String),
}

impl Delivery {
    fn receipt(&self) -> Option<&str> {
        match self {
            Self::Accepted(turn) | Self::Uncertain(turn) => Some(turn),
            _ => None,
        }
    }
}

fn same_revision(a: &Snapshot, b: &Snapshot) -> bool {
    a.session_id == b.session_id
        && a.tenant_id == b.tenant_id
        && a.revision == b.revision
        && a.provider == b.provider
        && a.cursor == b.cursor
}

fn same_prompt(
    expected: &str,
    originals: &[jcode_mobile_core::SessionImage],
    text: &str,
    uploaded: &[jcode_mobile_core::SessionImage],
) -> bool {
    // Omitted media and direct JPEG sheets do not prove a mismatch, but
    // neither can they explain different prose. Compare like video slots.
    if !originals.iter().map(|m| m.is_video()).eq(uploaded.iter().map(|m| m.is_video())) {
        return expected == text;
    }
    if originals.iter().zip(uploaded).any(|(a, b)| a.is_video() && a.id != b.id) {
        return false;
    }
    if expected == text { return true; }
    let Some(caption) = history::video_caption(text, uploaded) else { return false };
    // Files are restored from the prompt, while photos return as thumbnails.
    // A voice wrapper may have already been removed by the gateway.
    (caption == expected || jcode_mobile_core::session::user_prompt_text(caption) == Some(expected))
        && originals.iter().zip(uploaded).all(|(a, b)| {
            (a.file_name().is_none() && b.file_name().is_none()) || a.id == b.id
        })
}

struct Verification {
    account: Account,
    generation: u64,
    at: u64,
    live: bool,
}

#[derive(Default)]
pub(super) struct NativeChat {
    snapshot: Option<Snapshot>,
    // Never let an unchanged read validate a discarded transcript. This
    // marker also survives a blocked response or a transiently missing hint.
    projected: bool,
    relay_at: Option<u64>,
    verified: Option<Verification>,
    refreshing: bool,
    failed_since: Option<SystemTime>,
    delivery: Option<Delivery>,
    // An edit revokes permission to send or clear, not the pending receipt.
    submitted: Option<String>,
    closed_draft: Option<(InputDraft, Vec<jcode_mobile_core::SessionImage>)>,
    #[cfg(test)]
    posted: Vec<String>,
}

impl NativeChat {
    pub(super) fn projected(&self) -> bool {
        self.projected
    }

    pub(super) fn pending(&self) -> bool {
        self.delivery.is_some()
    }

    fn active(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|s| s.state == State::Active)
    }

    pub(super) fn keep_polling(&self) -> bool {
        self.pending() || self.active()
    }

    pub(super) fn protected(&self) -> bool {
        self.projected
            || self.keep_polling()
            || self
                .snapshot
                .as_ref()
                .is_some_and(|s| s.reason.as_deref() == Some("unknown_outcome"))
    }

    pub(super) fn end_poll(&mut self, closed: bool) {
        self.relay_at = None;
        self.verified = None;
        self.refreshing = false;
        self.delivery = match self.delivery.take() {
            Some(Delivery::Preparing | Delivery::Waiting(_)) => None,
            Some(Delivery::Posting(turn)) => Some(Delivery::Uncertain(turn)),
            other => other,
        };
        if !self.pending() || closed && self.closed_draft.is_none() {
            self.submitted = None;
        }
        if closed {
            self.failed_since = None;
            // Drop the grant and history validator with the tab. A retained
            // delivery can only resolve against a new full authenticated read.
            self.snapshot = None;
        }
    }

    pub(super) fn relay(&mut self, row: Option<&SyncedSession>) {
        self.relay_at = row.filter(|s| s.native_serverless()).map(|_| now_ms());
        if self.relay_at.is_none() {
            self.verified = None;
        }
    }

    fn valid_until(&self, now: u64) -> Option<u64> {
        let at = self.verified.as_ref()?.at;
        let relay = self.relay_at?;
        (fresh(at, now) && fresh(relay, now)).then(|| at.min(relay).saturating_add(FRESH_MS))
    }

    // Presence is not evidence that the computer incorporated newer hosted
    // messages. Only switch display sources after a fresh, idle gateway read
    // while live and a matching ordered visible suffix ending in a full turn.
    // This comparison never confirms a delivery or authorizes a hosted POST.
    pub(super) fn caught_up(&self, row: &SyncedSession, state: &SessionState, relay: Option<&SyncedSnapshot>) -> bool {
        if !row.native_serverless()
            || !row.live
            || row.busy
            || row.pending_delivery != Some(false)
            || self.pending()
            || !self.snapshot.as_ref().is_some_and(Snapshot::ready)
            || self.valid_until(now_ms()).is_none()
            || !self.verified.as_ref().is_some_and(|v| v.live)
        {
            return false;
        }
        let Some(relay) = relay else { return false };
        let visible = |e: &&jcode_mobile_core::TranscriptEntry| {
            matches!(e.role, Role::User | Role::Assistant) && !e.text.is_empty() && !e.is_queued
        };
        let mut hosted = state.transcript.iter().rev().filter(visible).peekable();
        if !hosted.peek().is_some_and(|e| e.role == Role::Assistant) {
            return false;
        }
        let mut matched_prompts = 0;
        for entry in relay.entries().iter().rev().filter(visible) {
            let Some(expected) = hosted.next() else { break };
            if expected.role != entry.role {
                return false;
            }
            if entry.role == Role::User {
                if !same_prompt(&expected.text, state.images_for(expected.id), &entry.text, relay.images_for(entry.id)) {
                    return false;
                }
                matched_prompts += 1;
            } else if expected.text != entry.text {
                return false;
            }
        }
        if matched_prompts == 0 {
            return false;
        }
        // An identical last exchange can be the previous turn. A complete
        // upload must cover every visible hosted row. Only a paginated tail
        // may omit the prefix, and a known prompt total must still cover it.
        if relay.pages.first_seq().is_none() {
            return hosted.next().is_none();
        }
        relay.pages.prompt_count.is_none_or(|total| {
            total >= matched_prompts + hosted.filter(|e| e.role == Role::User).count()
        })
    }
}

pub(super) struct Read {
    id: String,
    known: Option<Snapshot>,
}

pub(super) struct Update {
    snapshot: Snapshot,
    history: Option<SessionState>,
}

impl Read {
    pub(super) fn fetch(self, account: &Account) -> Result<Update, String> {
        let snapshot = continuity::refresh(account, &self.id, self.known.as_ref())?;
        self.reduce(snapshot)
    }

    // Perform parsing, tool grouping and image decoding off the UI thread.
    // A clean reducer never reconciles old relay rows as optimistic sends.
    fn reduce(&self, mut snapshot: Snapshot) -> Result<Update, String> {
        if snapshot.session_id != self.id
            || self
                .known
                .as_ref()
                .is_some_and(|known| known.tenant_id != snapshot.tenant_id || known.session_id != snapshot.session_id)
        {
            return Err("Serverless chat changed".into());
        }
        let history = match snapshot.history.take() {
            Some(event @ ApiEvent::History { .. }) => {
                let mut state = SessionState::default();
                state.apply_peek_history(event);
                if state.session_id.as_ref() != Some(&self.id) {
                    return Err("Serverless history changed".into());
                }
                Some(state)
            }
            None if snapshot.state == State::Blocked
                || snapshot.cursor.is_some() && self.known.as_ref().is_some_and(|s| s.cursor == snapshot.cursor) =>
            {
                None
            }
            _ => return Err("Serverless history unavailable".into()),
        };
        Ok(Update { snapshot, history })
    }
}

impl MobileApp {
    // A brief path loss can start and end before the preflight returns.
    // Revoke the tap, not the editor or a receipt for an actual POST. Keep
    // the slot occupied until its owner returns so an old result cannot
    // borrow a new tap on an unchanged draft.
    pub(in crate::app) fn revoke_native_preflights(&mut self) {
        for chat in self.synced.chats.values_mut() {
            if matches!(chat.native.delivery, Some(Delivery::Waiting(_) | Delivery::Preparing)) {
                chat.native.submitted = None;
            }
        }
    }

    pub(in crate::app) fn native_draft_changed(&mut self, cx: &Context<Self>) {
        if let Some(chat) = self.synced.chats.get_mut(&self.active_tab)
            && chat
                .native
                .submitted
                .as_deref()
                .is_some_and(|s| s != self.composer.read(cx).text())
        {
            chat.native.submitted = None;
        }
    }

    // Only retain an editor if closing it could orphan an unresolved send.
    // The matching account's tab is the only place this can be restored.
    pub(super) fn retain_native_draft(&mut self, tab: u64, cx: &Context<Self>) {
        let Some(chat) = self.synced.chats.get_mut(&tab).filter(|c| c.native.pending()) else {
            return;
        };
        let (input, media) = if tab == self.active_tab {
            (self.composer.read(cx), &self.attach.pending)
        } else if let Some(p) = self.parked.iter().find(|p| p.id == tab) {
            (p.preview_composer.read(cx), &p.attachments)
        } else {
            return;
        };
        if chat.native.submitted.as_deref() != Some(input.text()) {
            chat.native.submitted = None;
        }
        if !input.text().is_empty() || !media.is_empty() {
            chat.native.closed_draft = Some((input.save_draft(), media.clone()));
        }
    }

    pub(super) fn restore_native_draft(&mut self, tab: u64, cx: &mut Context<Self>) {
        if let Some((draft, media)) = self
            .synced
            .chats
            .get_mut(&tab)
            .and_then(|c| c.native.closed_draft.take())
        {
            self.composer.update(cx, |input, cx| input.restore_draft(draft, cx));
            self.attach.pending = media;
        }
    }

    fn native_route(&self, chat: &LocalChat) -> bool {
        chat.native.protected()
            || (chat.session.native_serverless() && chat.session.busy)
            || (self.synced.known_serverless(&chat.session)
                && (!chat.session.can_message()
                    || chat.context_poll_ms.is_some_and(|seen| {
                        now_ms()
                            .checked_sub(seen)
                            .is_none_or(|age| age >= super::super::LIVE_FOR_MS)
                    })))
    }

    // A relay heartbeat proves presence, not that we read the hosted
    // conversation. Keep the warning until its own refresh succeeds.
    pub(in crate::app) fn hosted_failed_since(&self, tab: u64) -> Option<SystemTime> {
        let chat = self.synced.chats.get(&tab)?;
        chat.native.failed_since.filter(|_| chat.session.native_serverless() && self.native_route(chat))
    }

    pub(in crate::app) fn native_status_for(&self, state: &SessionState) -> Option<Status> {
        let id = state.session_id.as_ref()?;
        let (&tab, chat) = self
            .synced
            .chats
            .iter()
            .find(|(_, chat)| &chat.session.session_id == id)?;
        if !self.native_route(chat) {
            return None;
        }
        let native = &chat.native;
        if let Some(delivery) = &native.delivery {
            // Failure is for display only. Even the exact failed ID does not
            // prove what a tool did or release the outstanding receipt.
            if let Some(snapshot) = &native.snapshot
                && delivery.receipt().is_some_and(|turn| snapshot.failed(turn))
            {
                return Some(if snapshot.reason.as_deref() == Some("unknown_outcome") {
                    Status::UnknownOutcome
                } else {
                    Status::Failed
                });
            }
            return Some(match delivery {
                Delivery::Accepted(_) => Status::Confirming,
                Delivery::Uncertain(_) => Status::Uncertain,
                _ => Status::Sending,
            });
        }
        if self.pending_computer_delivery(tab)
            || chat.submitted_voice.is_some()
            || chat.voice_review.is_some()
            || chat.session.pending_delivery == Some(true)
            || (!chat.session.live && chat.session.busy)
            || self.synced.commands.iter().any(|command| {
                command.session_id.as_ref() == Some(id)
                    && command.kind == "message"
                    && matches!(command.status.as_str(), "queued" | "running")
            })
        {
            return Some(Status::Waiting);
        }
        if self.offline || self.phone_offline()
            || !self.account.as_ref().is_some_and(continuity::eligible)
            || !chat.session.native_serverless()
            || native.failed_since.is_some()
            || self.tab_session(tab).and_then(|s| s.session_id.as_ref()) != Some(id)
            || !self.tab_order.contains(&tab)
            || state.phase == ConnectionPhase::Disconnected
        {
            return Some(Status::Unavailable);
        }
        if state.phase != ConnectionPhase::Connected || self.native_deadline(tab, now_ms()).is_none() {
            return Some(Status::Checking);
        }
        let Some(snapshot) = &native.snapshot else {
            return Some(Status::Checking);
        };
        Some(if snapshot.session_id != *id {
            Status::Unavailable
        } else if snapshot.state == State::Active {
            Status::Working
        } else if snapshot.reason.as_deref() == Some("unknown_outcome") {
            Status::UnknownOutcome
        } else if chat.session.live {
            Status::CatchingUp
        } else if !chat.session.offline_for_native() {
            Status::Unavailable
        } else if snapshot.ready() && native.projected {
            Status::Ready
        } else if snapshot.state == State::Blocked
            && matches!(
                snapshot.reason.as_deref(),
                Some("legacy" | "failed" | "interrupted" | "unsupported")
            )
        {
            Status::Blocked
        } else {
            Status::Unavailable
        })
    }

    pub(in crate::app) fn native_deadline(&self, tab: u64, now: u64) -> Option<u64> {
        let chat = self.synced.chats.get(&tab)?;
        let v = chat.native.verified.as_ref()?;
        if v.live != chat.session.live || !self.synced_request_current(&v.account, v.generation) {
            return None;
        }
        chat.native.valid_until(now)
    }

    pub(super) fn begin_native_read(&mut self, tab: u64, account: &Account) -> Option<Read> {
        if self.offline || self.phone_offline()
            || !continuity::eligible(account)
            || !self.local_chat_current(tab, account, self.auth_generation)
            || !self.native_route(self.synced.chats.get(&tab)?)
        {
            return None;
        }
        let chat = self.synced.chats.get_mut(&tab)?;
        let native = &mut chat.native;
        if !chat.session.native_serverless()
            || !native.relay_at.is_some_and(|at| fresh(at, now_ms()))
            || native.refreshing
            || matches!(native.delivery, Some(Delivery::Preparing | Delivery::Posting(_)))
        {
            return None;
        }
        native.refreshing = true;
        Some(Read {
            id: chat.session.session_id.clone(),
            known: native.snapshot.clone(),
        })
    }

    pub(super) fn finish_native_read(&mut self, tab: u64, result: Result<Update, String>, cx: &mut Context<Self>) {
        let Some(chat) = self.synced.chats.get_mut(&tab) else {
            return;
        };
        let native = &mut chat.native;
        if !std::mem::take(&mut native.refreshing) {
            return;
        }
        // End this read's timer even on an error or conditional hit. A
        // rejected response is not necessarily a loss of device connectivity.
        let state = if tab == self.active_tab {
            &mut self.session
        } else if let Some(p) = self.parked.iter_mut().find(|p| p.id == tab) {
            &mut p.session
        } else {
            return;
        };
        if state.link_health == LinkHealth::Slow {
            state.link_health = LinkHealth::Healthy;
            cx.notify();
        }
        let waiting = if matches!(native.delivery, Some(Delivery::Waiting(_))) {
            native.delivery.take().zip(native.submitted.take())
        } else {
            None
        };
        let Some(account) = self.account.as_ref().filter(|_| !self.offline) else {
            return;
        };
        let Ok(Update { snapshot, history }) = result else {
            native.verified = None;
            native.failed_since.get_or_insert_with(SystemTime::now);
            cx.notify();
            return;
        };
        if snapshot.session_id != chat.session.session_id || !chat.session.native_serverless() {
            native.verified = None;
            return;
        }
        if native.failed_since.take().is_some() {
            cx.notify();
        }
        // A busy heartbeat can precede admission. Probe for an active turn
        // before expiry without replacing live laptop work with an older
        // committed snapshot. Once joined, follow it even across reconnects.
        if chat.session.live
            && !native.protected()
            && snapshot.state != State::Active
            && snapshot.reason.as_deref() != Some("unknown_outcome")
        {
            return;
        }
        let finished = native.active() && snapshot.state == State::Ready;
        let confirmed_draft = if native
            .delivery
            .as_ref()
            .and_then(Delivery::receipt)
            .is_some_and(|id| snapshot.confirms(id))
        {
            native.delivery = None;
            native.submitted.take()
        } else {
            None
        };
        let send_after_read = match waiting {
            Some((Delivery::Waiting(expected), draft)) if snapshot.ready() && same_revision(&snapshot, &expected) => {
                Some(draft)
            }
            _ => None,
        };
        native.verified = Some(Verification {
            account: account.clone(),
            generation: self.auth_generation,
            at: now_ms(),
            live: chat.session.live,
        });
        if let Some(mut history) = history {
            history.session_title = state.session_title.take();
            history.working_dir = state.working_dir.take();
            history.error_banner = state.error_banner.take();
            history.phase = state.phase.clone();
            history.turn_finished_at_ms = state.turn_finished_at_ms;
            // This is a fresh transcript, not a new draft. A withdrawn voice
            // message may still be waiting for the current editor to empty.
            while history.session_id == state.session_id
                && let Some((text, media)) = state.take_recalled_prompt()
            {
                history.defer_voice_draft(text, media);
            }
            *state = history;
            chat.history.hosted();
            native.projected = true;
        }
        state
            .execution_environments
            .clone_from(&snapshot.execution_environments);
        state.provider_name.clone_from(&snapshot.provider);
        state.is_processing = snapshot.state == State::Active;
        if state.is_processing {
            state.turn_finished_at_ms = None;
        } else if finished {
            state.turn_finished_at_ms = Some(now_ms());
        }
        native.snapshot = Some(snapshot);
        if let Some(draft) = confirmed_draft {
            self.clear_native_draft(tab, &draft, cx);
        }
        self.sync_turn_keepalive();
        if let Some(draft) = send_after_read
            && tab == self.active_tab
            && self.composer.read(cx).text() == draft
        {
            self.send_native_draft(cx);
        }
        cx.notify();
    }
}

struct Owner {
    tab: u64,
    id: String,
    account: Account,
    login: u64,
    poll: u64,
}

impl Owner {
    fn current(&self, app: &MobileApp) -> bool {
        app.local_chat_current(self.tab, &self.account, self.login)
            && app.synced.chats[&self.tab].poll_generation == self.poll
            && app.synced.chats[&self.tab].session.session_id == self.id
    }
}

impl MobileApp {
    fn native_text_ready(&self) -> bool {
        self.native_status_for(&self.session) == Some(Status::Ready)
            && self
                .computer_session(self.active_tab)
                .is_some_and(|row| self.session.session_id.as_ref() == Some(&row.session_id))
            && !self.session.is_processing
            && self.connection.is_none()
            && self.auto_send.is_none()
            && self.attach.pending.is_empty()
            && !self.attaching_media()
            && !self.voice.starting
            && self.voice.recording.is_none()
            && !self.voice.busy
            && !self.voice.sending()
    }

    pub(super) fn send_native_draft(&mut self, cx: &mut Context<Self>) {
        if !self.native_text_ready() {
            return;
        }
        let draft = self.composer.read(cx).text().to_owned();
        if draft.trim().is_empty() {
            return;
        }
        let tab = self.active_tab;
        let Some(chat) = self.synced.chats.get_mut(&tab) else {
            return;
        };
        let Some(expected) = chat.native.snapshot.clone() else {
            return;
        };
        let Some(account) = self.account.clone() else { return };
        chat.native.submitted = Some(draft.clone());
        if chat.native.refreshing {
            chat.native.delivery = Some(Delivery::Waiting(expected));
            cx.notify();
            return;
        }
        let owner = Owner {
            tab,
            id: chat.session.session_id.clone(),
            account: account.clone(),
            login: self.auth_generation,
            poll: chat.poll_generation,
        };
        chat.delivery_error = None;
        self.session.error_banner = None;
        chat.native.delivery = Some(Delivery::Preparing);
        let task = cx.background_spawn(async move {
            let permit = continuity::prepare_send(&account, &expected, &draft);
            (draft, expected, permit)
        });
        cx.spawn(async move |this, cx| {
            let (draft, expected, permit) = task.await;
            let post = this.update(cx, |app, cx| {
                if !app.recheck_native_send(&owner, &expected, &draft, cx) {
                    return None;
                }
                match permit {
                    Ok(permit) => {
                        let turn = permit.turn_id().to_owned();
                        let chat = app.synced.chats.get_mut(&tab).unwrap();
                        #[cfg(test)]
                        chat.native.posted.push(turn.clone());
                        chat.native.delivery = Some(Delivery::Posting(turn.clone()));
                        let review_id = Self::computer_review_id(&chat.session);
                        app.prompt_returns_to_inbox(review_id);
                        let account = owner.account.clone();
                        Some((turn, cx.background_spawn(async move { permit.submit(&account) })))
                    }
                    Err(error) => {
                        app.native_rejected(tab, error);
                        app.poll_local_chat(tab, None, cx);
                        None
                    }
                }
            });
            let Ok(Some((turn, post))) = post else { return };
            let outcome = post.await;
            let _ = this.update(cx, |app, cx| {
                if app.finish_native_send(&owner, &turn, outcome, cx) {
                    // Invalidate any earlier relay read and request history,
                    // never another POST, on every disposition including 409.
                    app.poll_local_chat(tab, None, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    // Release only this preflight before running the same availability checks
    // a second time. A busy/redrawn editor must not retarget a stale tap.
    fn recheck_native_send(&mut self, owner: &Owner, expected: &Snapshot, draft: &str, cx: &mut Context<Self>) -> bool {
        if !owner.current(self) {
            return false;
        }
        let chat = self.synced.chats.get_mut(&owner.tab).unwrap();
        if !matches!(chat.native.delivery, Some(Delivery::Preparing)) {
            return false;
        }
        chat.native.delivery = None;
        cx.notify();
        let ready = self.active_tab == owner.tab
            && chat.native.submitted.as_deref() == Some(draft)
            && self.composer.read(cx).text() == draft
            && chat
                .native
                .snapshot
                .as_ref()
                .is_some_and(|current| same_revision(current, expected))
            && self.native_text_ready();
        if !ready {
            self.synced.chats.get_mut(&owner.tab).unwrap().native.submitted = None;
        }
        ready
    }

    fn native_rejected(&mut self, tab: u64, error: String) {
        if let Some(chat) = self.synced.chats.get_mut(&tab) {
            chat.native.verified = None;
            chat.native.submitted = None;
            chat.delivery_error = Some(error.clone());
        }
        if let Some(state) = self.local_session_mut(tab) {
            state.error_banner = Some(error);
        }
    }

    fn finish_native_send(&mut self, owner: &Owner, id: &str, outcome: SendOutcome, cx: &mut Context<Self>) -> bool {
        if !owner.current(self) {
            return false;
        }
        let tab = owner.tab;
        let chat = self.synced.chats.get_mut(&tab).unwrap();
        if !matches!(&chat.native.delivery, Some(Delivery::Posting(turn)) if turn == id) {
            return false;
        }
        let Some(Delivery::Posting(turn)) = chat.native.delivery.take() else {
            return false;
        };
        chat.native.verified = None;
        match outcome {
            SendOutcome::Accepted => {
                chat.native.delivery = Some(Delivery::Accepted(turn));
                if let Some(draft) = chat.native.submitted.take() {
                    self.clear_native_draft(tab, &draft, cx);
                }
            }
            SendOutcome::Uncertain => {
                chat.native.delivery = Some(Delivery::Uncertain(turn));
            }
            SendOutcome::Rejected(error) => self.native_rejected(tab, error),
        }
        cx.notify();
        true
    }

    fn clear_native_draft(&mut self, tab: u64, draft: &str, cx: &mut Context<Self>) {
        if tab == self.active_tab {
            if self.composer.read(cx).text() == draft {
                self.composer.update(cx, |input, cx| input.set_text("", cx));
            }
            self.feel_sent();
            self.follow = true;
        } else if let Some(p) = self.parked.iter_mut().find(|p| p.id == tab)
            && p.preview_composer.read(cx).text() == draft
        {
            p.draft = Default::default();
            p.preview_composer.update(cx, |input, cx| input.set_text("", cx));
        }
    }
}

/// The explicit copy is never a way around an unresolved hosted turn. Check
/// again on the wire at the time of the separate drawer or fork action.
pub(in crate::app::synced_sessions) struct CopyCheck {
    owner: Owner,
    origin: u64,
    phone_path_epoch: u64,
    expected: Snapshot,
}

impl CopyCheck {
    fn matches(&self, current: &Snapshot) -> bool {
        current.session_id == self.owner.id
            && same_revision(current, &self.expected)
            && current.state == self.expected.state
            && current.reason == self.expected.reason
            && current.failed_turn_id == self.expected.failed_turn_id
            && current.active_turn_id.is_none()
    }

    pub(in crate::app::synced_sessions) fn verify(&self) -> bool {
        let owner = &self.owner;
        // A separate read does not consume the original tab's history cursor.
        continuity::refresh(&owner.account, &owner.id, None).is_ok_and(|current| self.matches(&current))
            && mobile_sync::lookup(&owner.account, &owner.id)
                .is_ok_and(|row| row.session_id == owner.id && row.offline_for_native())
    }

    pub(in crate::app::synced_sessions) fn current(&self, app: &MobileApp) -> bool {
        self.origin == app.active_tab
            && self.phone_path_epoch == app.phone_path_epoch
            && self.owner.current(app)
            && app
                .tab_session(self.owner.tab)
                .and_then(|s| app.native_status_for(s))
                .is_some_and(Status::can_copy)
            && app.synced.chats[&self.owner.tab]
                .native
                .snapshot
                .as_ref()
                .is_some_and(|s| self.matches(s))
    }
}

impl MobileApp {
    pub(in crate::app::synced_sessions) fn native_copy_check(&self, source: &SyncedSession) -> Option<CopyCheck> {
        if !source.can_transfer() || !self.synced.known_serverless(source) {
            return None;
        }
        let (&tab, chat) = self
            .synced
            .chats
            .iter()
            .find(|(_, chat)| chat.session.session_id == source.session_id)?;
        if !self.native_status_for(self.tab_session(tab)?)?.can_copy() {
            return None;
        }
        Some(CopyCheck {
            origin: self.active_tab,
            phone_path_epoch: self.phone_path_epoch,
            owner: Owner {
                tab,
                id: source.session_id.clone(),
                account: self.account.clone()?,
                login: self.auth_generation,
                poll: chat.poll_generation,
            },
            expected: chat.native.snapshot.clone()?,
        })
    }

    pub(in crate::app) fn hosted_computer(&self, tab: u64) -> bool {
        self.computer_session(tab)
            .is_some_and(|session| self.synced.known_serverless(session))
    }
}
