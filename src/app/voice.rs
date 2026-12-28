//! Ephemeral voice capture. Never persisted, automatically discarded on navigation.
use super::*;
use crate::voice_stream::{Completion, MicGate, Recording};
use jcode_mobile_core::SessionImage;
use std::collections::VecDeque;

#[path = "voice_settings.rs"]
mod settings;

// Only iOS can enqueue START synchronously and arbitrate exclusive capture
// on its own worker. Other backends need a background caller and a MicGate.
const NATIVE_MIC_HANDOFF: bool = cfg!(target_os = "ios");

/// The previous worker already has its stop signal. Let the next iOS worker
/// wait on MicSlot for teardown, not on a finalizer that may not have run yet.
fn dispatch_start<F: std::future::Future<Output = Result<Recording, String>> + Send + 'static>(
    cx: &Context<MobileApp>,
    native_handoff: bool,
    gate: Option<MicGate>,
    start: impl FnOnce() -> F + Send + 'static,
) -> futures::future::Either<F, gpui::Task<Result<Recording, String>>> {
    if native_handoff {
        futures::future::Either::Left(start())
    } else {
        futures::future::Either::Right(cx.background_spawn(async move {
            if let Some(gate) = gate {
                gate.wait(Duration::from_secs(3));
            }
            start().await
        }))
    }
}

/// A pull authorizes only the destination and media visible when it started.
/// The draft retains the Arc-backed originals until transport handoff. This
/// keeps cancellation, tab parking and failed sends lossless and in order.
#[derive(Default)]
struct VoicePrompt {
    session_id: Option<String>,
    phone_path_epoch: u64,
    local: bool,
    images: Vec<SessionImage>,
    changed: bool,
}

impl VoicePrompt {
    fn contains(&self, id: u64) -> bool {
        self.images.iter().any(|image| image.id == id)
    }
}

/// A pulled voice message that finished while the finger kept going. It
/// finalizes in the background, in order, so the next pull can record at once.
struct Segment {
    id: u64,
    tab: u64,
    prompt: VoicePrompt,
    /// Live preview text, kept for review if finalization fails.
    partial: String,
    draft_only: bool,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    result: Option<Result<String, String>>,
}

#[derive(Default)]
struct LiveDictation {
    prompt: VoicePrompt,
    original: Option<crate::text_input::InputDraft>,
    base: String,
    shown: Option<String>,
    transcript: String,
    draft_only: bool,
    heard_words: bool,
    levels: Vec<f32>,
}

impl LiveDictation {
    fn owns(&self, text: &str) -> bool {
        self.original.is_some() && self.shown.as_deref() == Some(text)
    }

    fn compose(&self) -> String {
        if self.transcript.is_empty() {
            self.base.clone()
        } else {
            jcode_mobile_core::voice::append(&self.base, &self.transcript)
        }
    }
}

#[derive(Default)]
pub(super) struct VoiceState {
    pub(super) preparation: Option<crate::voice_capture::Preparation>,
    #[cfg(any(target_os = "ios", all(test, target_os = "linux")))]
    pub(super) last_mic: Option<settings::LastMic>,
    pub recording: Option<Recording>,
    pub busy: bool,
    pub starting: bool,
    pub auto_send: bool,
    pub began: Option<std::time::Instant>,
    pub(super) stop_requested: bool,
    generation: u64,
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    error: Option<String>,
    live: LiveDictation,
    segments: VecDeque<Segment>,
    next_segment: u64,
    /// Blocking backends only. Opens when the last segment releases capture.
    mic_gate: Option<MicGate>,
}
impl VoiceState {
    /// Finished voice messages still transcribing in the background.
    pub fn sending(&self) -> bool {
        !self.segments.is_empty()
    }

    pub(super) fn reserves(&self, tab: u64, item: &SessionImage) -> bool {
        let id = item.picker_identity();
        self.segments.iter().any(|s| {
            s.tab == tab && s.prompt.images.iter().any(|old| old.picker_identity().matches(id))
        })
    }

    pub(super) fn draft_only(&self) -> bool {
        self.live.draft_only && self.recording.is_some()
    }

    /// Removing and reattaching identical bytes must not renew send permission.
    pub(super) fn removed_attachment(&mut self, id: u64) {
        for prompt in std::iter::once(&mut self.live.prompt)
            .chain(self.segments.iter_mut().map(|segment| &mut segment.prompt))
        {
            if prompt.contains(id) {
                prompt.images.retain(|image| image.id != id);
                prompt.changed = true;
            }
        }
    }

    pub fn status(&self) -> Option<String> {
        if self.draft_only() {
            return Some("Cloud voice limit reached. Stop to review your on-device draft.".into());
        }
        if self.starting {
            Some(
                if self.stop_requested {
                    "Finishing microphone startup…"
                } else {
                    "Preparing microphone…"
                }
                .into(),
            )
        } else if self.recording.is_some() && self.auto_send {
            Some("Recording. Release to send, or cancel to discard.".into())
        } else if self.recording.is_some() {
            Some("Recording. Tap stop to transcribe, or cancel to discard.".into())
        } else if self.busy && self.live.draft_only {
            Some("Finishing on-device draft…".into())
        } else if self.busy {
            Some(
                if self.auto_send {
                    "Transcribing, then sending voice message…"
                } else {
                    "Transcribing…"
                }
                .into(),
            )
        } else if self.segments.iter().any(|s| s.draft_only) {
            Some("Finishing on-device draft…".into())
        } else if self.sending() {
            Some("Transcribing, then sending voice message…".into())
        } else {
            self.error.clone()
        }
    }

    pub fn has_error(&self) -> bool {
        self.error.is_some()
    }

    pub(super) fn levels(&self) -> &[f32] {
        &self.live.levels
    }

    #[cfg(test)]
    pub(super) fn seed_live_preview_for_test(
        &mut self,
        original: crate::text_input::InputDraft,
        text: &str,
    ) {
        self.live = LiveDictation {
            prompt: std::mem::take(&mut self.live.prompt),
            original: Some(original),
            base: String::new(),
            shown: Some(String::new()),
            transcript: text.into(),
            draft_only: false,
            heard_words: !text.is_empty(),
            levels: Vec::new(),
        };
    }
}
impl MobileApp {
    pub(super) fn voice_pending_on(&self, tab: u64) -> bool {
        self.voice.segments.iter().any(|segment| segment.tab == tab)
    }

