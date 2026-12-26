//! A tab's sends are ordered by HTTP acceptance, not by desktop pickup or the
//! end of a model turn. Only the front of `posts` can have a POST in flight.
//! Once accepted it is never posted again. Receipt reads have no send authority.
use super::*;
use crate::app::{a11y::A11yExt as _, outline_button};
use crate::app::queue_swipe::Source;
use crate::text_input::InputDraft;
use crate::theme::Theme;
use gpui::{AnyElement, div, prelude::*, px};
use jcode_mobile_core::session::{Role, user_prompt_text};
use jcode_mobile_core::{SessionImage, mobile_sync::SubmissionError};
use std::collections::VecDeque;

// Stay below the account-wide command limit and bound retained media per tab.
pub(super) const MAX_OUTSTANDING: usize = 8;

#[derive(Clone, Default)]
pub(super) struct Message {
    id: u64,
    pub(super) text: String,
    pub(super) images: Vec<SessionImage>,
    echoed: bool,
}

impl Message {
    fn new(text: String, images: Vec<SessionImage>) -> Self {
        // A receipt can arrive mid-drag and identical prompts can trade places.
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self { id: NEXT.fetch_add(1, Ordering::Relaxed), text, images, echoed: false }
    }

    fn display_text(&self) -> std::borrow::Cow<'_, str> {
        if self.text.is_empty() {
            crate::app::attachments::caption(&self.images).into()
        } else {
            self.text.as_str().into()
        }
    }

    fn preview(&self) -> Option<SentPreview> {
        Some(SentPreview {
            id: self.id,
            text: user_prompt_text(&self.display_text())?.trim().to_owned(),
            media_ids: wire_ids(&self.images).collect(),
        })
    }
}

