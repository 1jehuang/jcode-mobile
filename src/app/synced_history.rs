//! The displayed history and a fresh tail are independent while reading back.
//! Only shift the window while following. Never splice two unrelated windows
//! across a gap, or advance an older cursor using a synthetic display id.
use super::*;
use crate::app::{Screen, a11y::A11yExt as _};
use crate::theme::Theme;
use gpui::{AnyElement, div, prelude::*, px};
use jcode_mobile_core::{
    mobile_sync::TranscriptWindow,
    session::{SyncedPages, SyncedSnapshot},
    timing,
};
use std::time::Instant;

#[derive(Default)]
pub(super) struct History {
    pages: SyncedPages,
    reading_earlier: bool,
    pub(super) revision: Option<String>,
    waiting: Option<SyncedSnapshot>,
    pub(super) loading_before: Option<u64>,
    load_number: u64,
    retry: bool,
    opened: Option<Instant>,
    render_started: Option<Instant>,
    loaded: bool,
}

impl History {
    fn earlier_label(&self) -> &'static str {
        if self.loading_before.is_some() {
            "Loading earlier messages…"
        } else if self.retry {
            "Retry loading earlier messages"
        } else {
            "Load earlier messages"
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
        self.retry = false;
        Some(self.load_number)
    }

    fn owns_earlier(&self, number: u64, cursor: u64) -> bool {
        self.load_number == number
            && self.loading_before == Some(cursor)
            && self.pages.first_seq() == Some(cursor)
    }

    pub(super) fn begin_open(&mut self) {
        if !self.loaded {
            self.opened = Some(Instant::now());
        }
        self.render_started = None;
    }
}

pub(super) struct Tail {
    pub(super) session: SyncedSession,
    revision: Option<String>,
    snapshot: Option<SyncedSnapshot>,
}

impl Tail {
    pub(super) fn metadata(session: SyncedSession) -> Self {
        Self {
            session,
            revision: None,
            snapshot: None,
        }
    }
}

impl From<TranscriptWindow> for Tail {
    fn from(window: TranscriptWindow) -> Self {
        Self {
            session: window.session,
            revision: window.revision,
            snapshot: window
                .messages
                .map(|rows| SyncedPages::default().prepend(rows, window.older)),
        }
    }
}

impl MobileApp {
    pub(in crate::app) fn opening_local_history(&self) -> bool {
        !self.offline
            && self.synced.chats.get(&self.active_tab).is_some_and(|chat| {
                !chat.history.loaded
                    && matches!(self.session.phase, ConnectionPhase::Provisioning { .. })
            })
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

    pub(in crate::app) fn earlier_preview_label(&self, tab: u64) -> Option<&'static str> {
        let h = &self.synced.chats.get(&tab)?.history;
        h.pages.first_seq().map(|_| h.earlier_label())
    }

    pub(in crate::app) fn resume_local_tail_if_following(&mut self) {
        if !self.follow {
            return;
        }
        let Some(chat) = self.synced.chats.get_mut(&self.active_tab) else {
            return;
        };
        let h = &mut chat.history;
        h.loading_before = None;
        if let Some(tail) = h.waiting.take() {
            h.pages = tail.install(&mut self.session);
            h.reading_earlier = false;
            h.retry = false;
            self.stream_motion.reset();
        }
    }

