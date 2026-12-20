//! Positions belong to live computer clients, never to cloud IDs or stored
//! transcripts. The same ordering drives tab taps, swipes, scrubbing and the map.
use super::{ConnectionPhase, MobileApp, Screen, a11y::A11yExt as _};
use gpui::{AnyElement, Context, div, prelude::*, px};
use jcode_mobile_core::{
    PrefsStore,
    mobile_sync::{SessionLayout, SyncedSession},
    startup_sessions::{Tab, TabHistory},
};
use std::cmp::Reverse;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Tile {
    host: String,
    pub(super) position: SessionLayout,
}

impl Tile {
    fn host_name(session: &SyncedSession) -> &str {
        session
            .host
            .as_deref()
            .map(str::trim)
            .filter(|host| !host.is_empty())
            .unwrap_or("Computer")
    }

    pub(super) fn from_session(session: &SyncedSession) -> Option<Self> {
        let position = session.live_layout()?;
        let host = Self::host_name(session).to_owned();
        Some(Self { host, position })
    }

    pub(super) fn workspace(&self) -> (&str, u16, u16) {
        (
            &self.host,
            self.position.output.get(),
            self.position.workspace.get(),
        )
    }

    pub(super) fn caption(&self) -> String {
        let (host, display, workspace) = self.workspace();
        format!("W{workspace} · D{display} · {host}")
    }

    pub(super) fn workspace_title(&self) -> String {
        let (host, display, workspace) = self.workspace();
        format!("Workspace {workspace} · Display {display} · {host}")
    }

    pub(super) fn description(&self) -> String {
        let (host, display, workspace) = self.workspace();
        format!(
            "{host}, display {display}, workspace {workspace}, column {}, row {}",
            self.position.column, self.position.row
        )
    }
}

#[derive(Default)]
pub(super) struct State {
    /// The empty launch tab is the only tab automatic discovery may dispatch.
    startup_tab: Option<u64>,
    /// A touch, link, or navigation wins against the current in-flight list,
    /// not every subsequent activation of the app.
    claimed: bool,
    pub(super) history: TabHistory,
    /// Explicitly reopening history must win over a delayed close receipt.
    opened: std::collections::HashMap<u64, u64>,
    /// Headless computer tabs inserted on this phone, keyed by tab ID. Only
    /// the map and swipe order use these anchors, never focus or close sync.
    inserted_after: std::collections::HashMap<u64, u64>,
}