struct SentPreview {
    id: u64,
    text: String,
    media_ids: Vec<MediaId>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MediaId {
    Video(u64),
    Photo(u64),
    File(u64),
}

// File tiles are restored from the text after the original media slots.
fn wire_ids(items: &[SessionImage]) -> impl Iterator<Item = MediaId> {
    items.iter().filter(|m| m.file_name().is_none())
        .map(|m| if m.is_video() { MediaId::Video(m.id) } else { MediaId::Photo(m.id) })
        .chain(items.iter().filter(|m| m.file_name().is_some()).map(|m| MediaId::File(m.id)))
}

// Legacy rows may omit attachments entirely. Otherwise require a complete
// group. Desktop only re-encodes photos, never original videos or files.
fn matches_media(images: &[SessionImage], mut ids: impl Iterator<Item = MediaId>, thumbnails: bool) -> bool {
    images.is_empty() || (images.iter().all(|m| match ids.next() {
        Some(MediaId::Video(id)) => m.is_video() && id == m.id,
        Some(MediaId::File(id)) => m.file_name().is_some() && id == m.id,
        Some(MediaId::Photo(id)) => m.is_photo() && (id == m.id || thumbnails && m.media_type == "image/jpeg"),
        None => false,
    }) && ids.next().is_none())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Review {
    Earlier(u64),
    SaveAndReview(u64),
    Saved,
}

#[derive(Default)]
pub(super) struct Outbox {
    posts: VecDeque<Message>,
    receipts: VecDeque<(String, Message)>,
    // A live serverless computer can start working before the first POST
    // returns. Keep the original admission for this burst, not for later taps.
    pub(super) live_batch: Option<native::LiveBatch>,
    review: VecDeque<Message>,
    // Exactly one editor can be put aside to break the full-queue deadlock.
    // It is not a command and never participates in receipt processing.
    saved: Option<Box<(InputDraft, Vec<SessionImage>)>>,
    last_user_seq: Option<u64>,
    // Never keep media or send authority for a completed command. A late
    // echo must not consume the next identical follow-up's preview.
    confirmed: VecDeque<SentPreview>,
}

impl Outbox {
    /// History and command reads race each other. Match a new user sequence
    /// only once, and never to a POST still waiting for its turn on the wire.
    /// This only affects presentation, never receipt ownership or retries.
    pub(super) fn observe_history(&mut self, state: &SessionState) {
        // Only user IDs are wire sequence numbers here. Synthetic tool rows
        // can have the high bit set, so do not partition on arbitrary IDs.
        let start = state.transcript.iter().rposition(|entry| {
            entry.role == Role::User && Some(entry.id) <= self.last_user_seq
        }).map_or(0, |i| i + 1);
        for entry in &state.transcript[start..] {
            if entry.role != Role::User {
                continue;
            }
            self.last_user_seq = Some(entry.id);
            let images = state.images_for(entry.id);
            let Some(caption) = crate::app::pinned_prompt::caption(&entry.text, images) else {
                continue;
            };
            let video = history::video_caption(&entry.text, images).and_then(user_prompt_text).map(str::trim);
            let matches_text = |text: &str| text == caption || Some(text) == video;
            // Prefer an exact echo anywhere in the eligible queue to a
            // thumbnail-only match with an earlier, identically captioned send.
            for thumbnails in [false, true] {
                if thumbnails && !images.iter().any(|m| m.media_type == "image/jpeg") { break; }
                if let Some(i) = self.confirmed.iter().position(|s| {
                    matches_text(&s.text) && matches_media(images, s.media_ids.iter().copied(), thumbnails)
                }) {
                    self.confirmed.remove(i);
                    break;
                }
                let mut candidates = self.receipts.iter_mut().map(|(_, m)| m).chain(self.posts.front_mut());
                if let Some(message) = candidates.find(|m| {
                    !m.echoed && user_prompt_text(&m.display_text()).map(str::trim).is_some_and(matches_text)
                        && matches_media(images, wire_ids(&m.images), thumbnails)
                }) {
                    message.echoed = true;
                    break;
                }
                if self.observe_combined(video.unwrap_or(&caption), images, thumbnails) {
                    break;
                }
            }
        }
    }

    /// Desktop joins adjacent user interrupts with a blank line. A single
    /// multiline send takes precedence above. Otherwise match the entire row,
    /// including all media, without splitting paragraphs inside a prompt.
    fn observe_combined(&mut self, text: &str, images: &[SessionImage], thumbnails: bool) -> bool {
        if !text.contains("\n\n") { return false; }
        // A newer POST can be done while an older receipt is still pending.
        // Only the front POST may have reached the computer. Preserve every
        // receipt, even when its preview is no longer needed.
        let pending: Vec<_> = self.receipts.iter().map(|(_, m)| m).chain(self.posts.front())
            .filter(|m| !m.echoed).filter_map(Message::preview).collect();
        let mut parts: Vec<_> = self.confirmed.iter().chain(&pending).collect();
        parts.sort_unstable_by_key(|part| part.id);
        for start in 0..parts.len() {
            let mut rest = text;
            for end in start..parts.len() {
                let Some(tail) = rest.strip_prefix(&parts[end].text) else { break };
                if tail.is_empty() {
                    let group = &parts[start..=end];
                    let ids = group.iter().flat_map(|part| part.media_ids.iter().copied());
                    if start == end || !matches_media(images, ids, thumbnails) { break; }
                    let matched: Vec<_> = group.iter().map(|part| part.id).collect();
                    self.confirmed.retain(|part| !matched.contains(&part.id));
                    for m in self.receipts.iter_mut().map(|(_, m)| m).chain(self.posts.front_mut()) {
                        if matched.contains(&m.id) { m.echoed = true; }
                    }
                    return true;
                }
                let Some(next) = tail.strip_prefix("\n\n") else { break };
                rest = next;
            }
        }
        false
    }

    fn confirmed(&mut self, message: Message) {
        // This control produces a system notice, not a user history row.
        // Only a successful receipt settles it. Failed sends still need review.
        if message.images.is_empty() && message.text.trim() == "/model auto-account" {
            return;
        }
        if !message.echoed && let Some(preview) = message.preview() {
            if self.confirmed.len() == MAX_OUTSTANDING {
                self.confirmed.pop_front();
            }
            self.confirmed.push_back(preview);
        }
    }

    pub(super) fn pending(&self) -> Option<&str> {
        self.receipts.front().map(|(id, _)| id.as_str())
    }

    pub(super) fn outstanding(&self) -> usize {
        self.posts.len() + self.receipts.len()
    }

    pub(super) fn has_room(&self) -> bool {
        self.outstanding() + self.review.len() < MAX_OUTSTANDING
    }

    pub(super) fn retained(&self) -> bool {
        self.outstanding() > 0 || !self.review.is_empty() || self.saved.is_some()
    }

    /// Tab close or path loss revokes queued work, not the ownership
    /// of a POST already on the wire or of a receipt still to be read.
    pub(super) fn hold_unsent(&mut self) {
        self.live_batch = None;
        if self.posts.len() > 1 {
            self.review.extend(self.posts.drain(1..));
        }
    }

    #[cfg(test)]
    pub(super) fn seed_receipt(&mut self, id: String, images: Vec<SessionImage>) {
        self.receipts.push_back((
            id,
            Message::new("Submitted".into(), images),
        ));
    }

    #[cfg(test)]
    pub(super) fn receipt_images(&self) -> usize {
        self.receipts
            .iter()
            .map(|(_, message)| message.images.len())
            .sum()
    }

    #[cfg(test)]
    pub(super) fn seed_post(&mut self, text: &str, images: Vec<SessionImage>) {
        self.posts.push_back(Message::new(text.into(), images));
    }
}

impl MobileApp {
    // The first POST may already be on the wire. Leave it and all receipt
    // reads alone, but require review of unsent work even if the path
    // returns before that POST finishes, including in parked tabs.
    pub(in crate::app) fn hold_queued_computer_messages(&mut self) {
        for chat in self.synced.chats.values_mut() {
            chat.outbox.hold_unsent();
        }
    }

    pub(in crate::app) fn take_queued_post(&mut self, id: u64) -> Option<(String, Vec<SessionImage>)> {
        let chat = self.synced.chats.get_mut(&self.active_tab)?;
        if self.session.session_id.as_ref() != Some(&chat.session.session_id) { return None; }
        let waiting = &mut chat.native.voice_queue;
        if let Some(index) = waiting.iter().position(|m| m.id == id) {
            let message = waiting.remove(index)?;
            return Some((message.text, message.images));
        }
        // The first post is already on the wire. Never touch it or a receipt.
        let posts = &mut chat.outbox.posts;
        let index = posts.iter().position(|m| m.id == id)?;
        if index == 0 { return None; }
        let message = posts.remove(index)?;
        Some((message.text, message.images))
    }

    pub(in crate::app) fn local_delivery_status(&self, session: &SessionState) -> Option<String> {
        let id = session.session_id.as_ref()?;
        let chat = self
            .synced
            .chats
            .values()
            .find(|c| c.session.session_id == *id)?;
        let queue = &chat.outbox;
        if chat.uncertain {
            return Some("Check delivery on your computer before sending again.".into());
        }
        if !queue.has_room() {
            return Some("Outbox full. Check pending messages before sending more.".into());
        }
        None
    }

    /// Reconcile against what actually reached the screen, not an ahead-of-
    /// reader snapshot. Include any parked tab being drawn as a swipe preview.
    pub(in crate::app) fn reconcile_pending_prompts(&mut self) {
        for (tab, chat) in &mut self.synced.chats {
            // Gateway history has no relay sequence numbers. A repeated
            // native prompt must not hide an unresolved computer card.
            if chat.native.projected() || (chat.outbox.outstanding() == 0 && chat.outbox.confirmed.is_empty()) {
                continue;
            }
            if *tab == self.active_tab {
                chat.outbox.observe_history(&self.session);
            } else if let Some(parked) = self.parked.iter().find(|p| p.id == *tab) {
                chat.outbox.observe_history(&parked.session);
            }
        }
    }

    /// Project transport-owned previews into the transcript's scroll column,
    /// never the authoritative history. Each tab draws only its own outbox.
    pub(in crate::app) fn pending_prompts(
        &self,
        tab: u64,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mut cards = Vec::new();
        if let Some(chat) = self.synced.chats.get(&tab) {
            let queue = &chat.outbox;
            // The receipt can finish before the next history window. Keep a
            // text-only bridge until that echo arrives, without retaining
            // media, blocking a later send, or granting retry authority.
            for (i, sent) in queue.confirmed.iter().enumerate() {
                cards.push(Self::pending_card(cards.len() + 1, "Sent", &sent.text, None, t)
                    .debug_selector(move || format!("computer-sent-{i}")));
            }
            let receipts = queue.receipts.iter().map(|(_, m)| ("Submitted", m, false));
            let posts = queue.posts.iter().enumerate().map(|(i, m)| {
                (if i == 0 { "Sending" } else { "Queued" }, m, i > 0)
            });
            for (i, (stage, message, waiting)) in receipts.chain(posts).enumerate() {
                if message.echoed { continue; }
                let kind = if stage == "Sending" { "sending" } else { "queued" };
                let photos = self.render_prompt_photos(&message.images, t, cx);
                cards.push(Self::pending_card(cards.len() + 1, stage, &message.display_text(), photos, t)
                    .when(waiting && tab == self.active_tab, |row| {
                        self.swipe_to_recall(row, Source::Computer(message.id), t, cx)
                    })
                    .debug_selector(move || format!("computer-{kind}-{i}")));
            }
            if let Some((stage, message)) = chat.native.voice_progress() {
                cards.push(Self::pending_card(cards.len() + 1, stage, &message.text, None, t)
                    .debug_selector(|| "serverless-voice-post".into()));
            }
            for (i, message) in chat.native.voice_queue.iter().enumerate() {
                cards.push(Self::pending_card(cards.len() + 1, "Queued", &message.text, None, t)
                    .when(tab == self.active_tab, |row| {
                        self.swipe_to_recall(row, Source::Computer(message.id), t, cx)
                    })
                    .debug_selector(move || format!("serverless-voice-queued-{i}")));
            }
        }
        // Speech can finish out of order while earlier typed messages are
        // already in the Cloud transcript or awaiting their computer echo.
        let offset = cards.len() + self.tab_session(tab).map_or(0, |s| s.pending_interrupts.len());
        cards.extend(self.pending_voice_prompts(tab, offset, t, cx));
        (!cards.is_empty()).then(|| {
            div().flex().flex_col().flex_none().min_w_0().w_full()
                .gap(px(14.)).children(cards).into_any_element()
        })
    }

    fn review_action(&self, cx: &gpui::App) -> Option<Review> {
        let chat = self.synced.chats.get(&self.active_tab)?;
        if chat.uncertain || self.session.session_id.as_ref() != Some(&chat.session.session_id)
            || self.attaching_media() || self.auto_send.is_some() || self.waking_draft.is_some()
            || self.voice.starting || self.voice.recording.is_some() || self.voice.busy || self.voice.sending()
        {
            return None;
        }
        let queue = &chat.outbox;
        if self.composer.read(cx).text().is_empty() && self.attach.pending.is_empty() {
            if queue.saved.is_some() { return Some(Review::Saved); }
            let first = queue.review.front().or_else(|| chat.native.voice_review.front())?;
            return Some(Review::Earlier(first.id));
        }
        if !queue.has_room() && queue.saved.is_none() {
            return Some(Review::SaveAndReview(queue.review.front()?.id));
        }
        None
    }

    pub(in crate::app) fn local_review_control(
        &self,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tab = self.active_tab;
        let generation = self.auth_generation;
        let chat = self.synced.chats.get(&tab)?;
        if chat.uncertain || (chat.outbox.review.is_empty() && chat.outbox.saved.is_none()
            && chat.native.voice_review.is_empty()) {
            return None;
        }
        let action = self.review_action(cx);
        let title = match action {
            Some(Review::Earlier(_)) => "Restore message to review",
            Some(Review::SaveAndReview(_)) => "Keep this draft and review",
            Some(Review::Saved) => "Restore saved draft",
            None if chat.outbox.saved.is_some() => "Finish this message to restore your draft",
            None => "Finish this draft to review an earlier send",
        };
        Some(
            outline_button("review-computer-message", title, action.is_some(), t)
                .a11y_button(title)
                .when_some(action, |d, action| {
                    d.on_click(cx.listener(move |this, _, _, cx| {
                        if this.active_tab == tab && this.auth_generation == generation {
                            this.review_local_message(action, cx);
                        }
                    }))
                })
                .into_any_element(),
        )
    }

    fn review_local_message(&mut self, action: Review, cx: &mut Context<Self>) {
        // A late click cannot displace a new draft or select a different post.
        if self.review_action(cx) != Some(action) { return; }
        let Some(chat) = self.synced.chats.get_mut(&self.active_tab) else { return };
        let (draft, images) = if action == Review::Saved {
            let Some(saved) = chat.outbox.saved.take() else { return };
            *saved
        } else {
            let Some(message) = chat.outbox.review.pop_front().or_else(|| chat.native.voice_review.pop_front()) else { return };
            if matches!(action, Review::SaveAndReview(_)) {
                chat.outbox.saved = Some(Box::new((
                    self.composer.read(cx).save_draft(), std::mem::take(&mut self.attach.pending),
                )));
            }
            if self.session.error_banner == chat.delivery_error {
                self.session.error_banner = None;
            }
            chat.delivery_error = None;
            (InputDraft::from_text(message.text), message.images)
        };
        self.feel.recalled_at = Some(Instant::now());
        self.dismiss_attach_menu();
        self.attach.pending = images;
        self.composer.update(cx, |input, cx| input.restore_draft(draft, cx));
        cx.notify();
    }

    pub(in crate::app) fn send_local_voice(
        &mut self,
        text: &str,
        images: &[SessionImage],
        cx: &mut Context<Self>,
    ) -> bool {
        // Pull-to-send never authorizes a cloud transfer, including if the
        // computer disappeared between microphone startup and finalization.
        let message = Message::new(text.trim().into(), images.to_vec());
        if let Some(status) = self.native_status_for(&self.session) {
            return self.enqueue_native_voice(status, message, cx);
        }
        self.enqueue_local_message(message, cx)
    }

    pub(in crate::app) fn send_local_draft(&mut self, cx: &mut Context<Self>) {
        if self.native_status_for(&self.session).is_some() {
            self.send_native_draft(cx);
            return;
        }
        if self.offline || self.phone_offline() || self.attaching_media() || !self.local_chat_ready(&self.session) {
            return;
        }
        let text = self.composer.read(cx).text().trim().to_owned();
        let images = self.attach.pending.clone();
        if text.is_empty() && images.is_empty() {
            return;
        }
        if self.local_chat_cloud_failover(&self.session) {
            if !images.is_empty() {
                self.session.error_banner = Some(
                    "Move this session to the cloud with a text message before attaching media."
                        .into(),
                );
                cx.notify();
                return;
            }
            let session = self.synced.chats[&self.active_tab].session.clone();
            self.submit_local_chat_cloud_failover(session, text, cx);
            return;
        }
        if self.enqueue_local_message(Message::new(text, images), cx) {
            // Transfer ownership now. A second tap cannot duplicate this text or
            // photo. No delayed callback is allowed to clear a newer draft.
            self.attach.pending.clear();
            self.attach.menu = false;
            self.composer.update(cx, |input, cx| input.set_text("", cx));
        }
    }

    pub(super) fn enqueue_local_message(&mut self, message: Message, cx: &mut Context<Self>) -> bool {
        let tab = self.active_tab;
        if self.offline || self.phone_offline()
            || self.account.is_none()
            || self.native_status_for(&self.session).is_some()
            || !self.local_chat_ready(&self.session)
            || !matches!(
                self.session.phase,
                ConnectionPhase::Connected | ConnectionPhase::Provisioning { .. }
            )
            || (message.text.is_empty() && message.images.is_empty())
        {
            return false;
        }
        // Refuse both voice and typed drafts before taking ownership, not
        // after a text-only fallback or an avoidable failed submission.
        let large_videos = self.large_videos(tab);
        if let Err(error) = mobile_sync::validate_message_images(&message.images, large_videos) {
            self.session.error_banner = Some(error);
            cx.notify();
            return false;
        }
        let Some(chat) = self.synced.chats.get_mut(&tab) else {
            return false;
        };
        if !chat.session.can_message()
            || self.session.session_id.as_ref() != Some(&chat.session.session_id)
        {
            return false;
        }
        // Baseline before the first POST, even if history arrived between
        // frames. A repeated instruction is still a distinct pending send.
        if !chat.native.projected() {
            chat.outbox.observe_history(&self.session);
        }
        if chat.outbox.outstanding() == 0 {
            chat.outbox.live_batch = chat.native.live_batch(&chat.session, self.auth_generation);
        }
        let start = chat.outbox.posts.is_empty();
        chat.outbox.posts.push_back(message);
        let source = Self::computer_review_id(&chat.session);
        if chat.outbox.review.is_empty() {
            chat.delivery_error = None;
            self.session.error_banner = None;
        }
        self.follow = true;
        self.stream_motion.reset();
        self.prompt_returns_to_inbox(source);
        self.feel_sent();
        if start {
            self.post_local_front(tab, cx);
        }
        cx.notify();
        true
    }

    fn post_local_front(&mut self, tab: u64, cx: &mut Context<Self>) {
        let Some(account) = self.account.clone() else {
            return;
        };
        let generation = self.auth_generation;
        let chat = &self.synced.chats[&tab];
        let Some(message) = chat.outbox.posts.front().cloned() else {
            return;
        };
        let session = chat.session.clone();
        #[cfg(any(test, all(target_os = "android", debug_assertions)))]
        {
            self.debug_share_probe.submitted_count += 1;
        }
        let expected = account.clone();
        let task = cx.background_spawn(async move {
            let text = if message.text.is_empty() {
                crate::app::attachments::caption(&message.images)
            } else {
                message.text
            };
            mobile_sync::submit_message(&account, &session, &text, &message.images)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.complete_local_submission(tab, &expected, generation, result, cx);
            });
        })
        .detach();
    }

