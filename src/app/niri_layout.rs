//! Positions belong to live computer clients, never to cloud IDs or stored
//! transcripts. The same ordering drives tab taps, swipes, scrubbing and the map.
use super::{ConnectionPhase, MobileApp, Screen};
use gpui::Context;
use jcode_mobile_core::mobile_sync::{SessionLayout, SyncedSession};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Tile {
    host: String,
    pub(super) position: SessionLayout,
}

impl Tile {
    pub(super) fn from_session(session: &SyncedSession) -> Option<Self> {
        let position = session.live_layout()?;
        let host = session
            .host
            .as_deref()
            .map(str::trim)
            .filter(|host| !host.is_empty())
            .unwrap_or("Computer")
            .to_owned();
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
    /// After the first interaction, refreshing layout never moves the user.
    follow_focus: bool,
}

impl MobileApp {
    pub(super) fn prepare_startup_route(&mut self, cx: &mut Context<Self>) {
        if self.auto_send.is_some() || !self.composer.read(cx).text().is_empty() {
            self.open_cloud_connection(None, None, None, true, super::Workspace::Discover, cx);
            return;
        }
        self.synced.layout = State {
            startup_tab: Some(self.active_tab),
            follow_focus: true,
        };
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
        self.synced.layout.follow_focus = false;
    }

    pub(super) fn claim_cloud_tab(&mut self) {
        self.synced.layout = State::default();
    }

    /// Preserve normal cloud restore as an explicit destination. This also
    /// handles a deep link or manual tab switch beating the initial list.
    pub(super) fn park_pending_cloud(&mut self) -> bool {
        let lazy = self.owns_empty_launch_tab();
        self.synced.layout = State::default();
        if lazy {
            self.session.session_title = Some("Cloud".into());
            self.session.phase = ConnectionPhase::Provisioning {
                message: "Open to load cloud sessions".into(),
            };
        }
        lazy
    }

    /// Exchange positioned slots and the deferred Cloud launcher only. A new
    /// client must not require swiping through Cloud to reach it. Other tabs,
    /// drafts, scroll handles and attached transports keep their slots and IDs.
    pub(super) fn order_laptop_tabs(&mut self) {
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
            .filter(|&(_, id)| Some(id) == deferred || self.laptop_tile(id).is_some())
            .unzip();
        ids.sort_by_key(|id| {
            let key = self
                .laptop_tile(*id)
                .map(|t| (t.workspace(), t.position.column, t.position.row));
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

    fn preferred_laptop_tab(&self, cold: bool) -> Option<u64> {
        self.tab_order
            .iter()
            .filter_map(|&id| {
                let p = self.laptop_tile(id)?.position;
                (cold || p.focused || p.active).then_some((id, (!p.focused, !p.active)))
            })
            .min_by_key(|&(_, rank)| rank)
            .map(|(id, _)| id)
    }

    fn may_follow_laptop(&self, cx: &Context<Self>) -> bool {
        self.synced.layout.follow_focus
            && self.screen == Screen::Chat
            && !self.drawer_open
            && !self.map.visible()
            && !self.voice.busy
            && !self.voice.starting
            && self.voice.recording.is_none()
            && !self.attach.menu
            && !self.attach.camera
            && self.attach.pending.is_empty()
            && self.auto_send.is_none()
            && self.composer.read(cx).text().is_empty()
    }

    /// A normal launch starts on the focused client (then active, then the
    /// first positioned client). An ordinary drawer refresh only updates the
    /// layout. A foreground refresh may follow an untouched laptop launch.
    pub(super) fn route_fresh_layout(&mut self, foreground: bool, cx: &mut Context<Self>) {
        let cold = self.waiting_for_layout();
        if !cold && !(foreground && self.is_local_chat()) {
            return;
        }
        if cold && !self.owns_empty_launch_tab() {
            self.claim_cloud_tab();
            return;
        }
        let Some(index) = self
            .preferred_laptop_tab(cold)
            .filter(|_| self.may_follow_laptop(cx))
            .and_then(|target| self.parked.iter().position(|p| p.id == target))
        else {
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
        self.synced.layout.follow_focus = true;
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