    /// A released pull displays its own photos. Neither a subsequent pull nor
    /// the editable tray may claim those same photos while it transcribes.
    pub(super) fn unreserved_attachments(&self) -> Vec<SessionImage> {
        self.attach.pending.iter().filter(|image| !self.voice.reserves(self.active_tab, image))
            .cloned().collect()
    }

    pub(super) fn pending_voice_prompts(
        &self,
        tab: u64,
        offset: usize,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::Div> {
        self.voice.segments.iter().filter(|s| s.tab == tab).enumerate().map(|(i, segment)| {
            let (stage, text) = match &segment.result {
                Some(Ok(text)) if !text.trim().is_empty() && !segment.prompt.changed => ("Queued", text),
                Some(_) => ("Needs review", &segment.partial),
                None => ("Transcribing…", &segment.partial),
            };
            let id = segment.id;
            let photos = self.render_prompt_photos(&segment.prompt.images, t, cx)
                .map(|grid| grid.debug_selector(move || format!("voice-photos-{id}")));
            Self::pending_card(offset + i + 1, stage, text, photos, t)
                .when(tab == self.active_tab && stage == "Queued", |row| {
                    self.swipe_to_recall(row, queue_swipe::Source::Voice(id), t, cx)
                })
                .debug_selector(move || format!("voice-queued-{id}"))
        }).collect()
    }

    // The previous segment can still fail, leaving its own text and photos
    // for review. Move the selected reservation into a separate recovery slot
    // until earlier dictations settle. Never combine their attachments.
    pub(super) fn take_queued_voice(&mut self, id: u64) -> bool {
        let Some(index) = self.voice.segments.iter().position(|s| {
            s.id == id && s.tab == self.active_tab && s.prompt.session_id == self.session.session_id
                && s.prompt.local == self.is_local_chat() && !s.prompt.changed
        }) else { return false };
        let segment = &self.voice.segments[index];
        let Some(Ok(text)) = &segment.result else { return false };
        if text.trim().is_empty() || segment.prompt.images.iter().any(|image| !self.attach.pending.contains(image))
            || !self.session.stage_recalled_prompt(text.trim().to_owned(), segment.prompt.images.clone()) {
            return false;
        }
        self.attach.pending.retain(|image| !segment.prompt.contains(image.id));
        self.voice.segments.remove(index);
        self.feel_voice_motion_changed();
        true
    }

    /// Remove only our own provisional text. User edits and IME state are never
    /// rolled back if they changed the input after a partial result was painted.
    fn restore_voice_draft(&mut self, cx: &mut Context<Self>) -> bool {
        let owned = self.voice.live.owns(self.composer.read(cx).text());
        if let Some(draft) = self.voice.live.original.take() {
            if owned {
                self.composer
                    .update(cx, |input, cx| input.restore_draft(draft, cx));
            }
        }
        owned
    }

    fn apply_voice_revision(
        &mut self,
        generation: u64,
        tab: u64,
        text: String,
        cx: &mut Context<Self>,
    ) {
        if self.voice.generation != generation
            || self.active_tab != tab
            || self.voice.live.original.is_none()
            || self.voice.busy
            || self.voice.starting
        {
            return;
        }
        // Both recognizers publish complete replacements, including corrections
        // and retractions. Never overlap-merge with an older hypothesis.
        self.voice.live.transcript = text;
        if self.voice.live.owns(self.composer.read(cx).text()) {
            let text = self.voice.live.compose();
            self.composer
                .update(cx, |input, cx| input.set_text(text.clone(), cx));
            self.voice.live.shown = Some(text);
            if !self.voice.live.heard_words && !self.voice.live.transcript.trim().is_empty() {
                self.voice.live.heard_words = true;
                #[cfg(any(target_os = "ios", all(test, target_os = "linux")))]
                if let Some(last) = &mut self.voice.last_mic {
                    last.words.get_or_insert_with(std::time::Instant::now);
                }
                if let Some(started) = self.voice.began {
                    crate::perf::record("voice.start_to_words", started.elapsed());
                }
            }
        }
        cx.notify();
    }

    fn finish_live_voice(
        &mut self,
        generation: u64,
        tab: u64,
        result: Result<String, String>,
        cx: &mut Context<Self>,
    ) {
        if self.voice.generation != generation || self.active_tab != tab {
            return;
        }
        self.feel.voice_gesture.dismiss();
        self.feel.voice_wheel_at = None;
        self.feel.voice_pan_ended = true;
        // A live failure (for example a lost device recognizer) can finish
        // before an earlier pull. Keep its words and photos in spoken order.
        if let Some(recording) = self.voice.recording.take()
            && self.voice.auto_send && self.voice.sending()
        {
            let (id, _) = self.stage_voice_segment(&recording, cx);
            self.voice_segment_done(id, result, None, cx);
            return;
        }
        self.finish_dictation(generation, tab, result, cx);
    }

    fn poll_live_voice(&mut self, generation: u64, tab: u64, cx: &mut Context<Self>) -> bool {
        if self.voice.generation != generation || self.active_tab != tab {
            return false;
        }
        let Some(recording) = self.voice.recording.as_ref() else {
            return false;
        };
        let levels = recording.levels();
        let finished = recording.poll_finished();
        let revision = recording.poll_transcript();
        if !self.voice.live.draft_only && recording.draft_only() {
            self.voice.live.draft_only = true;
            cx.notify();
        }
        // An unavailable meter snapshot is not a sudden drop to silence.
        if !levels.is_empty() && levels != self.voice.live.levels {
            #[cfg(any(target_os = "ios", all(test, target_os = "linux")))]
            if let Some(last) = &mut self.voice.last_mic {
                last.meter.get_or_insert_with(std::time::Instant::now);
            }
            self.voice.live.levels = levels;
            cx.notify();
        }
        if let Some(text) = revision {
            self.apply_voice_revision(generation, tab, text, cx);
        }
        if let Some(result) = finished {
            self.finish_live_voice(generation, tab, result, cx);
            return false;
        }
        true
    }

    fn start_live_voice(&mut self, cx: &mut Context<Self>) {
        let Some(recording) = self.voice.recording.as_ref() else { return };
        let changed = recording.changes();
        let generation = self.voice.generation;
        let tab = self.active_tab;
        cx.spawn(async move |this, cx| {
            // Consume an already available level immediately. Don't lose the
            // first meter update to two out-of-phase 50 ms timers.
            for poll in 0.. {
                if !this
                    .update(cx, |this, cx| this.poll_live_voice(generation, tab, cx))
                    .unwrap_or(false)
                {
                    break;
                }
                let interval = if poll < 4 { 16 } else { 50 };
                // Keep the meter cadence even during silence, but don't leave
                // words or a terminal error waiting behind the next tick.
                let meter = cx.background_executor().timer(Duration::from_millis(interval));
                futures::future::select(std::pin::pin!(changed.notified()), meter).await;
            }
        })
        .detach();
    }

    /// Start while the finger is still held, not after release.
    pub(super) fn start_overscroll_voice(&mut self, cx: &mut Context<Self>) {
        // Pulled back out before the microphone was ready: keep that capture.
        if self.voice.starting && self.voice.stop_requested {
            self.voice.stop_requested = false;
            cx.notify();
            return;
        }
        if cfg!(any(
            target_os = "ios",
            target_os = "android",
            target_os = "linux"
        )) && self.scene_allows_voice()
        {
            self.begin_voice(true, cx);
        }
    }

    pub(super) fn scene_allows_voice(&self) -> bool {
        self.screen == Screen::Chat
            && self.attach.viewer.is_none()
            && !self.offline
            && self.account.is_some()
            && !self.attaching_media()
            && !self.voice.busy
            && self.voice.recording.is_none()
            && !self.voice.starting
            && !self.drawer_open
            && !self.map.visible()
            && !self.git_info.open
            && !self.model_picker
            && !self.dir_picker
            && self.tab_menu.is_none()
    }

    fn finish_dictation(
        &mut self,
        generation: u64,
        tab: u64,
        result: Result<String, String>,
        cx: &mut Context<Self>,
    ) {
        if self.voice.generation != generation || self.active_tab != tab {
            return;
        }
        // Cancel and Send occupy the same slot. A finger already on Cancel
        // must not send the restored words (or even just photos) on lift.
        self.feel.recalled_at = Some(std::time::Instant::now());
        self.feel_voice_motion_changed();
        self.voice.busy = false;
        self.voice.starting = false;
        self.voice.stop_requested = false;
        self.voice.began = None;
        let auto_send = std::mem::take(&mut self.voice.auto_send);
        self.voice.cancel = None;
        let had_live_draft = self.voice.live.original.is_some();
        let owned_preview = self.restore_voice_draft(cx);
        let live = std::mem::take(&mut self.voice.live);
        let partial = live.transcript;
        let had_preview = owned_preview && !partial.trim().is_empty();
        match result {
            Ok(text) if !text.trim().is_empty() => {
                if auto_send {
                    match self.send_voice_text(&text, &live.prompt, cx) {
                        Ok(()) => {
                            cx.notify();
                            return;
                        }
                        Err(reason) => self.voice.error = Some(reason.into()),
                    }
                }
                if had_live_draft && !owned_preview {
                    self.voice.error = Some(
                        "Your edited voice draft was kept. Review it before sending.".into(),
                    );
                } else {
                    let draft =
                        jcode_mobile_core::voice::append(self.composer.read(cx).text(), &text);
                    self.composer
                        .update(cx, |input, cx| input.set_text(draft, cx));
                }
            }
            result => {
                if had_preview {
                    let draft =
                        jcode_mobile_core::voice::append(self.composer.read(cx).text(), &partial);
                    self.composer
                        .update(cx, |input, cx| input.set_text(draft, cx));
                }
                self.voice.error = Some(match result {
                    Err(error) if had_preview => format!("{error} Live voice draft kept. Review before sending."),
                    Err(error) => error,
                    _ if had_preview => "Final transcription was empty. Live voice draft kept. Review before sending.".into(),
                    _ => "No speech detected. Nothing was sent.".into(),
                });
            }
        }
        cx.notify();
    }

    // A refused handoff isn't evidence that the network changed. In particular
    // a full outbox or a pending transfer must never trigger a cloud resend.
    fn unsent_voice_status(&self) -> &'static str {
        if self.is_local_chat() {
            if self.local_delivery_uncertain(&self.session) {
                "Voice kept in draft. Check the previous delivery first."
            } else if self.native_status_for(&self.session).is_some() {
                "Serverless send paused. Voice kept in draft."
            } else if self
                .session
                .session_id
                .as_deref()
                .is_some_and(|id| self.local_transfer_in_flight(id))
            {
                "Session moving to Cloud. Voice kept in draft."
            } else if self.local_chat_cloud_failover(&self.session) {
                "Voice kept in draft, not sent to Cloud."
            } else if matches!(self.session.phase, ConnectionPhase::Provisioning { .. }) {
                "Checking session. Voice kept in draft."
            } else if !self.local_chat_ready(&self.session) {
                "Computer outbox unavailable. Voice kept in draft."
            } else {
                "Voice kept in draft, not sent."
            }
        } else if self.session.phase == ConnectionPhase::Sleeping {
            "Workspace asleep. Voice kept in draft. Tap send to resume."
        } else {
            "Cloud not ready. Voice kept in draft."
        }
    }