    pub(super) fn complete_local_submission(
        &mut self,
        tab: u64,
        account: &jcode_mobile_core::Account,
        generation: u64,
        result: Result<Command, SubmissionError>,
        cx: &mut Context<Self>,
    ) {
        if self.auth_generation != generation || !same_account(self.account.as_ref(), account) {
            return;
        }
        // Check the owner before popping the in-flight POST. Seeing its own
        // delivery in a relay poll is not a switch to native delivery.
        let current = !self.offline && !self.phone_offline()
            && self.local_chat_current(tab, account, generation)
            && self.tab_session(tab).is_some_and(|s| self.native_status_for(s).is_none());
        let Some(chat) = self.synced.chats.get_mut(&tab) else {
            return;
        };
        let Some(post) = chat.outbox.posts.pop_front() else {
            return;
        };
        let result = result.and_then(|command| {
            let done = command
                .message_complete(&chat.session.session_id)
                .map_err(SubmissionError::Uncertain)?;
            if chat
                .outbox
                .receipts
                .iter()
                .any(|(id, _)| id == &command.command_id)
            {
                return Err(SubmissionError::Uncertain(
                    "Repeated message receipt".into(),
                ));
            }
            Ok((done, command.command_id))
        });
        let accepted = result.is_ok();
        if accepted && let Some(hint) = self.synced.hosted.get_mut(&chat.session.session_id) {
            hint.started = true;
        }
        match result {
            Ok((true, _)) => {
                chat.native.invalidate_idle();
                chat.outbox.confirmed(post);
                chat.history_wake.notify_one();
            }
            Ok((false, id)) => {
                let first = chat.outbox.receipts.is_empty();
                chat.outbox.receipts.push_back((id, post));
                if first {
                    chat.receipt_wake.notify_one();
                }
            }
            Err(error) => {
                chat.native.invalidate_idle();
                chat.history_wake.notify_one();
                chat.outbox.review.push_back(post);
                chat.delivery_error = Some(match error {
                    SubmissionError::Rejected(reason) => reason,
                    SubmissionError::Uncertain(reason) => {
                        chat.uncertain = true;
                        format!(
                            "Message delivery uncertain: {reason}. Check the computer before retrying."
                        )
                    }
                });
            }
        }
        let can_continue = accepted && current && chat.session.can_message()
            && !chat.uncertain && chat.receipt_outage.is_none();
        if !can_continue && !chat.outbox.posts.is_empty() {
            chat.outbox.review.append(&mut chat.outbox.posts);
            chat.delivery_error
                .get_or_insert_with(|| "Connection changed. Review unsent messages.".into());
        }
        let send_next = !chat.outbox.posts.is_empty();
        if !can_continue || chat.outbox.outstanding() == 0 {
            chat.outbox.live_batch = None;
        }
        if let Some(error) = chat.delivery_error.clone() {
            if let Some(state) = self.local_session_mut(tab) {
                state.error_banner = Some(error);
            }
        }
        if send_next {
            self.post_local_front(tab, cx);
        }
        cx.notify();
    }

