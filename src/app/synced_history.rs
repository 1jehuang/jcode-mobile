//! The displayed history and a fresh tail are independent while reading back.
//! Only shift the window while following. Never splice two unrelated windows
//! across a gap, or advance an older cursor using a synthetic display id.
use super::*;
use crate::app::{Screen, a11y::A11yExt as _, connection_feedback::Notice};
use crate::theme::Theme;
use futures::StreamExt as _;
use gpui::{AnyElement, div, prelude::*, px};
use jcode_mobile_core::{
    Account, TranscriptEntry,
    mobile_sync::TranscriptWindow,
    session::{SyncedPages, SyncedSnapshot},
    timing,
};
use std::time::Instant;

#[path = "synced_clock.rs"]
mod clock;

// A tool-heavy 64-message window can be shorter than one phone screen.
// Bound the work even for a long run of messages with no visible rows.
const PREFETCH_PAGES: u8 = 3;

#[derive(Default)]
pub(super) struct History {
    pages: SyncedPages,
    // Presence can go busy before the new prompt has been uploaded. Don't
    // restart a completed prompt's clock on an unchanged transcript.
    idle_through: Option<u64>,
    idle_at_ms: Option<u64>,
    clock_lookup: Option<mobile_sync::PriorPrompt>,
    // A text-only lookback can skip a newer photo. Never infer its number
    // just from the number of turns before the first loaded row.
    prior_number: Option<usize>,
    reading_earlier: bool,
    pub(super) revision: Option<String>,
    waiting: Option<SyncedSnapshot>,
    pub(super) loading_before: Option<u64>,
    load_number: u64,
    filling_tail: bool,
    prefetched: u8,
    // A failed older-page GET belongs to this cursor only. A fresh tail
    // doesn't repair that page or mean that the whole chat is offline.
    earlier_outage: Option<ReadOutage>,
    opened: Option<Instant>,
    render_started: Option<Instant>,
    // A parked metadata poll does not validate the transcript.
    validated: Option<Instant>,
    uploaded_at_ms: Option<i64>,
    // A preview can discover that the proposed review destination is busy.
    // It never owns the real chat's processing, delivery or keepalive state.
    preview_busy_at: Option<u64>,
}

fn prompts(entries: &[TranscriptEntry]) -> impl Iterator<Item = &TranscriptEntry> {
    entries
        .iter()
        .filter(|e| crate::transcript_notice::is_prompt(e))
}

// Desktop puts attachments before prompt text and joins [Video] blocks with
// blank lines. The gateway omits those blocks. Only use this alternate reading
// to compare against a known prompt with matching media, never to edit prose.
pub(super) fn video_caption<'a>(mut text: &'a str, media: &[jcode_mobile_core::SessionImage]) -> Option<&'a str> {
    let count = media.iter().filter(|m| m.is_video()).count();
    if count == 0 { return None; }
    for i in 0..count {
        if i + 1 == count && text == "[Video]" {
            return Some("[Attachment]"); // Gateway's media-only placeholder.
        }
        text = text.strip_prefix("[Video]\n\n")?;
    }
    Some(text)
}

// Mirror the text-only lookback: it takes 1024 characters, then removes
// the model-only suffix. A reused ID or a common first word is not a match.
pub(super) fn matches_hint(hint: &mobile_sync::PriorPrompt, id: u64, text: &str) -> bool {
    let end = text.char_indices().nth(1024).map_or(text.len(), |(i, _)| i);
    let prefix = &text[..end];
    hint.seq == id
        && hint.text
            == prefix
                .split_once("<system-reminder>")
                .map_or(prefix, |(s, _)| s)
                .trim()
}

impl History {
    fn latest_pages(&self) -> &SyncedPages {
        self.waiting.as_ref().map_or(&self.pages, |tail| &tail.pages)
    }

    // When the prompt just scrolled off the newest window, retain its date
    // only if the wire hint still identifies the same prompt, not just a seq.
    fn carry_prompt_date(&self, state: &SessionState, pages: &mut SyncedPages) {
        if pages.last_prompt.is_some() { return; }
        let Some(hint) = &pages.prior_prompt else { return };
        let previous = self.latest_pages();
        let Some((seq, Some(at))) = previous.last_prompt else { return };
        if seq != hint.seq { return; }
        let entries = self.waiting.as_ref().map_or(state.transcript.as_slice(), |tail| tail.entries());
        if previous.prior_prompt.as_ref() == Some(hint)
            || prompts(entries).any(|entry| matches_hint(hint, entry.id, &entry.text))
        {
            pages.last_prompt = Some((seq, Some(at)));
        }
    }

    pub(super) fn empty_window(&self) -> bool {
        self.validated.is_some() && self.waiting.is_none() && self.pages.last_seq().is_none()
            && self.pages.prior_prompt.is_none() && self.pages.prompt_count.unwrap_or(0) == 0
    }

    pub(super) fn hosted(&mut self) {
        // Gateway history has a different cursor and no relay sequence
        // numbers. Cancel pending prefixes and reader-mode jump snapshots.
        *self = Self { validated: Some(Instant::now()), ..Self::default() };
    }

