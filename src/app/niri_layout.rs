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
            .unwrap_or_default()
            .trim()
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
        let host = if host.is_empty() { "Computer" } else { host };
        format!("W{workspace} · D{display} · {host}")
    }

    pub(super) fn description(&self) -> String {
        let (host, display, workspace) = self.workspace();
        let host = if host.is_empty() { "Computer" } else { host };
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
            self.open_cloud_connection(None, None, None, true, cx);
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

    pub(super) fn keep_current_tab(&mut self) {
        self.synced.layout.follow_focus = false;
    }

    pub(super) fn claim_cloud_tab(&mut self) {
        self.synced.layout = State::default();
    }

    /// Preserve normal cloud restore as an explicit destination. This also
    /// handles a deep link or manual tab switch beating the initial list.
    pub(super) fn park_pending_cloud(&mut self) -> bool {
        let lazy = self.waiting_for_layout()
            && self.connection.is_none()
            && self.session.session_id.is_none()
            && self.session.transcript.is_empty();
        self.synced.layout = State::default();
        if lazy {
            self.session.session_title = Some("Cloud".into());
            self.session.phase = ConnectionPhase::Provisioning {
                message: "Open to load cloud sessions".into(),
            };
        }
        lazy
    }

    /// Only exchange positioned slots. IDs, manual tabs, parked drafts, scroll
    /// handles and any already attached transports remain owned by their tabs.
    pub(super) fn order_laptop_tabs(&mut self) {
        let mut ids: Vec<_> = self
            .tab_order
            .iter()
            .copied()
            .filter(|id| self.laptop_tile(*id).is_some())
            .collect();
        ids.sort_by_key(|id| {
            let tile = self.laptop_tile(*id).unwrap();
            (tile.workspace(), tile.position.column, tile.position.row)
        });
        let mut ordered = ids.into_iter();
        for i in 0..self.tab_order.len() {
            if self.laptop_tile(self.tab_order[i]).is_some() {
                let id = ordered.next().unwrap();
                if id != self.tab_order[i] {
                    self.tab_order[i] = id;
                    // The active ID and count can be unchanged after a move.
                    self.tab_strip_anchor = None;
                }
            }
        }
    }

    fn preferred_laptop_tab(&self) -> Option<u64> {
        self.tab_order
            .iter()
            .filter_map(|&id| {
                let p = self.laptop_tile(id)?.position;
                Some((
                    id,
                    if p.focused {
                        0
                    } else if p.active {
                        1
                    } else {
                        2
                    },
                ))
            })
            .min_by_key(|&(_, rank)| rank)
            .map(|(id, _)| id)
    }

    fn may_follow_laptop(&self, cx: &Context<Self>) -> bool {
        self.synced.layout.follow_focus
            && self.screen == Screen::Chat
            && !self.drawer_open
            && !self.map.visible()
            && !self.keyboard_up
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
        if self.may_follow_laptop(cx)
            && let Some(target) = self.preferred_laptop_tab()
        {
            if target == self.active_tab {
                return;
            }
            if let Some(index) = self.parked.iter().position(|p| p.id == target) {
                if cold {
                    if self.session.session_id.is_some()
                        || self.connection.is_some()
                        || !self.session.transcript.is_empty()
                    {
                        self.claim_cloud_tab();
                        return;
                    }
                    self.tab_order.retain(|&id| id != self.active_tab);
                    self.tab_order.push(self.active_tab);
                }
                self.park_active(cx);
                let next = self.parked.swap_remove(index);
                self.activate_parked(next, cx);
                self.synced.layout.follow_focus = true;
                return;
            }
        }
        self.fallback_startup_cloud(cx);
    }

    pub(super) fn fallback_startup_cloud(&mut self, cx: &mut Context<Self>) {
        if !self.waiting_for_layout() || self.synced.external_loading {
            return;
        }
        self.claim_cloud_tab();
        if self.connection.is_none()
            && self.session.session_id.is_none()
            && self.session.transcript.is_empty()
            && !self.is_local_chat()
        {
            self.open_cloud_connection(None, None, None, true, cx);
        }
    }
}
