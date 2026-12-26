//! A cold tail can contain only tool traffic. Read the hinted prompt's date
//! without moving the reader, applying session metadata or polling receipts.
use super::*;

impl MobileApp {
    fn missing_clock_hint(&self, tab: u64) -> Option<&mobile_sync::PriorPrompt> {
        let chat = self.synced.chats.get(&tab)?;
        let h = &chat.history;
        let pages = h.latest_pages();
        let hint = pages.prior_prompt.as_ref()?;
        if self.active_tab != tab
            || self.screen != Screen::Chat
            || self.map.visible()
            || self.offline
            || self.phone_offline()
            || !self.session.is_processing
            || self.session.phase != ConnectionPhase::Connected
            || !chat.session.busy
            || !chat.session.can_message()
            || self.synced.known_serverless(&chat.session)
            || chat.native.projected()
            || h.preview_busy_at.is_some()
            || chat.session.message_count.is_some_and(|n| n <= 64)
            || h.idle_through.is_some_and(|end| hint.seq <= end)
            || pages.last_prompt.is_some()
            || hint.seq >= pages.first_seq()?
        {
            return None;
        }
        self.activity_started_at_ms(tab, &self.session, crate::app::sidebar::now_ms())
            .is_none()
            .then_some(hint)
    }

    pub(in crate::app::synced_sessions::chat) fn load_missing_prompt_clock(
        &mut self,
        tab: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(hint) = self.missing_clock_hint(tab) else {
            return;
        };
        let Some(account) = self.account.as_ref() else {
            return;
        };
        let generation = self.auth_generation;
        if self.synced.chats[&tab].history.clock_lookup.as_ref() == Some(hint)
            || !self.local_chat_current(tab, account, generation)
        {
            return;
        }
        let (hint, account) = (hint.clone(), account.clone());
        let chat = self.synced.chats.get_mut(&tab).unwrap();
        chat.history.clock_lookup = Some(hint.clone());
        let poll = chat.poll_generation;
        let id = chat.session.session_id.clone();
        let host = chat.session.host.clone();
        let runtime = chat.session.runtime.clone();
        let task = cx.background_spawn(async move {
            let before = hint.seq.checked_add(1)?;
            let page =
                mobile_sync::read_transcript_window(&account, &id, Some(before), None).ok()?;
            if page.session.host != host
                || page.session.runtime != runtime
                || !page.session.can_message()
                || !page.session.busy
                || crate::app::synced_sessions::State::serverless_hint(&page.session)
            {
                return None;
            }
            let row = page.messages?.pop()?;
            if !matches_hint(
                &hint,
                row.seq,
                row.display_text.as_deref().unwrap_or(&row.content),
            ) {
                return None;
            }
            let ms = jcode_mobile_core::session::synced_prompt_at_ms(&row)?;
            Some((account, id, host, runtime, hint, ms))
        });
        cx.spawn(async move |this, cx| {
            let Some((account, id, host, runtime, hint, ms)) = task.await else {
                return;
            };
            let _ = this.update(cx, |app, cx| {
                if !app.local_chat_current(tab, &account, generation)
                    || app.missing_clock_hint(tab) != Some(&hint)
                {
                    return;
                }
                let chat = app.synced.chats.get_mut(&tab).unwrap();
                let h = &mut chat.history;
                if chat.poll_generation != poll
                    || chat.session.session_id != id
                    || chat.session.host != host
                    || chat.session.runtime != runtime
                    || h.clock_lookup.as_ref() != Some(&hint)
                {
                    return;
                }
                let pages = h.waiting.as_mut().map_or(&mut h.pages, |s| &mut s.pages);
                pages.last_prompt = Some((hint.seq, Some(ms)));
                cx.notify();
            });
        })
        .detach();
    }
}