    // Reuse an ordinal only when the old window actually numbered that
    // prompt. Compare the whole human overlap, including attachment identity.
    // No session-wide index, guessed seq offset, or extra read is needed.
    fn known_number(&self, state: &SessionState, snapshot: &SyncedSnapshot) -> Option<usize> {
        let start = snapshot.pages.first_seq()?;
        if let Some(number) = self.prior_number {
            let prior = self.pages.prior_prompt.as_ref()?;
            let same = match prompts(snapshot.entries()).next() {
                Some(first) => {
                    snapshot.images_for(first.id).is_empty()
                        && matches_hint(prior, first.id, &first.text)
                }
                None => snapshot.pages.prior_prompt.as_ref() == Some(prior),
            };
            return same.then_some(number);
        }
        let base = state.hidden_user_prompts?;
        let mut previous = prompts(&state.transcript).enumerate();
        let mut incoming = prompts(snapshot.entries());
        let Some(first) = incoming.next() else {
            let prior = snapshot.pages.prior_prompt.as_ref()?;
            let (i, entry) = previous.find(|(_, e)| e.id == prior.seq)?;
            if !state.images_for(entry.id).is_empty()
                || !matches_hint(prior, entry.id, &entry.text)
                || previous.any(|(_, e)| e.id >= start)
            {
                return None;
            }
            return base.checked_add(i + 1);
        };
        let (i, old) = previous.find(|(_, e)| e.id >= start)?;
        let same = |a: &TranscriptEntry, b: &TranscriptEntry| {
            a.id == b.id
                && a.text == b.text
                && state
                    .images_for(a.id)
                    .iter()
                    .map(|image| (image.id, &image.media_type))
                    .eq(snapshot
                        .images_for(b.id)
                        .iter()
                        .map(|image| (image.id, &image.media_type)))
        };
        if !same(old, first)
            || previous.any(|(_, old)| !incoming.next().is_some_and(|new| same(old, new)))
        {
            return None;
        }
        // Only treat an extra prompt as appended beyond the old wire tail.
        if let Some(extra) = incoming.next()
            && extra.id <= self.pages.last_seq()?
        {
            return None;
        }
        base.checked_add(i + 1)
    }

    fn install(&mut self, snapshot: SyncedSnapshot, state: &mut SessionState) {
        if self.pages.first_seq() != snapshot.pages.first_seq() {
            self.earlier_outage = None;
        }
        // A changed response withdrawing an uploader tally revokes its
        // evidence, even for identical rows. An unchanged hit never installs.
        let has_prompt = prompts(snapshot.entries()).next().is_some();
        let overlap = if snapshot.pages.prompt_count.is_none() && self.pages.prompt_count.is_none()
        {
            self.known_number(state, &snapshot)
        } else {
            None
        };
        self.prior_number = if !has_prompt && snapshot.pages.prior_prompt.is_some() {
            snapshot.pages.prompt_count.or(overlap)
        } else {
            None
        };
        self.pages = snapshot.install(state);
        if has_prompt && let Some(number) = overlap {
            state.hidden_user_prompts = number.checked_sub(1);
        }
    }

    fn prepend(
        &mut self,
        mut snapshot: SyncedSnapshot,
        state: &mut SessionState,
        cursor: u64,
        skipped: Option<usize>,
    ) {
        let (added, latest) = prompts(snapshot.entries())
            .take_while(|e| e.id < cursor)
            .fold((0, None), |(count, _), e| (count + 1, Some(e)));
        let mut base = state.hidden_user_prompts;
        if let Some(number) = self.prior_number {
            let prior = self.pages.prior_prompt.as_ref();
            if added > 0 || prior != snapshot.pages.prior_prompt.as_ref() {
                self.prior_number = None;
                if latest.zip(prior).is_some_and(|(e, p)| {
                    snapshot.images_for(e.id).is_empty() && matches_hint(p, e.id, &e.text)
                }) {
                    base = Some(number);
                } else {
                    // A newer photo or a rewritten hint contradicts the
                    // previous anchor. Never transfer its number to another turn.
                    base = None;
                    snapshot.pages.prompt_count = None;
                }
            }
        }
        self.pages = snapshot.install(state);
        if let Some(start) = self.pages.first_seq() {
            // Only a cut from the true first page proves a new absolute base.
            state.hidden_user_prompts = skipped
                .or_else(|| base?.checked_sub(added))
                .filter(|&n| n as u64 <= start);
        }
    }

    fn begin_earlier(&mut self, cursor: u64) -> Option<u64> {
        if self.loading_before.is_some() || self.pages.first_seq() != Some(cursor) {
            return None;
        }
        // Jumping to latest can cancel a pending page, then a second tap can
        // ask for the same cursor before the abandoned request comes back.
        self.load_number = self.load_number.wrapping_add(1);
        self.loading_before = Some(cursor);
        self.filling_tail = false;
        Some(self.load_number)
    }

    fn owns_earlier(&self, number: u64, cursor: u64) -> bool {
        self.load_number == number
            && self.loading_before == Some(cursor)
            && self.pages.first_seq() == Some(cursor)
    }