    /// Use the captured media, never the current composer contents. Removing
    /// media revokes this handoff rather than silently sending just the text.
    fn send_voice_text(
        &mut self,
        text: &str,
        prompt: &VoicePrompt,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        let text = text.trim();
        if prompt.session_id != self.session.session_id || prompt.local != self.is_local_chat() {
            return Err("Session changed. Review voice draft before sending.");
        }
        if prompt.changed || prompt.images.iter().any(|image| {
            !self.attach.pending.iter().any(|item| item.id == image.id)
        }) {
            return Err("Attachments changed. Review voice draft before sending.");
        }
        if self.phone_offline() {
            return Err("Phone offline. Voice kept in draft.");
        }
        if prompt.phone_path_epoch != self.phone_path_epoch {
            return Err("Connection changed. Review your voice draft before sending.");
        }
        if text.is_empty() || self.session.session_id.is_none() {
            return Err(self.unsent_voice_status());
        }
        if prompt.local {
            if !prompt.images.is_empty() && self.native_status_for(&self.session).is_some() {
                return Err("Serverless is text only. Voice and attachments kept in draft.");
            }
            if !self.send_local_voice(text, &prompt.images, cx) {
                return Err(self.unsent_voice_status());
            }
        } else {
            if self.session.phase != ConnectionPhase::Connected
                || (!self.offline && self.connection.is_none())
            {
                return Err(self.unsent_voice_status());
            }
            for image in &prompt.images {
                image.validate_attachment()?;
            }
            self.send_prompt(text.to_owned(), prompt.images.clone());
            self.follow = true;
            self.feel_sent();
        }
        // The final caption and activity can be taller than the pending card.
        if !prompt.images.is_empty() {
            self.stream_motion.reset();
        }
        // The outbox (including any later review) or Cloud now owns the media.
        self.attach.pending.retain(|image| !prompt.contains(image.id));
        Ok(())
    }