    pub(in crate::app) fn earlier_history_control(
        &self,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tab = self.active_tab;
        let h = &self.synced.chats.get(&tab)?.history;
        let cursor = h.pages.first_seq()?;
        let loading = h.loading_before.is_some();
        let label = h.earlier_label();
        Some(
            div()
                .id(("earlier-history", tab))
                .debug_selector(|| "earlier-history".into())
                .a11y_text_button()
                .w_full()
                .h(px(44.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .text_color(t.text_muted)
                .text_size(crate::system::fs(13.))
                .child(label)
                .when(!loading, |d| {
                    d.cursor_pointer()
                        .active(|s| s.bg(t.surface))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.load_earlier_history(tab, cursor, cx);
                        }))
                })
                .into_any_element(),
        )
    }

    fn load_earlier_history(&mut self, tab: u64, cursor: u64, cx: &mut Context<Self>) {
        if self.active_tab != tab || self.offline {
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
        let Some(number) = h.begin_earlier(cursor) else {
            return;
        };
        let pages = h.pages.clone();
        let id = chat.session.session_id.clone();
        self.stream_motion.release(&self.transcript_scroll);
        self.follow = false;
        let expected = account.clone();
        let task = cx.background_spawn(async move {
            let page = mobile_sync::transcript_window(&account, &id, Some(cursor), None)?;
            let messages = page
                .messages
                .ok_or_else(|| "Missing older messages".to_owned())?;
            Ok::<_, String>(pages.prepend(messages, page.older))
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
                if this.follow {
                    return;
                }
                match result {
                    Ok(older) => {
                        if let Some(prior) = this.transcript_scroll.bounds_for_item(0) {
                            this.stream_motion.prepend(prior.size.height);
                        }
                        h.pages = older.install(&mut this.session);
                        h.reading_earlier = true;
                    }
                    Err(_) => h.retry = true,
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
        result: Result<Tail, String>,
        error: Option<String>,
    ) -> bool {
        let Some(chat) = self.synced.chats.get_mut(&tab) else {
            return false;
        };
        let result = result.and_then(|tail| {
            if !tail.session.can_transfer() || tail.session.session_id != chat.session.session_id {
                Err("Computer sync returned a different session or source".into())
            } else {
                Ok(tail)
            }
        });
        let active = self.active_tab == tab;
        let (state, follow) = if active {
            (&mut self.session, self.follow)
        } else if let Some(p) = self.parked.iter_mut().find(|p| p.id == tab) {
            (&mut p.session, p.follow)
        } else {
            return false;
        };
        let mut tail = match result {
            Err(e) => {
                let banner = Some(format!("Computer sync unavailable: {e}"));
                let changed =
                    state.phase != ConnectionPhase::Disconnected || state.error_banner != banner;
                state.phase = ConnectionPhase::Disconnected;
                state.error_banner = banner;
                return changed;
            }
            Ok(tail) => tail,
        };
        let h = &mut chat.history;
        let mut changed = false;
        if let Some(snapshot) = tail.snapshot {
            h.revision = tail.revision;
            // Refresh in-place tool results and prose when the visible start
            // is stable. Delay a moving page edge until jump-to-latest.
            if h.loaded
                && !follow
                && !state.transcript.is_empty()
                && (h.reading_earlier
                    || h.loading_before.is_some()
                    || h.pages.first_seq() != snapshot.pages.first_seq())
            {
                changed = h.waiting.is_none();
                h.waiting = Some(snapshot);
            } else {
                h.pages = snapshot.install(state);
                h.reading_earlier = false;
                h.waiting = None;
                h.retry = false;
                h.loading_before = None;
                changed = true;
            }
            h.loaded = true;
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
        // Conditional transcript hits can still change the pinned board. An
        // explicit empty snapshot clears it even if an old tool call remains.
        if chat.session.todos != tail.session.todos {
            state.todo_state = tail.session.todo_snapshot();
            changed = true;
        }
        // A successful read (including an unchanged window) is a working sync
        // connection. `live` only says whether this particular session can
        // accept a command, not whether its computer is online.
        tail.session.busy &= tail.session.can_message();
        let title = Some(tail.session.display_title());
        let banner = error
            .or_else(|| chat.delivery_error.clone())
            .or_else(|| chat.uncertain.then(|| DELIVERY_UNCERTAIN.into()));
        changed |= state.phase != ConnectionPhase::Connected
            || state.session_title != title
            || state.is_processing != tail.session.busy
            || state.error_banner != banner
            || chat.session.context != tail.session.context
            || chat.session.model != tail.session.model
            || state.working_dir != tail.session.cwd
            || chat.session.host != tail.session.host
            || chat.session.live != tail.session.live;
        state.phase = ConnectionPhase::Connected;
        state.session_title = title;
        state.working_dir.clone_from(&tail.session.cwd);
        state.is_processing = tail.session.busy;
        state.error_banner = banner;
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