    pub(super) fn begin_open(&mut self, started: Instant) {
        self.prefetched = 0;
        self.clock_lookup = None;
        if self.validated.is_none() {
            self.opened = Some(started);
        }
        self.render_started = None;
    }
}

pub(super) struct Tail {
    pub(super) session: SyncedSession,
    revision: Option<String>,
    reply_at_ms: Option<u64>,
    snapshot: Option<SyncedSnapshot>,
    preview_only: bool,
}

impl Tail {
    pub(super) fn metadata(session: SyncedSession) -> Self {
        Self {
            session,
            revision: None,
            reply_at_ms: None,
            snapshot: None,
            preview_only: false,
        }
    }

    fn caught_up(&self, chat: &LocalChat, state: &SessionState) -> bool {
        !chat.uncertain && !chat.outbox.retained()
            && chat.native.caught_up(&self.session, state, self.snapshot.as_ref())
    }
}

impl From<TranscriptWindow> for Tail {
    fn from(window: TranscriptWindow) -> Self {
        Self {
            session: window.session,
            revision: window.revision,
            reply_at_ms: window.messages.as_deref().and_then(jcode_mobile_core::session::synced_reply_at_ms),
            snapshot: window.messages.map(|rows| {
                let mut snapshot = SyncedPages::default().prepend(rows, window.older);
                snapshot.pages.prior_prompt = window.prior_prompt;
                snapshot.pages.prompt_count = window.prompt_count;
                snapshot
            }),
            preview_only: false,
        }
    }
}

struct MapRead {
    tab: u64,
    id: String,
    poll: u64,
    validated: Option<Instant>,
}

#[cfg(test)]
#[path = "swipe_history_tests.rs"]
mod swipe_tests;

impl MapRead {
    // Recheck before starting a queued GET and after it completes. A focus
    // followed by another park changes the poll generation, not the tab id.
    fn current(&self, app: &MobileApp, account: &Account, generation: u64) -> bool {
        app.history_preview_visible(self.tab)
            && app.screen == Screen::Chat
            && !app.offline
            && app.active_tab != self.tab
            && app.local_chat_current(self.tab, account, generation)
            && app.synced.chats.get(&self.tab).is_some_and(|chat| {
                chat.session.session_id == self.id
                    && chat.session.can_transfer()
                    && !chat.native.projected()
                    && chat.poll_generation == self.poll
                    && chat.history.validated == self.validated
            })
    }

    async fn load(
        self,
        this: &gpui::WeakEntity<MobileApp>,
        mut cx: gpui::AsyncApp,
        account: &Account,
        generation: u64,
    ) {
        let current = |app: &MobileApp| self.current(app, account, generation);
        let Ok(Some(revision)) = this.read_with(&cx, |app, _| {
            current(app).then(|| app.synced.chats[&self.tab].history.revision.clone())
        }) else {
            return;
        };
        let (owner, id) = (account.clone(), self.id.clone());
        let result = cx
            .background_spawn(async move {
                mobile_sync::preview_window(&owner, &id, revision.as_deref())
                    .map(Tail::from)
            })
            .await;
        let Ok(mut tail) = result else { return };
        tail.preview_only = true;
        let _ = this.update(&mut cx, |app, cx| {
            if current(app)
                && tail.session.can_transfer()
                && tail.session.session_id == self.id
                && app.apply_local_tail(self.tab, Ok(tail), None)
            {
                cx.notify();
            }
        });
    }
}

impl MobileApp {
    pub(in crate::app) fn synced_turn_started_at_ms(&self, tab: u64, agent_ms: Option<u64>) -> Option<u64> {
        let chat = self.synced.chats.get(&tab)?;
        // A laptop heartbeat can still describe an older turn after handoff.
        if chat.native.projected() {
            return chat.native.active_started_at_ms();
        }
        let h = &chat.history;
        if !(chat.session.busy && chat.session.can_message()) && h.preview_busy_at.is_none() {
            return None;
        }
        // Agent starts have second precision. Ignore a stale item from before
        // our last live idle response, even if the account feed is still fresh.
        agent_ms.filter(|ms| h.idle_at_ms.is_none_or(|end| ms / 1000 >= end / 1000)).or_else(|| {
            let (seq, date) = h.latest_pages().last_prompt?;
            date.filter(|_| h.idle_through.is_none_or(|end| seq > end))
        })
    }

    pub(in crate::app) fn review_busy_preview(&self, tab: u64) -> Option<(u64, Option<i64>)> {
        let history = &self.synced.chats.get(&tab)?.history;
        Some((history.preview_busy_at?, history.uploaded_at_ms))
    }

    pub(in crate::app) fn review_waiting_tail(&self, tab: u64) -> Option<&SyncedSnapshot> {
        self.synced.chats.get(&tab)?.history.waiting.as_ref()
    }

    pub(in crate::app) fn has_local_history(&self, tab: u64) -> bool {
        self.synced
            .chats
            .get(&tab)
            .is_some_and(|c| c.history.validated.is_some())
    }