    pub(super) fn apply_local_command(
        &mut self,
        tab: u64,
        command: Option<Result<Command, ReadFailure>>,
    ) -> Option<String> {
        let chat = self.synced.chats.get_mut(&tab)?;
        let Some(result) = command else { return chat.delivery_error.clone() };
        let expected = chat.outbox.pending()?;
        // A failed GET or malformed receipt cannot acknowledge, reject, or
        // authorize a second POST. A later POST cannot clear this clock.
        let command = match result {
            Ok(command) if command.command_id == expected => command,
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
        if matches!(outcome, Ok(false)) {
            return None;
        }
        let (_, message) = chat.outbox.receipts.pop_front()?;
        if outcome.is_err() || chat.outbox.outstanding() == 0 {
            chat.outbox.live_batch = None;
        }
        // Either terminal result can race a previously healthy idle check.
        // Ask for current history, never re-post this message.
        chat.native.invalidate_idle();
        chat.history_wake.notify_one();
        if let Err(error) = outcome {
            chat.outbox.review.push_back(message);
            chat.delivery_error = Some(error.clone());
            if let Some(state) = self.local_session_mut(tab) {
                state.error_banner = Some(error.clone());
            }
            return Some(error);
        }
        if let Some(hint) = self.synced.hosted.get_mut(&chat.session.session_id) {
            hint.started = true;
        }
        chat.outbox.confirmed(message);
        None
    }
}