impl MobileApp {
    pub(super) fn render_opening_tab(
        &self,
        t: &crate::theme::Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (title, hint) = if self.prefs.mobile_tab_only {
            (
                "Opening tab: Last on phone",
                "Keep the last tab you used here, even when focus moves on your computer.",
            )
        } else {
            (
                "Opening tab: Latest focus",
                "Keep your last tab unless you focused another Jcode window on your computer more recently.",
            )
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                super::outline_button("opening-tab", title, true, t)
                    .a11y_button(title)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.prefs.mobile_tab_only = !this.prefs.mobile_tab_only;
                        if !this.offline {
                            let _ = PrefsStore::default_location().save(&this.prefs);
                        }
                        crate::haptics::play(crate::haptics::Haptic::Selection);
                        cx.notify();
                    })),
            )
            .child(super::label(hint, t.text_muted, 11.))
            .into_any_element()
    }

    pub(super) fn prepare_startup_route(&mut self, cx: &mut Context<Self>) {
        if !self.offline
            && let Some(account) = &self.account
        {
            self.synced.layout.history = PrefsStore::default_location().load_tabs(account);
        }
        if self.auto_send.is_some() || !self.composer.read(cx).text().is_empty() {
            self.open_cloud_connection(None, None, None, true, super::Workspace::Discover, cx);
            return;
        }
        self.synced.layout.startup_tab = Some(self.active_tab);
        self.synced.layout.claimed = false;
        self.session.phase = ConnectionPhase::Provisioning {
            message: "Looking for sessions…".into(),
        };
    }

    pub(super) fn waiting_for_layout(&self) -> bool {
        self.synced.layout.startup_tab == Some(self.active_tab)
    }

    fn owns_empty_launch_tab(&self) -> bool {
        self.waiting_for_layout()
            && self.connection.is_none()
            && self.session.session_id.is_none()
            && self.session.transcript.is_empty()
    }

    pub(super) fn keep_current_tab(&mut self) {
        self.synced.layout.claimed = true;
    }

    pub(super) fn begin_foreground_route(&mut self) {
        if !self.waiting_for_layout() {
            self.synced.layout.claimed = false;
        }
    }

    pub(super) fn claim_cloud_tab(&mut self) {
        self.synced.layout.startup_tab = None;
        self.keep_current_tab();
    }

    pub(super) fn save_tab_history(&self) {
        if !self.offline
            && let Some(account) = &self.account
        {
            let _ = PrefsStore::default_location().save_tabs(account, &self.synced.layout.history);
        }
    }

    /// Only actual selection/attachment changes count. Polls, message arrivals,
    /// layout reordering and rendering must never advance the phone's clock.
    pub(super) fn remember_active_tab(&mut self) {
        let Some(id) = self
            .session
            .session_id
            .as_ref()
            .filter(|id| !id.trim().is_empty())
        else {
            return;
        };
        let now = super::sidebar::now_ms();
        if let Some(focused) = self
            .preferred_laptop_tab()
            .filter(|&tab| self.laptop_tile(tab).is_some_and(|t| t.position.focused))
            .and_then(|tab| self.computer_session(tab))
        {
            self.synced.layout.history.last_laptop = Some(focused.session_id.clone());
        }
        let tab = if self.is_local_chat() {
            self.synced.layout.opened.insert(self.active_tab, now);
            Tab::Computer(id.clone())
        } else {
            Tab::Cloud(id.clone())
        };
        self.synced.layout.history.select(tab, now);
        self.save_tab_history();
    }

    pub(super) fn forget_tab_focus(&mut self, tab: u64, manual: bool) {
        self.synced.layout.opened.remove(&tab);
        self.synced
            .layout
            .inserted_after
            .retain(|&id, anchor| id != tab && *anchor != tab);
        if let Some(id) = self.tab_session(tab).and_then(|s| s.session_id.clone()) {
            if manual {
                self.synced
                    .layout
                    .history
                    .dismiss(id, super::sidebar::now_ms());
            } else if self.active_tab == tab {
                self.synced.layout.history.selected = None;
            }
            self.save_tab_history();
        }
    }

    pub(super) fn remembered_computer(&self, row: &SyncedSession) -> bool {
        // A sleeping computer can still have a readable conversation. Resolve
        // it against THIS account's fresh response, never a cached sidebar row.
        let history = &self.synced.layout.history;
        self.waiting_for_layout()
            && row.can_transfer()
            && matches!(&history.selected, Some(Tab::Computer(id)) if *id == row.session_id)
            && row
                .window_closed_at_ms()
                .is_none_or(|closed| closed < history.selected_at_ms)
    }

    /// Close only a matched computer tab, never a Cloud namesake or an
    /// explicitly reopened history. Parked tabs can disappear on a normal
    /// refresh, but moving the visible chat requires an untouched foreground.
    pub(super) fn mirror_laptop_closes(&mut self, foreground: bool, cx: &mut Context<Self>) {
        if self.map.visible() || self.has_tab_interaction() || self.synced.external_loading {
            return;
        }
        let closed: std::collections::HashMap<_, _> = self
            .synced
            .sessions
            .iter()
            .filter_map(|s| {
                Some((
                    s.session_id.as_str(),
                    (s.host.as_deref()?, s.window_closed_at_ms()?),
                ))
            })
            .collect();
        if closed.is_empty() {
            return;
        }
        let mut remove = Vec::new();
        for &tab in &self.tab_order {
            let Some(session) = self.computer_session(tab) else {
                continue;
            };
            let Some(&(host, at)) = closed.get(session.session_id.as_str()) else {
                continue;
            };
            if host.trim().is_empty()
                || session.host.as_deref() != Some(host)
                || self.laptop_tile(tab).is_some()
                || self
                    .synced
                    .layout
                    .opened
                    .get(&tab)
                    .is_some_and(|&opened| opened >= at)
                || self.media_owns_tab(tab)
                || self.pending_computer_delivery(tab)
            {
                continue;
            }
            if tab == self.active_tab {
                if foreground && self.may_follow_laptop(cx) && !self.session.is_processing {
                    remove.push(tab);
                }
            } else if self.parked.iter().any(|p| {
                p.id == tab
                    && (p.lazy_startup || !p.session.is_processing)
                    && p.auto_send.is_none()
                    && p.attachments.is_empty()
                    && p.preview_composer.read(cx).text().is_empty()
            }) {
                remove.push(tab);
            }
        }
        // Never attach a lazy neighbor that is itself about to disappear.
        remove.sort_by_key(|&id| id == self.active_tab);
        for tab in remove {
            // The phone always needs one tab. The user may have dismissed
            // even the deferred Cloud launcher while on this last window.
            let last = self.tab_order.len() == 1 && self.insert_empty_tab_after(tab, cx);
            if last {
                self.synced.layout.history.selected = None;
            }
            self.remove_tab(tab, false, cx);
            if last {
                self.open_cloud_connection(None, None, None, true, super::Workspace::Discover, cx);
            }
        }
    }

    /// Preserve normal cloud restore as an explicit destination. This also
    /// handles a deep link or manual tab switch beating the initial list.
    pub(super) fn park_pending_cloud(&mut self) -> bool {
        let lazy = self.owns_empty_launch_tab();
        self.claim_cloud_tab();
        if lazy {
            self.session.session_title = Some("Cloud".into());
            self.session.phase = ConnectionPhase::Provisioning {
                message: "Open to load cloud sessions".into(),
            };
        }
        lazy
    }

    /// A computer command can finish after discovery has already seeded its tab.
    /// Move the existing ID, not the session or any of its parked state.
    pub(super) fn place_computer_tab_after(&mut self, source: u64, tab: u64) {
        self.tab_order.retain(|&id| id != tab);
        let pos = self
            .tab_order
            .iter()
            .position(|&id| id == source)
            .map_or(self.tab_order.len(), |i| i + 1);
        self.tab_order.insert(pos, tab);
        self.map.set_row(tab, self.map.row(source));
        if self.laptop_tile(tab).is_some() {
            // An actual desktop position always beats a phone insertion hint.
            self.order_laptop_tabs();
        } else if let Some((anchor, _)) = self.workspace_anchor(source) {
            // Flatten repeated insertions to the same real window. The stable
            // sort below preserves their exact order, even between stack rows.
            self.synced.layout.inserted_after.insert(tab, anchor);
        }
    }

    /// Only a live window may anchor a desktop workspace. A tab started from
    /// that window can share its map location without claiming a laptop tile.
    pub(super) fn workspace_anchor(&self, id: u64) -> Option<(u64, &Tile)> {
        if let Some(tile) = self.laptop_tile(id) {
            return Some((id, tile));
        }
        let anchor = *self.synced.layout.inserted_after.get(&id)?;
        let tile = self.laptop_tile(anchor)?;
        let host = self.computer_session(id).map(Tile::host_name)
            .or_else(|| self.tab_session(id)?.computer_draft.as_deref())?;
        (host == tile.host).then_some((anchor, tile))
    }

    /// Exchange positioned slots and the deferred Cloud launcher only. A new
    /// client must not require swiping through Cloud to reach it. Other tabs,
    /// drafts, scroll handles and attached transports keep their slots and IDs.
    pub(super) fn order_laptop_tabs(&mut self) {
        // Once a child has a window of its own, losing its heartbeat must not
        // resurrect the old phone placement.
        let mut hints = std::mem::take(&mut self.synced.layout.inserted_after);
        hints.retain(|&id, _| self.laptop_tile(id).is_none());
        self.synced.layout.inserted_after = hints;
        let deferred = self
            .parked
            .iter()
            .find(|p| p.lazy_startup && p.session.session_id.is_none())
            .map(|p| p.id);
        let (slots, mut ids): (Vec<_>, Vec<_>) = self
            .tab_order
            .iter()
            .copied()
            .enumerate()
            .filter(|&(_, id)| Some(id) == deferred || self.workspace_anchor(id).is_some())
            .unzip();
        ids.sort_by_key(|id| {
            let key = self
                .workspace_anchor(*id)
                .map(|(anchor, t)| (t.workspace(), t.position.column, t.position.row, *id != anchor));
            (key.is_none(), key)
        });
        for (i, id) in slots.into_iter().zip(ids) {
            if id != self.tab_order[i] {
                self.tab_order[i] = id;
                // The active ID and count can be unchanged after a move.
                self.tab_strip_anchor = None;
            }
        }
    }

    fn preferred_laptop_tab(&self) -> Option<u64> {
        self.tab_order
            .iter()
            .filter_map(|&id| {
                let p = self.laptop_tile(id)?.position;
                Some((id, (Reverse(p.focused_at_ms), !p.focused, !p.active)))
            })
            .min_by_key(|&(_, rank)| rank)
            .map(|(id, _)| id)
    }

    fn may_follow_laptop(&self, cx: &Context<Self>) -> bool {
        !self.synced.layout.claimed
            && self.screen == Screen::Chat
            && !self.synced.external_loading
            && !self.drawer_open
            && !self.map.visible()
            && !self.git_info.open
            && !self.model_picker
            && !self.dir_picker
            && !self.has_tab_interaction()
            && !self.media_owns_tab(self.active_tab)
            && !self.pending_computer_delivery(self.active_tab)
            && !self.voice.busy
            && !self.voice.starting
            && self.voice.recording.is_none()
            && !self.attach.menu
            && !self.attach.camera
            && self.attach.pending.is_empty()
            && self.auto_send.is_none()
            && self.waking_draft.is_none()
            && self.composer.read(cx).text().is_empty()
    }

    /// Only a newer focus event beats a phone selection. On old reporters a
    /// change of focused session is the only evidence we have. Active workspace,
    /// layout order, disappearing windows and heartbeat times are not events.
    fn opening_tab(&mut self, cold: bool) -> Option<u64> {
        let laptop = self.preferred_laptop_tab();
        let focus = laptop.and_then(|tab| {
            let p = self.laptop_tile(tab)?.position;
            let id = &self.computer_session(tab)?.session_id;
            (p.focused || p.focused_at_ms.is_some()).then(|| (id.clone(), p.focused_at_ms))
        });
        let history = &mut self.synced.layout.history;
        let moved = focus.is_some_and(|(id, time)| {
            let changed = history.last_laptop.as_ref() != Some(&id);
            // The newest event can be a return to the tab already on screen.
            // If that window goes offline, do not replay an older focus from
            // a different window simply because it now ranks first.
            if let Some(at) = time
                && matches!(&history.selected, Some(Tab::Computer(s)) if *s == id)
            {
                history.selected_at_ms = history.selected_at_ms.max(at);
            }
            history.last_laptop = Some(id);
            time.map_or(changed, |at| at > history.selected_at_ms)
        });
        if moved && !self.prefs.mobile_tab_only {
            return laptop;
        }
        if !cold {
            return None;
        }
        match &self.synced.layout.history.selected {
            Some(Tab::Cloud(_)) => None, // Validate against Cloud's live catalog.
            Some(Tab::Computer(id)) => self
                .parked
                .iter()
                .find(|p| {
                    self.computer_session(p.id)
                        .is_some_and(|s| &s.session_id == id)
                })
                .map(|p| p.id)
                .or(laptop),
            None => laptop,
        }
    }

    pub(super) fn route_fresh_layout(&mut self, foreground: bool, cx: &mut Context<Self>) {
        let cold = self.waiting_for_layout();
        if !cold && (!foreground || self.session.session_id.is_none()) {
            return;
        }
        if cold && !self.owns_empty_launch_tab() {
            self.claim_cloud_tab();
            return;
        }
        let target = self.opening_tab(cold);
        let Some(index) = target
            .filter(|_| self.may_follow_laptop(cx))
            .and_then(|target| self.parked.iter().position(|p| p.id == target))
        else {
            self.save_tab_history();
            self.fallback_startup_cloud(cx);
            return;
        };
        if cold {
            self.tab_order.retain(|&id| id != self.active_tab);
            self.tab_order.push(self.active_tab);
        }
        self.park_active(cx);
        let next = self.parked.swap_remove(index);
        self.activate_parked(next, cx);
        // A restore is not a fresh mobile gesture. Do not move the comparison
        // clock forward just because a startup request took a while to arrive.
        if let Some(id) = self.session.session_id.clone() {
            let at = self
                .laptop_tile(self.active_tab)
                .and_then(|t| t.position.focused_at_ms);
            let history = &mut self.synced.layout.history;
            let selected = Tab::Computer(id);
            if history.selected.as_ref() != Some(&selected) {
                // Falling back after a close must not rewind the comparison
                // clock and replay an older event when a computer wakes up.
                let at = at.unwrap_or_else(super::sidebar::now_ms);
                history.select(selected, history.selected_at_ms.max(at));
            }
            self.synced
                .layout
                .opened
                .insert(self.active_tab, history.selected_at_ms);
            self.save_tab_history();
        }
        self.synced.layout.claimed = false;
    }

    pub(super) fn fallback_startup_cloud(&mut self, cx: &mut Context<Self>) {
        if !self.waiting_for_layout() || self.synced.external_loading {
            return;
        }
        if self.owns_empty_launch_tab() {
            self.open_cloud_connection(None, None, None, true, super::Workspace::Discover, cx);
        } else {
            self.claim_cloud_tab();
        }
    }
}