    pub(in crate::app) fn load_map_histories(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Task<()>> {
        self.load_local_previews(None, cx)
    }

    pub(in crate::app) fn load_local_previews(
        &self,
        only: Option<u64>,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Task<()>> {
        if self.offline || (only.is_none() && !self.map.open()) || self.screen != Screen::Chat {
            return None;
        }
        let account = self.account.clone()?;
        let generation = self.auth_generation;
        let mut reads = Vec::new();
        for p in &self.parked {
            if only.is_some_and(|tab| tab != p.id) || self.swipe_reads.pending(p.id) {
                continue;
            }
            let Some(chat) = self.synced.chats.get(&p.id) else {
                continue;
            };
            let h = &chat.history;
            let id = &chat.session.session_id;
            if p.connection.is_some() || (h.validated.is_none() && !p.session.transcript.is_empty())
            {
                continue;
            }
            if h.validated
                .is_some_and(|at| at.elapsed() < Duration::from_secs(30))
                && !self
                    .synced
                    .sessions
                    .iter()
                    .any(|row| row.session_id == *id && row.updated_at_ms > h.uploaded_at_ms)
            {
                continue;
            }
            let read = MapRead {
                tab: p.id,
                id: id.clone(),
                poll: chat.poll_generation,
                validated: h.validated,
            };
            if read.current(self, &account, generation) {
                reads.push(read);
            }
        }
        if reads.is_empty() {
            return None;
        }
        Some(cx.spawn(async move |this, cx| {
            futures::stream::iter(reads)
                .for_each_concurrent(3, |read| read.load(&this, cx.clone(), &account, generation))
                .await;
        }))
    }

    pub(in crate::app) fn opening_local_history(&self) -> bool {
        !self.offline
            && self.is_local_chat()
            && !self.has_local_history(self.active_tab)
            && matches!(self.session.phase, ConnectionPhase::Provisioning { .. })
    }

    pub(in crate::app) fn note_local_history_render(&mut self) {
        if self.screen != Screen::Chat || self.session.transcript.is_empty() {
            return;
        }
        if let Some(start) = self
            .synced
            .chats
            .get_mut(&self.active_tab)
            .and_then(|chat| chat.history.render_started.take())
        {
            timing::stage("ui_local_open_to_transcript_render", start.elapsed());
        }
    }

    pub(in crate::app) fn local_tail_waiting(&self) -> bool {
        self.synced
            .chats
            .get(&self.active_tab)
            .is_some_and(|c| c.history.waiting.is_some())
    }

    pub(in crate::app) fn earlier_preview_label(&self, tab: u64) -> Option<(String, gpui::Pixels)> {
        let h = &self.synced.chats.get(&tab)?.history;
        h.pages.first_seq()?;
        Some(self.earlier_label(h, false, false))
    }

    // A parked preview samples the same label without arming its clock.
    fn earlier_label(&self, h: &History, auto: bool, slow: bool) -> (String, gpui::Pixels) {
        let width = self.content_width() - 32.;
        if let Some(phone) = self.phone_notice() {
            let (text, size) = phone.fitted_title(width, 13.);
            return (text, px(size));
        }
        let loading = h.loading_before.is_some();
        if let Some(failure) = h.earlier_outage {
            let action = if loading { "Retrying · " } else { "Retry history · " };
            let (text, size) = Notice::from(failure).fitted_with_prefix(width, 12., action);
            return (text, px(size));
        }
        let text = if slow {
            "Loading earlier messages slowly…"
        } else if auto || loading {
            "Loading earlier messages…"
        } else {
            "Load earlier messages"
        };
        (text.to_owned(), crate::system::fs(13.))
    }

    pub(in crate::app) fn prior_prompt(&self, tab: u64) -> Option<&mobile_sync::PriorPrompt> {
        self.synced
            .chats
            .get(&tab)?
            .history
            .pages
            .prior_prompt
            .as_ref()
    }

    pub(in crate::app) fn prior_prompt_number(&self, tab: u64) -> Option<usize> {
        self.synced.chats.get(&tab)?.history.prior_number
    }

    pub(in crate::app) fn show_prior_prompt(&mut self, tab: u64, seq: u64, cx: &mut Context<Self>) {
        if self.phone_offline() || self.prior_prompt(tab).map(|p| p.seq) != Some(seq) {
            return;
        }
        if let Some(cursor) = self.synced.chats[&tab].history.pages.first_seq() {
            // A deliberate jump takes priority over a speculative prepend.
            let history = &mut self.synced.chats.get_mut(&tab).unwrap().history;
            history.loading_before = None;
            self.load_earlier_history(tab, cursor, Some((seq, 16)), false, cx);
        }
    }

    pub(in crate::app) fn reading_back(&mut self) {
        if let Some(chat) = self.synced.chats.get_mut(&self.active_tab) {
            chat.history.prefetched = 0;
        }
    }

    pub(in crate::app) fn resume_local_tail_if_following(&mut self) {
        if !self.follow {
            return;
        }
        let Some(chat) = self.synced.chats.get_mut(&self.active_tab) else {
            return;
        };
        let h = &mut chat.history;
        if !h.filling_tail || h.waiting.is_some() {
            h.loading_before = None;
        }
        if let Some(tail) = h.waiting.take() {
            h.install(tail, &mut self.session);
            h.reading_earlier = false;
            self.stream_motion.reset();
        }
    }

    pub(in crate::app) fn earlier_prompt_preview(&self, tab: u64, t: &Theme) -> Option<gpui::Div> {
        let h = &self.synced.chats.get(&tab)?.history;
        let prior = h
            .pages
            .prior_prompt
            .as_ref()
            .filter(|_| h.loading_before.is_none() && h.earlier_outage.is_none())?;
        let text = jcode_mobile_core::session::user_prompt_text(&prior.text)?;
        Some(
            crate::app::pinned_prompt::preview(
                h.prior_number,
                crate::app::pinned_prompt::preview_text(text),
                1,
                t,
            )
            .min_w_0()
            .flex_1(),
        )
    }

    pub(in crate::app) fn earlier_history_control(
        &self,
        t: &Theme,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tab = self.active_tab;
        let h = &self.synced.chats.get(&tab)?.history;
        let cursor = h.pages.first_seq()?;
        let loading = h.loading_before.is_some();
        let auto = !loading && h.earlier_outage.is_none() && h.prefetched < PREFETCH_PAGES
            && !self.offline && !self.phone_offline();
        let failure = h.earlier_outage.map(Notice::from);
        if !self.phone_offline() && self.transcript_scroll.offset().y >= px(-44.)
            && let Some(issue) = failure
        {
            issue.schedule("earlier-outage", window, cx);
        }
        let slow = loading && failure.is_none() && !self.phone_offline()
            && crate::app::connection_feedback::slow_wait(
                gpui::SharedString::from(format!("earlier-{tab}-{}", h.load_number)), window, cx,
            );
        let (label, font) = self.earlier_label(h, auto, slow);
        // When the page is short the pager itself may never scroll off the
        // top. Use it for the same jump rather than obscuring it with a pin.
        let prior = self.earlier_prompt_preview(tab, t);
        let target = prior
            .as_ref()
            .and(h.pages.prior_prompt.as_ref())
            .map(|p| p.seq);
        Some(
            div()
                .id(("earlier-history", tab))
                .debug_selector(|| "earlier-history".into())
                .when(!self.phone_offline() && !loading && (!auto || target.is_some()), |d| {
                    if let Some(issue) = failure {
                        d.a11y_button(format!("Retry loading earlier messages. {}.", issue.spoken_title()))
                    } else {
                        d.a11y_text_button()
                    }
                })
                .w_full()
                .h(px(44.))
                .flex_none()
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .text_color(t.text_muted)
                .text_size(font)
                .when(auto, |d| {
                    // Prepaint runs after the real scroll clamp and any prepend
                    // correction. Never page from a previous tab's offset, or
                    // from the initial zero offset before scroll_to_bottom.
                    let view = cx.entity().downgrade();
                    d.child(gpui::canvas(move |bounds, window, cx| {
                        let viewport = window.content_mask().bounds;
                        if viewport.size.height > px(0.)
                            && viewport.top() - bounds.bottom() < viewport.size.height * 2.
                        {
                            cx.defer(move |cx| {
                                let _ = view.update(cx, |app, cx| {
                                    if app.screen == Screen::Chat && !app.map.open() {
                                        app.load_earlier_history(tab, cursor, None, true, cx);
                                    }
                                });
                            });
                        }
                    }, |_, _, _, _| {}).absolute().inset_0())
                })
                .when(prior.is_none(), |d| d.child(label))
                .children(prior)
                .when(!self.phone_offline() && !loading && (!auto || target.is_some()), |d| {
                    d.cursor_pointer()
                        .active(|s| s.bg(t.surface))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(seq) = target {
                                this.show_prior_prompt(tab, seq, cx);
                            } else {
                                this.load_earlier_history(tab, cursor, None, false, cx);
                            }
                        }))
                })
                .into_any_element(),
        )
    }

    fn load_earlier_history(
        &mut self,
        tab: u64,
        cursor: u64,
        target: Option<(u64, u8)>,
        auto: bool,
        cx: &mut Context<Self>,
    ) {
        if self.active_tab != tab || self.offline || self.phone_offline() {
            return;
        }
        let Some(account) = self.account.clone() else {
            return;
        };
        let generation = self.auth_generation;
        let Some(chat) = self.synced.chats.get_mut(&tab) else {
            return;
        };
        let poll = chat.poll_generation;
        let h = &mut chat.history;
        if auto && (h.earlier_outage.is_some() || h.prefetched >= PREFETCH_PAGES) {
            return;
        }
        let Some(number) = h.begin_earlier(cursor) else {
            return;
        };
        let pages = h.pages.clone();
        let id = chat.session.session_id.clone();
        if auto {
            h.prefetched += 1;
            h.filling_tail = self.follow;
        } else {
            // A prompt jump owns its own bounded cursor walk. Don't start a
            // second walk until the reader actually scrolls further back.
            h.prefetched = if target.is_some() { PREFETCH_PAGES } else { 0 };
            self.stream_motion.release(&self.transcript_scroll);
            self.follow = false;
        }
        let expected = account.clone();
        let task = cx.background_spawn(async move {
            let page = mobile_sync::read_transcript_window(&account, &id, Some(cursor), None)?;
            let mut messages = page.messages.ok_or(ReadFailure::Invalid)?;
            // Put the original at the first visible position. Rows preceding
            // it stay reachable via the ordinary exclusive wire cursor.
            let found = target.and_then(|(seq, _)| {
                messages
                    .iter()
                    .position(|m| m.seq == seq && jcode_mobile_core::session::synced_user_prompt(m))
            });
            let cut = found.unwrap_or(0);
            let skipped = (!page.older && cut > 0).then(|| {
                messages[..cut]
                    .iter()
                    .filter(|m| jcode_mobile_core::session::synced_user_prompt(m))
                    .count()
            });
            messages.drain(..cut);
            let mut snapshot = pages.prepend(messages, page.older || cut > 0);
            if found.is_none() {
                snapshot.pages.prior_prompt = page.prior_prompt;
            }
            Ok::<_, ReadFailure>((snapshot, found.is_some(), skipped))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.active_tab != tab || !this.local_chat_current(tab, &expected, generation) {
                    return;
                }
                let chat = this.synced.chats.get_mut(&tab).unwrap();
                let h = &mut chat.history;
                if chat.poll_generation != poll || !h.owns_earlier(number, cursor) {
                    return;
                }
                h.loading_before = None;
                if this.follow && !h.filling_tail {
                    return;
                }
                match result {
                    Ok((older, found, skipped)) => {
                        h.earlier_outage = None;
                        if this.follow {
                            // The newly measured maximum includes the prefix.
                            // Do not animate it as an incoming assistant chunk.
                            this.stream_motion.reset();
                        } else if found {
                            this.stream_motion.reset();
                            // 44pt earlier-history control and its 14pt gap.
                            let inset = if older.pages.first_seq().is_some() {
                                58.
                            } else {
                                0.
                            };
                            this.transcript_scroll
                                .set_offset(gpui::point(px(0.), px(-inset)));
                        } else if let Some(prior) = this.transcript_scroll.bounds_for_item(0) {
                            this.stream_motion.prepend(prior.size.height);
                        }
                        let same_hint = older.pages.prior_prompt == h.pages.prior_prompt;
                        h.prepend(older, &mut this.session, cursor, skipped);
                        h.reading_earlier = !this.follow;
                        // Only continue if the fresh page confirms the same
                        // target. Each request rechecks the account, session,
                        // active tab, cursor, generation and follow state.
                        if let Some((seq, remaining)) =
                            target.filter(|(_, n)| !found && same_hint && *n > 1)
                            && let Some(next) = h
                                .pages
                                .first_seq()
                                .filter(|next| *next > seq && *next < cursor)
                            && h.pages.prior_prompt.as_ref().is_some_and(|p| p.seq == seq)
                        {
                            this.load_earlier_history(tab, next, Some((seq, remaining - 1)), false, cx);
                        }
                    }
                    Err(failure) => {
                        ReadOutage::record(&mut h.earlier_outage, failure);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // Returning false suppresses redraws on a byte-identical conditional hit.
    pub(super) fn apply_local_tail(
        &mut self,
        tab: u64,
        result: Result<Tail, mobile_sync::ReadFailure>,
        error: Option<String>,
    ) -> bool {
        self.observe_local_tail(tab, result, error).0
    }

    // A full, idle computer window may arrive just before the gateway reports
    // the same committed reply. Lend it to that poll's GET, not to the tab:
    // a failed read, reconnect or retired generation simply drops the window.
    pub(super) fn observe_local_tail(
        &mut self,
        tab: u64,
        result: Result<Tail, mobile_sync::ReadFailure>,
        error: Option<String>,
    ) -> (bool, Option<Tail>) {
        if let Ok(tail) = &result
            && self.synced.chats.get(&tab).is_some_and(|c| c.session.session_id == tail.session.session_id)
        {
            self.synced.remember_runtime(&tail.session);
        }
        let Some(chat) = self.synced.chats.get_mut(&tab) else {
            return (false, None);
        };
        let result = result.and_then(|tail| {
            if !tail.session.can_transfer() || tail.session.session_id != chat.session.session_id {
                Err(mobile_sync::ReadFailure::Invalid)
            } else {
                Ok(tail)
            }
        });
        let state = if self.active_tab == tab {
            &mut self.session
        } else if let Some(p) = self.parked.iter_mut().find(|p| p.id == tab) {
            &mut p.session
        } else {
            return (false, None);
        };
        let tail = match result {
            Err(failure) => {
                // Delivery, rejected prompts and rate limits own the banner.
                // A failed GET is not a new message or an acknowledgement.
                let changed = ReadOutage::record(&mut chat.relay_outage, failure)
                    || state.phase != ConnectionPhase::Disconnected;
                chat.native.relay(None);
                chat.native.hold_voice();
                chat.environments_until_ms = None;
                state.phase = ConnectionPhase::Disconnected;
                state.link_health = LinkHealth::Healthy;
                return (changed, None);
            }
            Ok(tail) => tail,
        };
        if chat.native.projected() && tail.preview_only { return (false, None); }
        let h = &mut chat.history;
        let window = tail.snapshot.is_some() || tail.revision.is_some();
        // An equal timestamp is not a validator: a count-only correction
        // can leave every row and the last upload time unchanged.
        let stale = (tail.preview_only || tail.session.updated_at_ms.is_some())
            && tail.session.updated_at_ms < h.uploaded_at_ms;
        let wrong_hit = tail.snapshot.is_none() && tail.revision != h.revision;
        if window && (stale || wrong_hit) {
            if !tail.preview_only { chat.native.relay(None); }
            // A valid but outdated response ends this read's slow warning.
            // A speculative preview cannot speak for the active poll.
            return (!tail.preview_only && std::mem::take(&mut state.link_health) != LinkHealth::Healthy, None);
        }
        if !tail.preview_only {
            let owner_changed = chat.session.host != tail.session.host
                || chat.session.runtime != tail.session.runtime
                || chat.session.live != tail.session.live;
            // A later heartbeat must not revive a queued send on a different
            // computer. Busy and pending alone are normal as Q1 is picked up.
            if owner_changed || (tail.session.native_serverless() && tail.session.pending_delivery.is_none()) {
                chat.outbox.hold_unsent();
                chat.native.hold_voice();
            }
            if owner_changed || chat.session.busy != tail.session.busy
                || chat.session.pending_delivery != tail.session.pending_delivery
                || chat.session.message_count != tail.session.message_count
                || (window && tail.revision != h.revision)
            {
                chat.native.invalidate_idle();
            }
            chat.relay_outage = None;
            // A saved conversation is not evidence of a dead computer. Time
            // only a loss of live presence we observed for this session.
            // updated_at_ms is an upload time, not a last heartbeat.
            if tail.session.can_message() {
                chat.inactive_since = None;
            } else if chat.session.can_message() {
                chat.inactive_since = Some(SystemTime::now());
            }
            chat.native.relay(Some(&tail.session));
        }
        if chat.native.projected() && !tail.caught_up(chat, state) {
            // Keep observing real presence and outstanding deliveries, but
            // never replace a hosted turn with the last laptop upload.
            let recovered = std::mem::take(&mut state.link_health) != LinkHealth::Healthy;
            let changed = recovered || state.phase != ConnectionPhase::Connected
                || chat.session.live != tail.session.live || chat.session.busy != tail.session.busy
                || chat.session.pending_delivery != tail.session.pending_delivery
                || chat.session.runtime != tail.session.runtime;
            state.phase = ConnectionPhase::Connected;
            chat.context_poll_ms = None;
            chat.environments_until_ms = None;
            if tail.snapshot.is_some() && tail.session.native_serverless() && tail.session.live
                && !tail.session.busy && tail.session.pending_delivery == Some(false)
            {
                chat.session = tail.session.clone();
                return (changed, Some(tail));
            }
            chat.session = tail.session;
            return (changed, None);
        }
        (self.install_local_tail(tab, tail, error), None)
    }

    // Never call relay() a second time: a slow gateway read must not renew
    // the computer heartbeat. The poll owner has already rechecked the login.
    pub(super) fn finish_local_handoff(&mut self, tab: u64, tail: Tail) {
        if self.offline || self.phone_offline() || self.active_tab != tab { return; }
        let Some(chat) = self.synced.chats.get(&tab) else { return };
        if chat.native.projected() && chat.session.session_id == tail.session.session_id
            && self.native_deadline(tab, crate::app::sidebar::now_ms()).is_some()
            && tail.caught_up(chat, &self.session)
        {
            self.install_local_tail(tab, tail, None);
        }
    }

    fn install_local_tail(&mut self, tab: u64, mut tail: Tail, error: Option<String>) -> bool {
        let Some(chat) = self.synced.chats.get_mut(&tab) else { return false };
        let active = self.active_tab == tab;
        let (state, follow) = if active {
            (&mut self.session, self.follow)
        } else if let Some(p) = self.parked.iter_mut().find(|p| p.id == tab) {
            (&mut p.session, p.follow)
        } else {
            return false;
        };
        let h = &mut chat.history;
        let window = tail.snapshot.is_some() || tail.revision.is_some();
        let handoff = chat.native.projected();
        if handoff {
            chat.native.return_to_computer();
            state.execution_environments = None;
            state.provider_name = None;
            *h = History::default();
        }
        let mut changed = false;
        if let Some(mut snapshot) = tail.snapshot {
            if chat.session.host == tail.session.host && chat.session.runtime == tail.session.runtime {
                h.carry_prompt_date(state, &mut snapshot.pages);
            }
            if snapshot.pages.prior_prompt != h.clock_lookup {
                h.clock_lookup = None;
            }
            // The jump pill describes the newest reply, even while its rows
            // wait offscreen. Loading an older page must not roll this back.
            changed = state.turn_finished_at_ms != tail.reply_at_ms;
            state.turn_finished_at_ms = tail.reply_at_ms;
            h.revision = tail.revision;
            // Refresh in-place tool results and prose when the visible start
            // is stable. Delay a moving page edge until jump-to-latest.
            if h.validated.is_some()
                && !follow
                && !state.transcript.is_empty()
                && (h.reading_earlier
                    || h.loading_before.is_some()
                    || h.pages.first_seq() != snapshot.pages.first_seq())
            {
                changed |= h.waiting.is_none() || h.latest_pages().last_prompt != snapshot.pages.last_prompt;
                h.waiting = Some(snapshot);
            } else {
                h.install(snapshot, state);
                h.reading_earlier = false;
                h.waiting = None;
                h.loading_before = None;
                changed = true;
            }
            if let Some(started) = h
                .opened
                .take()
                .filter(|_| active && self.screen == Screen::Chat)
            {
                timing::stage("ui_local_open_to_history", started.elapsed());
                if !state.transcript.is_empty() {
                    h.render_started = Some(started);
                }
            }
        }
        if window {
            h.validated = Some(Instant::now());
            h.uploaded_at_ms = tail.session.updated_at_ms;
        }
        // A new total can change the header even on a conditional history hit.
        changed |= chat.session.transcript_bytes != tail.session.transcript_bytes
            || chat.session.message_count != tail.session.message_count;
        if tail.preview_only {
            // Only a normal poll owns connection, delivery and keepalive state.
            if tail.session.host == chat.session.host && tail.session.can_message() {
                changed |= h.preview_busy_at.is_some() != tail.session.busy;
                h.preview_busy_at = tail.session.busy.then(crate::app::sidebar::now_ms);
            }
            chat.session.transcript_bytes = tail.session.transcript_bytes;
            chat.session.message_count = tail.session.message_count;
            return changed;
        }
        // A metadata-only poll may have started before the preview. Its
        // arrival alone must not clear newer activity from the same host.
        if tail.session.host != chat.session.host || tail.session.updated_at_ms >= h.uploaded_at_ms {
            changed |= h.preview_busy_at.take().is_some();
        }
        // Conditional transcript hits can still change the pinned board. An
        // explicit empty snapshot clears it even if an old tool call remains.
        if handoff || chat.session.todos != tail.session.todos {
            state.todo_state = tail.session.todo_snapshot();
            changed = true;
        }
        // A successful read (including an unchanged window) is a working sync
        // connection. `live` only says whether this particular session can
        // accept a command, not whether its computer is online.
        // A contradictory offline/busy report cannot authorize a native send.
        // Keep it for the gate without claiming an expired laptop is working.
        let busy = tail.session.busy && tail.session.can_message();
        if !tail.session.native_serverless() { tail.session.busy = busy; }
        if !busy && tail.session.can_message() {
            h.idle_through = h.latest_pages().last_seq();
            h.idle_at_ms = Some(crate::app::sidebar::now_ms());
            h.clock_lookup = None;
        }
        if busy && !state.is_processing {
            state.turn_finished_at_ms = None;
        } else if state.is_processing && !busy && tail.session.can_message()
            && state.phase == ConnectionPhase::Connected && state.turn_finished_at_ms.is_none()
        {
            // Older computers may omit message dates. Only count an observed
            // live stop, never an initial idle read or a heartbeat expiring.
            state.turn_finished_at_ms = Some(crate::app::sidebar::now_ms());
        }
        let title = Some(tail.session.display_title());
        let live = tail.session.can_message();
        let now = crate::app::sidebar::now_ms();
        let expired = chat.environments_until_ms.is_none_or(|until| until <= now);
        chat.merge_environments(tail.session.context.as_mut().filter(|_| live), tail.session.host.as_deref(), now);
        changed |= expired && chat.environments_until_ms.is_some();
        let banner = error
            .or_else(|| chat.delivery_error.clone())
            .or_else(|| chat.uncertain.then(|| DELIVERY_UNCERTAIN.into()));
        changed |= state.phase != ConnectionPhase::Connected
            || state.link_health != LinkHealth::Healthy
            || state.session_title != title
            || state.is_processing != busy
            || state.error_banner != banner
            || chat.session.context != tail.session.context
            || chat.session.model != tail.session.model
            || state.working_dir != tail.session.cwd
            || chat.session.host != tail.session.host
            || chat.session.runtime != tail.session.runtime
            || chat.session.pending_delivery != tail.session.pending_delivery
            || chat.session.live != tail.session.live;
        state.phase = ConnectionPhase::Connected;
        state.link_health = LinkHealth::Healthy;
        state.session_title = title;
        state.working_dir.clone_from(&tail.session.cwd);
        state.is_processing = busy;
        state.error_banner = banner;
        chat.context_poll_ms = live.then_some(now);
        chat.session = tail.session;
        if changed {
            self.sync_turn_keepalive();
        }
        changed
    }
}

#[cfg(test)]
#[path = "synced_history_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "synced_map_history_tests.rs"]
mod map_tests;
