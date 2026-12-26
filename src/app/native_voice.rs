//! A released pull is an explicit send, not an edit to the typed draft. The
//! gateway only accepts one turn at a time, so keep later pulls on this tab
//! until the exact turn they follow commits. Never retry a submitted prompt.
use super::*;
use delivery::Message;

impl NativeChat {
    pub(in super::super) fn voice_progress(&self) -> Option<(&'static str, &Message)> {
        let message = self.voice_post.as_ref()?;
        let label = match self.delivery.as_ref()? {
            Delivery::Accepted(_) => "Sent",
            Delivery::Uncertain(_) => "Checking delivery",
            _ => "Sending",
        };
        Some((label, message))
    }

    // Only unposted messages can go back to review. Even losing the path
    // during a POST cannot make its text eligible for a second submission.
    pub(in super::super) fn hold_voice(&mut self) {
        if matches!(self.delivery, None | Some(Delivery::Preparing)) {
            self.voice_review.extend(self.voice_post.take());
        }
        self.voice_review.append(&mut self.voice_queue);
    }

    pub(super) fn voice_follows(&self, next: &Snapshot) -> bool {
        let Some(previous) = self.snapshot.as_ref() else { return false };
        if previous.session_id != next.session_id || previous.tenant_id != next.tenant_id
            || previous.provider.is_some() && previous.provider != next.provider
        {
            return false;
        }
        // An active cursor can advance many times. Only its exact commit,
        // not a different active turn with that parent, unblocks the queue.
        if let Some(turn) = self.delivery.as_ref().and_then(Delivery::receipt)
            .or(previous.active_turn_id.as_deref())
        {
            return match next.state {
                State::Active => next.active_turn_id.as_deref() == Some(turn),
                State::Ready => next.ready() && next.revision.as_deref() == Some(turn),
                State::Blocked => false,
            };
        }
        next.ready() && same_revision(previous, next)
    }
}

impl MobileApp {
    pub(in super::super) fn enqueue_native_voice(
        &mut self, status: Status, message: Message, cx: &mut Context<Self>,
    ) -> bool {
        let tab = self.active_tab;
        if self.offline || self.phone_offline() || self.connection.is_some() || self.auto_send.is_some()
            || !message.images.is_empty() || message.text.is_empty()
        {
            return false;
        }
        let Some(chat) = self.synced.chats.get_mut(&tab) else { return false };
        let native = &mut chat.native;
        let admissible = match status {
            Status::Ready | Status::CatchingUp => native.snapshot.as_ref().is_some_and(Snapshot::ready),
            Status::Working => native.snapshot.as_ref().is_some_and(|s| s.active_turn_id.is_some()),
            Status::Sending => native.voice_post.is_some() || !native.voice_queue.is_empty(),
            Status::Confirming => true,
            _ => false,
        };
        if !admissible || !native.projected || native.tool_review()
            || self.session.session_id.as_ref() != Some(&chat.session.session_id)
            || native.voice_queue.len() + native.voice_review.len() + usize::from(native.voice_post.is_some())
                >= delivery::MAX_OUTSTANDING
        {
            return false;
        }
        native.voice_queue.push_back(message);
        self.follow = true;
        self.stream_motion.reset();
        self.feel_sent();
        self.advance_native_voice(tab, cx);
        cx.notify();
        true
    }

    pub(in super::super) fn advance_native_voice(&mut self, tab: u64, cx: &mut Context<Self>) {
        let Some(chat) = self.synced.chats.get(&tab) else { return };
        if chat.native.voice_queue.is_empty() || chat.native.pending() || chat.native.refreshing {
            return;
        }
        if tab == self.active_tab {
            match self.native_status_for(&self.session) {
                Some(Status::Working | Status::CatchingUp) => return,
                Some(Status::Ready) if self.native_target_ready() => {
                    let native = &mut self.synced.chats.get_mut(&tab).unwrap().native;
                    let message = native.voice_queue.pop_front().unwrap();
                    let text = message.text.clone();
                    native.voice_post = Some(message);
                    self.start_native_send(text, cx);
                    return;
                }
                // A still-live computer must first match the committed hosted
                // history. Only then may its ordinary outbox take ownership.
                None if !chat.native.projected() && chat.session.can_message()
                    && chat.session.native_serverless() && self.native_deadline(tab, now_ms()).is_some()
                    && chat.native.snapshot.as_ref().is_some_and(Snapshot::ready) => {
                    let chat = self.synced.chats.get_mut(&tab).unwrap();
                    let mut queue = std::mem::take(&mut chat.native.voice_queue);
                    while let Some(message) = queue.pop_front() {
                        if !self.enqueue_local_message(message.clone(), cx) {
                            let chat = self.synced.chats.get_mut(&tab).unwrap();
                            chat.native.voice_review.extend(std::iter::once(message).chain(queue));
                            break;
                        }
                    }
                    return;
                }
                _ => {}
            }
        }
        let chat = self.synced.chats.get_mut(&tab).unwrap();
        chat.native.hold_voice();
        cx.notify();
    }
}