    /// Reserve this pull's place and free the gesture for the next one.
    fn stage_voice_segment(&mut self, recording: &Recording, cx: &mut Context<Self>) -> (u64, bool) {
        self.feel_voice_motion_changed();
        let owned = self.restore_voice_draft(cx);
        let live = std::mem::take(&mut self.voice.live);
        // The photo leaves the tray in this frame. As on Send, reveal its
        // replacement immediately instead of easing it in like streamed text.
        if !live.prompt.images.is_empty() {
            self.stream_motion.reset();
            self.follow = true;
        }
        let id = self.voice.next_segment;
        self.voice.next_segment = id.wrapping_add(1);
        self.voice.segments.push_back(Segment {
            id,
            tab: self.active_tab,
            prompt: live.prompt,
            partial: if owned { live.transcript } else { String::new() },
            draft_only: live.draft_only || recording.draft_only(),
            cancel: recording.cancel_handle(),
            result: None,
        });
        // Invalidate live polling and the capture timeout of this recording.
        self.voice.generation = self.voice.generation.wrapping_add(1);
        self.voice.cancel = None;
        self.voice.busy = false;
        self.voice.starting = false;
        self.voice.auto_send = false;
        self.voice.stop_requested = false;
        self.voice.began = None;
        (id, owned)
    }

    fn queue_voice_segment(&mut self, recording: Recording, cx: &mut Context<Self>) {
        let release = crate::perf::span("voice.release_to_result");
        let (id, owned) = self.stage_voice_segment(&recording, cx);
        let gate = (!NATIVE_MIC_HANDOFF).then(MicGate::default);
        self.voice.mic_gate = gate.clone();
        let task = cx.background_spawn(async move { recording.stop(gate) });
        cx.spawn(async move |this, cx| {
            let Completion { result, review } = task.await;
            drop(release);
            let _ = this.update(cx, |this, cx| {
                this.voice_segment_done(id, result, review.filter(|_| owned), cx)
            });
        })
        .detach();
        cx.notify();
    }

    /// Deliver finished segments strictly in the order they were spoken.
    fn voice_segment_done(
        &mut self,
        id: u64,
        result: Result<String, String>,
        review: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(segment) = self.voice.segments.iter_mut().find(|s| s.id == id) else {
            return;
        };
        if let Some(text) = review {
            segment.partial = text;
        }
        segment.result = Some(result);
        while self
            .voice
            .segments
            .front()
            .is_some_and(|s| s.result.is_some())
        {
            let Some(segment) = self.voice.segments.pop_front() else {
                break;
            };
            if segment.tab == self.active_tab {
                self.deliver_voice_segment(segment, cx);
            }
        }
        if !self.voice.sending() {
            self.feel.recalled_at = Some(std::time::Instant::now());
        }
        self.feel_voice_motion_changed();
        self.restore_recalled_prompt(cx);
        cx.notify();
    }

    fn recover_voice_segment(&mut self, text: &str, cx: &mut Context<Self>) {
        let live = &mut self.voice.live;
        let current = self.composer.read(cx).text();
        let draft = if live.owns(current) {
            // Insert the earlier words *under* the next preview. Revising or
            // cancelling that preview must leave these words in the draft.
            live.base = jcode_mobile_core::voice::append(&live.base, text);
            live.original = Some(crate::text_input::InputDraft::from_text(live.base.clone()));
            let shown = live.compose();
            live.shown = Some(shown.clone());
            shown
        } else {
            jcode_mobile_core::voice::append(current, text)
        };
        self.composer.update(cx, |input, cx| input.set_text(draft, cx));
    }

    /// Called after dropping this reservation, never a sibling's. Preserve
    /// the original order when the media still fits, otherwise return the
    /// whole message separately. Never consume a picker's promised room.
    fn defer_voice_media(&mut self, prompt: &VoicePrompt, text: &str) -> bool {
        if prompt.images.is_empty() { return false; }
        let visible = self.unreserved_attachments();
        // Keep distinct clips with their own captions, even when both fit.
        // Photos from several cancelled pulls still return in capture order.
        let separate = visible.len() > prompt.images.len()
            && (visible.iter().any(SessionImage::is_video)
                || attachments::validate_draft_media(&visible, self.is_local_chat(), self.large_videos(self.active_tab)).is_err());
        if !self.attaching_media() && !separate { return false; }
        if !self.session.defer_voice_draft(text.to_owned(), prompt.images.clone()) { return false; }
        self.attach.pending.retain(|image| !prompt.contains(image.id));
        true
    }

    fn deliver_voice_segment(&mut self, segment: Segment, cx: &mut Context<Self>) {
        match segment.result {
            Some(Ok(text)) if !text.trim().is_empty() => {
                if let Err(reason) = self.send_voice_text(&text, &segment.prompt, cx) {
                    if !self.defer_voice_media(&segment.prompt, text.trim()) {
                        self.recover_voice_segment(text.trim(), cx);
                    }
                    self.voice.error = Some(reason.into());
                }
            }
            result => {
                let kept = !segment.partial.trim().is_empty();
                if !self.defer_voice_media(&segment.prompt, &segment.partial) && kept {
                    self.recover_voice_segment(&segment.partial, cx);
                }
                self.voice.error = Some(match result {
                    Some(Err(error)) if kept => format!("{error} Live voice draft kept. Review before sending."),
                    Some(Err(error)) => error,
                    _ if kept => "Final transcription was empty. Live voice draft kept. Review before sending.".into(),
                    _ => "No speech detected. Nothing was sent.".into(),
                });
            }
        }
    }

    /// A change of mind on this pull must not revoke earlier finished messages.
    pub(super) fn discard_voice_capture(&mut self, cx: &mut Context<Self>) {
        self.voice.preparation = None;
        if let Some(cancel) = self.voice.cancel.take() {
            cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        self.voice.recording = None; // Signals the microphone before editing the draft.
        self.restore_voice_draft(cx);
        self.voice.live = LiveDictation::default();
        self.voice.generation = self.voice.generation.wrapping_add(1);
        self.voice.busy = false;
        self.voice.starting = false;
        self.voice.auto_send = false;
        self.voice.stop_requested = false;
        self.voice.began = None;
        self.voice.error = None;
    }

    pub(super) fn cancel_voice(&mut self, cx: &mut Context<Self>) {
        while let Some(segment) = self.voice.segments.pop_front() {
            segment
                .cancel
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.defer_voice_media(&segment.prompt, "");
        }
        self.discard_voice_capture(cx);
        self.feel.voice_gesture.reset();
        self.feel.voice_wheel_at = None;
        self.feel.voice_pan_ended = true;
    }

    /// User cancellation clears capture immediately while the mic returns gently.
    /// Navigation continues to use cancel_voice, which discards the whole surface.
    pub(super) fn cancel_voice_animated(&mut self, cx: &mut Context<Self>) {
        let mut gesture = std::mem::take(&mut self.feel.voice_gesture);
        self.cancel_voice(cx);
        gesture.dismiss();
        self.feel.voice_gesture = gesture;
        self.feel_voice_motion_changed();
    }

    /// A release during permission/startup is remembered and handled exactly once.
    pub(super) fn finish_overscroll_voice(&mut self, cx: &mut Context<Self>) {
        self.feel_voice_motion_changed();
        if self.voice.starting {
            self.voice.stop_requested = true;
        } else if self.voice.recording.is_some() {
            self.transcribe_voice(cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_voice(&mut self, cx: &mut Context<Self>) {
        if self.offline || self.voice.busy {
            return;
        }
        if self.voice.recording.is_some() {
            self.feel.voice_gesture.dismiss();
            self.feel.voice_wheel_at = None;
            self.transcribe_voice(cx);
        } else {
            self.begin_voice(false, cx);
        }
    }

    fn transcribe_voice(&mut self, cx: &mut Context<Self>) {
        if self.account.is_none() {
            self.cancel_voice(cx);
            cx.notify();
            return;
        }
        let Some(recording) = self.voice.recording.take() else {
            return;
        };
        // Stop iOS capture in this turn, before draft restoration, layout or
        // waiting for a background task. Only a successful join commits audio.
        recording.request_stop();
        if self.voice.auto_send {
            self.queue_voice_segment(recording, cx);
            return;
        }
        self.feel_voice_motion_changed();
        self.voice.busy = true;
        self.voice.starting = false;
        self.voice.stop_requested = false;
        let generation = self.voice.generation;
        let tab = self.active_tab;
        let release = crate::perf::span("voice.release_to_result");
        let task = cx.background_spawn(async move { recording.stop(None) });
        cx.spawn(async move |this, cx| {
            let Completion { result, review } = task.await;
            drop(release);
            let _ = this.update(cx, |this, cx| {
                if this.voice.generation == generation && this.active_tab == tab
                    && let Some(text) = review
                {
                    this.voice.live.transcript = text;
                }
                this.finish_dictation(generation, tab, result, cx)
            });
        })
        .detach();
        cx.notify();
    }

    fn voice_started(
        &mut self,
        generation: u64,
        tab: u64,
        result: Result<Recording, String>,
        cx: &mut Context<Self>,
    ) {
        if self.voice.generation != generation || self.active_tab != tab {
            return;
        }
        self.feel_voice_motion_changed();
        self.voice.busy = false;
        self.voice.starting = false;
        match result {
            Ok(recording) => {
                if let Some(start) = self.voice.began {
                    crate::perf::record("voice.start_to_ui", start.elapsed());
                }
                #[cfg(any(target_os = "ios", all(test, target_os = "linux")))]
                {
                    self.voice.last_mic = recording.startup().map(settings::LastMic::new);
                }
                self.voice.cancel = Some(recording.cancel_handle());
                self.voice.recording = Some(recording);
                if self.voice.stop_requested {
                    self.transcribe_voice(cx);
                } else {
                    self.start_live_voice(cx);
                }
            }
            Err(error) => {
                self.feel.recalled_at = Some(std::time::Instant::now());
                self.voice.cancel = None;
                self.voice.error = Some(error);
                self.voice.live = LiveDictation::default();
                self.voice.auto_send = false;
                self.voice.began = None;
                self.voice.stop_requested = false;
                // Keep the gesture consumed through release, so failure cannot
                // turn the rest of this drag into a second recording.
                if self.feel.voice_wheel_at.is_some() {
                    self.feel.voice_gesture.abort();
                } else {
                    self.feel.voice_gesture.dismiss();
                }
            }
        }
        cx.notify();
    }

    /// Snapshot before the async permission/microphone start. Tap dictation
    /// edits the text only and never takes ownership of draft attachments.
    pub(super) fn prepare_voice_draft(&mut self, auto_send: bool, cx: &Context<Self>) {
        self.voice.auto_send = auto_send;
        self.voice.live = LiveDictation {
            original: Some(self.composer.read(cx).save_draft()),
            base: self.composer.read(cx).text().to_string(),
            shown: Some(self.composer.read(cx).text().to_string()),
            ..LiveDictation::default()
        };
        if auto_send {
            self.voice.live.prompt = VoicePrompt {
                session_id: self.session.session_id.clone(),
                phone_path_epoch: self.phone_path_epoch,
                local: self.is_local_chat(),
                images: self.unreserved_attachments(),
                changed: false,
            };
        }
    }

    pub(super) fn dictation_mic(&self) -> crate::voice_capture::Mic {
        if self.prefs.disable_bluetooth_mic {
            crate::voice_capture::Mic::PhoneOrWired
        } else {
            crate::voice_capture::Mic::Automatic
        }
    }

    fn begin_voice(&mut self, auto_send: bool, cx: &mut Context<Self>) {
        // Bound how much media a stream of failed pulls can retain outside
        // the tray. A full recovery queue never blocks picking or typing.
        if auto_send && self.attach.pending.len() + self.session.recalled_attachment_count()
            > 2 * attachments::MAX_ATTACHMENTS && !self.unreserved_attachments().is_empty()
        {
            self.toast("Finish earlier messages before sending more attachments by voice.");
            cx.notify();
            return;
        }
        let Some(account) = self.account.clone() else {
            self.voice.error = Some("Sign in to use voice transcription.".into());
            cx.notify();
            return;
        };
        self.voice.error = None;
        self.voice.busy = true;
        self.voice.starting = true;
        self.voice.stop_requested = false;
        self.voice.began = Some(std::time::Instant::now());
        self.voice.generation = self.voice.generation.wrapping_add(1);
        let generation = self.voice.generation;
        let tab = self.active_tab;
        let gate = self.voice.mic_gate.clone();
        let preparation = self.voice.preparation.take().unwrap_or_else(|| {
            crate::voice_capture::Preparation::unprepared(self.dictation_mic())
        });
        // Cancellation must reach the worker even while waiting for the
        // previous segment or a first-use permission prompt.
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.voice.cancel = Some(cancel.clone());
        // The iOS recorder lives on its own thread and wakes this task directly.
        let task = dispatch_start(cx, NATIVE_MIC_HANDOFF, gate, move || {
            Recording::start(account, preparation, cancel)
        });
        // Still in this same input event, before any callback can change the draft.
        self.prepare_voice_draft(auto_send, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.voice_started(generation, tab, result, cx)
            });
            // Bound capture even when the user never taps stop.
            cx.background_executor()
                .timer(Duration::from_secs(5 * 60))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.voice.generation == generation
                    && this.active_tab == tab
                    && this.voice.recording.is_some()
                {
                    this.feel.voice_gesture.dismiss();
                    this.transcribe_voice(cx);
                }
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
#[path = "voice_live_tests.rs"]
mod live_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn voice_release_signals_stop_before_the_segment_finalizer(cx: &mut TestAppContext) {
        use std::sync::atomic::Ordering::Acquire;

        cx.update(init);
        let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
        for release_during_startup in [false, true] {
            let gate = view.update(cx, |app, cx| {
                app.prepare_voice_draft(true, cx);
                app.voice.starting = true;
                app.voice.busy = true;
                let recording = Recording::test_delayed(Duration::ZERO, Ok("first".into()));
                let stopped = recording.test_stop_requested.clone();
                let cancelled = recording.cancel_handle();
                if release_during_startup {
                    app.finish_overscroll_voice(cx);
                    assert!(app.voice.stop_requested);
                }
                app.voice_started(app.voice.generation, app.active_tab, Ok(recording), cx);
                if !release_during_startup {
                    assert!(!stopped.load(Acquire));
                    app.finish_overscroll_voice(cx);
                }
                // A new pull is possible now, before any executor tick.
                assert!(app.voice.sending() && !app.voice.busy && app.voice.recording.is_none());
                assert!(stopped.load(Acquire) && !cancelled.load(Acquire));
                let gate = app.voice.mic_gate.clone();
                assert_eq!(gate.is_some(), !cfg!(target_os = "ios"));
                if let Some(gate) = &gate {
                    assert!(!gate.wait(Duration::ZERO));
                }
                app.cancel_voice(cx);
                assert!(cancelled.load(Acquire));
                gate
            });
            cx.run_until_parked();
            if let Some(gate) = gate {
                assert!(gate.wait(Duration::ZERO), "cancelled finalizer stranded the mic");
            }
            view.read_with(cx, |app, _| {
                assert!(!app.voice.sending() && app.session.transcript.is_empty());
            });
        }
    }

    #[gpui::test]
    fn voice_start_dispatches_in_the_gesture_turn_only_for_native_handoff(cx: &mut TestAppContext) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
        for (native_handoff, previous) in [
            (true, None),
            (true, Some(true)),
            (true, Some(false)),
            (false, None),
            (false, Some(true)),
            (false, Some(false)),
        ] {
            let gate = previous.map(|open| {
                let gate = MicGate::default();
                if open { gate.open(); }
                gate
            });
            let (start, started) = std::sync::mpsc::channel();
            let (ready, native) = futures::channel::oneshot::channel();
            let task = view.update(cx, |_, cx| {
                dispatch_start(cx, native_handoff, gate.clone(), move || {
                    start.send(()).unwrap();
                    async move { native.await.unwrap() }
                })
            });
            assert_eq!(
                started.try_recv().is_ok(), native_handoff,
                "before any executor tick, gate: {previous:?}"
            );
            // The native worker must start and report readiness without a finalizer tick.
            if !native_handoff && let Some(gate) = &gate { gate.open(); }
            view.update(cx, |app, cx| {
                app.voice.starting = true;
                app.voice.busy = true;
                let (generation, tab) = (app.voice.generation, app.active_tab);
                cx.spawn(async move |this, cx| {
                    let result = task.await;
                    this.update(cx, |app, cx| app.voice_started(generation, tab, result, cx)).unwrap();
                }).detach();
            });
            cx.run_until_parked();
            if !native_handoff { started.try_recv().unwrap(); }
            view.read_with(cx, |app, _| assert!(app.voice.starting && app.voice.recording.is_none()));
            assert!(ready.send(Ok(Recording::test_delayed(Duration::ZERO, Ok(String::new())))).is_ok());
            cx.run_until_parked(); // No polling timer or simulated clock advance.
            if native_handoff && let Some(gate) = gate {
                assert_eq!(Some(gate.wait(Duration::ZERO)), previous, "gate changed during START");
            }
            view.update(cx, |app, cx| {
                assert!(!app.voice.starting && app.voice.recording.is_some());
                app.cancel_voice(cx);
            });
        }
    }

    #[gpui::test]
    fn queued_phone_cards_move_from_speech_to_cloud_without_duplicates(cx: &mut TestAppContext) {
        use crate::app::navigation_coverage::{draw, mount};
        let (view, cx) = mount(cx);
        let photo = SessionImage::new("image/jpeg", vec![42]);
        view.update(cx, |app, cx| {
            app.session.session_id = Some("mock-voice-queue".into());
            app.session.phase = ConnectionPhase::Connected;
            app.session.is_processing = true;
            app.composer.update(cx, |input, cx| input.set_text("Unrelated draft", cx));
            app.paste_photo(photo.clone(), cx);
            for id in 0..2 {
                app.prepare_voice_draft(true, cx);
                let prompt = std::mem::take(&mut app.voice.live.prompt);
                app.voice.segments.push_back(Segment {
                    id, tab: app.active_tab, prompt,
                    draft_only: false,
                    partial: format!("spoken {id}"),
                    cancel: Default::default(), result: None,
                });
            }
            app.voice.auto_send = false;
            app.send_draft(cx);
            assert!(app.session.transcript.is_empty());
            app.voice_segment_done(1, Ok("Second".into()), None, cx);
        });
        draw(cx);
        assert!(cx.debug_bounds("voice-queued-0").is_some());
        assert!(cx.debug_bounds("voice-queued-1").is_some());
        assert!(cx.debug_bounds("voice-photos-0").is_some());
        assert!(cx.debug_bounds("voice-photos-1").is_none());
        assert!(cx.debug_bounds("attachment-0").is_none());
        assert!(cx.debug_bounds("queue-number-1").is_some());
        assert!(cx.debug_bounds("queue-number-2").is_some());
        view.update(cx, |app, cx| {
            app.voice_segment_done(0, Ok("<transcription>First</transcription>".into()), None, cx);
        });
        draw(cx);
        assert!(cx.debug_bounds("voice-queued-0").is_none());
        assert!(cx.debug_bounds("voice-queued-1").is_none());
        assert!(cx.debug_bounds("voice-photos-0").is_none());
        view.read_with(cx, |app, cx| {
            assert_eq!(app.composer.read(cx).text(), "Unrelated draft");
            assert_eq!(app.session.transcript.len(), 2);
            assert!(app.session.transcript.iter().all(|e| e.is_queued));
            assert_eq!(app.session.images_for(app.session.transcript[0].id), [photo]);
            assert!(app.session.images_for(app.session.transcript[1].id).is_empty());
            assert!(app.attach.pending.is_empty());
        });
        assert!(cx.debug_bounds("cloud-queued-1").is_some());
        assert!(cx.debug_bounds("cloud-queued-2").is_some());
        assert!(cx.debug_bounds("queue-number-1").is_some());
        assert!(cx.debug_bounds("queue-number-2").is_some());
        assert!(cx.debug_bounds("queue-number-3").is_none());
    }

    #[gpui::test]
    fn swipe_queued_voice_preserves_each_photo_through_success_failure_or_cancel(cx: &mut TestAppContext) {
        use crate::app::{navigation_coverage::{draw, mount, tap}, queue_swipe::tests::swipe};
        for outcome in ["success", "failure", "cancel"] {
            let (view, cx) = mount(cx);
            let photos = [1, 2].map(|tag| SessionImage::new("image/jpeg", vec![tag]));
            view.update(cx, |app, cx| {
                app.session.session_id = Some("voice-recall".into());
                app.session.phase = ConnectionPhase::Connected;
                app.session.is_processing = true;
                for (id, photo) in photos.iter().enumerate() {
                    app.paste_photo(photo.clone(), cx);
                    app.prepare_voice_draft(true, cx);
                    let prompt = std::mem::take(&mut app.voice.live.prompt);
                    assert_eq!(prompt.images, std::slice::from_ref(photo));
                    app.voice.segments.push_back(Segment {
                        id: id as u64, tab: app.active_tab, prompt,
                        draft_only: false,
                        partial: format!("partial {id}"), cancel: Default::default(), result: None,
                    });
                }
                app.voice.auto_send = false;
                app.voice_segment_done(1, Ok("Second dictation".into()), None, cx);
            });
            // These seeded segments skip the real pull. Let the first frame
            // set the mic's processing target, then settle it before locating
            // the caption so a slow frame can't move it out from under touch.
            draw(cx);
            view.update(cx, |app, _| {
                app.feel.voice_gesture.snap_to_target();
                assert_eq!(app.feel.voice_gesture.pull, crate::voice_visual::PROCESSING_REST);
            });
            swipe(cx, "queue-body-2");
            view.update(cx, |app, cx| {
                assert!(app.session.has_recalled_prompt() && app.unreserved_attachments().is_empty());
                assert_eq!(app.attach.pending, photos[..1]);
                assert_eq!(app.voice.segments.len(), 1);
                assert_eq!(app.voice.segments[0].id, 0);
                // A duplicate callback must not revive the withdrawn segment.
                app.voice_segment_done(1, Ok("late duplicate".into()), None, cx);
                match outcome {
                    "success" => app.voice_segment_done(0, Ok("First".into()), None, cx),
                    "failure" => app.voice_segment_done(0, Err("No connection".into()), None, cx),
                    _ => app.cancel_voice_animated(cx),
                }
            });
            draw(cx);
            if outcome != "success" {
                view.update(cx, |app, cx| {
                    // The mic is now retreating. Settle it before tapping.
                    app.feel.voice_gesture.snap_to_target();
                    assert!(app.session.pending_interrupts.is_empty());
                    assert_eq!(app.attach.pending, photos[..1]);
                    assert_eq!(app.composer.read(cx).text(), if outcome == "failure" { "partial 0" } else { "" });
                    assert!(app.session.has_recalled_prompt());
                    app.composer.update(cx, |input, cx| input.set_text("", cx));
                });
                tap(cx, "attachment-0");
                tap(cx, "restore-queued-message");
            } else {
                view.read_with(cx, |app, _| {
                    assert_eq!(app.session.pending_interrupts, ["First"]);
                    assert_eq!(app.session.images_for(app.session.transcript[0].id), &photos[..1]);
                });
            }
            view.read_with(cx, |app, cx| {
                assert_eq!(app.composer.read(cx).text(), "Second dictation");
                assert_eq!(app.attach.pending, photos[1..]);
                assert!(!app.voice.sending() && !app.session.has_recalled_prompt());
            });
        }
    }

    #[gpui::test]
    fn mocked_startup_failure_release_and_retry_states(cx: &mut TestAppContext) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
        view.update(cx, |app, cx| {
            // Mock startup only. Recording::start/stop and transcription are never called.
            let photo = SessionImage::new("image/jpeg", vec![1]);
            app.paste_photo(photo.clone(), cx);
            app.prepare_voice_draft(true, cx);
            app.voice.starting = true;
            app.voice.busy = true;
            app.voice.began = Some(std::time::Instant::now());
            assert_eq!(app.voice.status().as_deref(), Some("Preparing microphone…"));
            app.finish_overscroll_voice(cx);
            assert_eq!(
                app.voice.status().as_deref(),
                Some("Finishing microphone startup…")
            );
            app.voice_started(
                app.voice.generation,
                app.active_tab,
                Err("permission denied fixture".into()),
                cx,
            );
            assert!(app.voice.has_error());
            assert!(!app.voice.starting && !app.voice.busy);
            assert!(!app.voice.auto_send && !app.voice.stop_requested);
            assert!(app.voice.began.is_none() && app.voice.recording.is_none());
            assert_eq!(app.unreserved_attachments(), [photo]);
            app.cancel_voice(cx);
            assert!(app.voice.status().is_none());
            // Stop without a recording is a no-op, not a network transcription.
            app.transcribe_voice(cx);
            assert!(!app.voice.busy);
            app.account = None;
            app.voice.busy = true;
            app.transcribe_voice(cx);
            assert!(!app.voice.busy && !app.voice.has_error());
        });
    }

    #[gpui::test]
    fn mocked_callbacks_after_tab_roundtrip_and_signout_are_stale(cx: &mut TestAppContext) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
        view.update(cx, |app, cx| {
            let tab = app.active_tab;
            let generation = app.voice.generation;
            app.voice.starting = true;
            app.voice.busy = true;
            app.new_tab(cx);
            app.focus_tab(tab, cx);
            app.composer
                .update(cx, |input, cx| input.set_text("retained draft", cx));
            app.voice_started(generation, tab, Err("stale startup".into()), cx);
            app.finish_dictation(generation, tab, Ok("stale transcript".into()), cx);
            assert_eq!(app.composer.read(cx).text(), "retained draft");
            assert!(!app.voice.has_error() && !app.voice.busy);
            let generation = app.voice.generation;
            app.voice.busy = true;
            app.voice.auto_send = true;
            app.sign_out(cx);
            app.finish_dictation(generation, tab, Ok("after logout".into()), cx);
            app.voice_started(generation, tab, Err("after logout".into()), cx);
            assert!(app.composer.read(cx).text().is_empty());
            assert!(app.session.transcript.is_empty());
            assert!(!app.voice.has_error() && !app.voice.busy);
        });
    }

    #[gpui::test]
    fn voice_results_preserve_typing_and_never_send(cx: &mut TestAppContext) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            MobileApp::new_offline(
                SafeArea {
                    top: 47.,
                    bottom: 34.,
                },
                window,
                cx,
            )
        });
        view.update(cx, |app, cx| {
            app.composer
                .update(cx, |input, cx| input.set_text("Typed meanwhile", cx));
            app.voice.busy = true;
            app.finish_dictation(
                app.voice.generation,
                app.active_tab,
                Ok("spoken text".into()),
                cx,
            );
            assert_eq!(app.composer.read(cx).text(), "Typed meanwhile spoken text");
            assert!(app.session.transcript.is_empty());
            assert!(!app.voice.busy);
            app.finish_dictation(
                app.voice.generation,
                app.active_tab,
                Err("No speech".into()),
                cx,
            );
            assert_eq!(app.composer.read(cx).text(), "Typed meanwhile spoken text");
            assert_eq!(app.voice.error.as_deref(), Some("No speech"));
        });
    }

    #[gpui::test]
    fn canceled_and_wrong_tab_results_are_discarded(cx: &mut TestAppContext) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            MobileApp::new_offline(
                SafeArea {
                    top: 47.,
                    bottom: 34.,
                },
                window,
                cx,
            )
        });
        view.update(cx, |app, cx| {
            let generation = app.voice.generation;
            app.cancel_voice(cx);
            app.finish_dictation(generation, app.active_tab, Ok("stale".into()), cx);
            app.finish_dictation(
                app.voice.generation,
                app.active_tab + 1,
                Ok("wrong tab".into()),
                cx,
            );
            app.toggle_voice(cx);
            assert!(app.composer.read(cx).text().is_empty());
            assert!(!app.voice.busy);
            assert!(app.voice.recording.is_none());
        });
    }

    #[gpui::test]
    fn quick_voice_send_preserves_unrelated_draft_and_queues_while_processing(
        cx: &mut TestAppContext,
    ) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            MobileApp::new_offline(
                SafeArea {
                    top: 47.,
                    bottom: 34.,
                },
                window,
                cx,
            )
        });
        view.update(cx, |app, cx| {
            app.session.phase = ConnectionPhase::Connected;
            app.session.session_id = Some("voice-fixture".into());
            let photo = SessionImage::new("image/jpeg", vec![1]);
            app.paste_photo(photo.clone(), cx);
            app.composer
                .update(cx, |input, cx| input.set_text("Do not send this draft", cx));
            app.prepare_voice_draft(true, cx);
            app.finish_dictation(
                app.voice.generation,
                app.active_tab,
                Ok("  quick voice  ".into()),
                cx,
            );
            let first = app.session.transcript.last().unwrap();
            assert_eq!(first.text, "quick voice");
            assert_eq!(app.session.images_for(first.id), [photo]);
            assert!(app.attach.pending.is_empty());
            let next = SessionImage::new("image/png", vec![2]);
            app.paste_photo(next.clone(), cx);
            assert_eq!(app.composer.read(cx).text(), "Do not send this draft");
            app.prepare_voice_draft(true, cx);
            app.finish_dictation(
                app.voice.generation,
                app.active_tab,
                Ok("follow up".into()),
                cx,
            );
            let queued = app.session.transcript.last().unwrap();
            assert!(queued.is_queued);
            assert_eq!(app.session.images_for(queued.id), [next]);
            assert!(app.attach.pending.is_empty());
            assert_eq!(app.composer.read(cx).text(), "Do not send this draft");
        });
    }

    #[gpui::test]
    fn release_during_startup_and_cancellation_do_not_restart_or_send(cx: &mut TestAppContext) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            MobileApp::new_offline(
                SafeArea {
                    top: 47.,
                    bottom: 34.,
                },
                window,
                cx,
            )
        });
        view.update(cx, |app, cx| {
            app.voice.starting = true;
            app.voice.busy = true;
            app.voice.auto_send = true;
            app.finish_overscroll_voice(cx);
            assert!(app.voice.stop_requested);
            let generation = app.voice.generation;
            app.cancel_voice(cx);
            app.voice_started(
                generation,
                app.active_tab,
                Err("late permission failure".into()),
                cx,
            );
            assert!(!app.voice.busy && !app.voice.auto_send);
            assert!(app.voice.error.is_none());
            assert!(app.session.transcript.is_empty());
        });
    }

    #[gpui::test]
    fn disconnected_or_empty_quick_result_never_sends(cx: &mut TestAppContext) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            MobileApp::new_offline(
                SafeArea {
                    top: 47.,
                    bottom: 34.,
                },
                window,
                cx,
            )
        });
        view.update(cx, |app, cx| {
            let photo = SessionImage::new("image/jpeg", vec![1]);
            app.paste_photo(photo.clone(), cx);
            app.prepare_voice_draft(true, cx);
            app.finish_dictation(
                app.voice.generation,
                app.active_tab,
                Ok("saved voice".into()),
                cx,
            );
            assert_eq!(app.composer.read(cx).text(), "saved voice");
            assert!(app.session.transcript.is_empty());
            assert_eq!(app.unreserved_attachments(), [photo.clone()]);
            app.session.session_id = Some("voice-no-speech".into());
            app.session.phase = ConnectionPhase::Connected;
            app.prepare_voice_draft(true, cx);
            app.finish_dictation(app.voice.generation, app.active_tab, Ok("  ".into()), cx);
            assert!(app.session.transcript.is_empty());
            assert_eq!(app.unreserved_attachments(), [photo]);
            assert_eq!(app.composer.read(cx).text(), "saved voice");
        });
    }
}
