//! Synced browsing, live computer chat and explicit cloud continuation.
#[cfg(test)]
#[path = "synced_account_isolation_tests.rs"]
mod account_isolation_tests;
#[path = "synced_chat.rs"]
mod chat;
#[path = "session_shortcuts.rs"]
mod shortcuts;
#[path = "tab_close.rs"]
mod tab_close;
#[cfg(test)]
#[path = "niri_layout_tests.rs"]
mod niri_layout_tests;
use super::a11y::A11yExt as _;
use super::connection_feedback::{Notice, ReadOutage};
use super::{MobileApp, Screen};
use crate::haptics::{self, Haptic};
use crate::theme::Theme;
use gpui::{Context, SharedString, div, prelude::*, px};
use jcode_mobile_core::{
    Account,
    mobile_sync::{self, Command, SyncedSession},
};

const SESSION_PAGE_SIZE: usize = 20;
// Computer display reports are live for one heartbeat window at most.
pub(super) const LIVE_FOR_MS: u64 = 45_000;
// Don't hold cloud-only accounts for the full HTTP timeout on a stalled list.
const STARTUP_DISCOVERY_LIMIT: std::time::Duration = std::time::Duration::from_secs(3);

// Login-scoped negative evidence only. A legacy context label protects
// against transfer but is not a durable native continuation endpoint.
#[derive(Default)]
struct HostedHint {
    native: bool,
    started: bool,
}

#[derive(Default)]
pub(super) struct State {
    startup_list_pending: bool,
    // Dropped with the login, including direct account replacement.
    pub(super) next_cloud: Option<jcode_mobile_core::connection::CloudPreparation>,
    pub(super) layout: super::niri_layout::State,
    pub(super) refresh_epoch: u64,
    pub(super) last_request: Option<std::time::Instant>,
    inventory_timer: bool,
    chats: std::collections::HashMap<u64, chat::LocalChat>,
    // A missing hint on a later response must not silently turn Send into
    // Transfer. This is a negative guard, never authority to send or attach.
    hosted: std::collections::HashMap<String, HostedHint>,
    pub(super) shortcut_sheet: Option<shortcuts::Sheet>,
    // A source can be closed and reopened under another tab ID mid-command.
    starting_sessions: std::collections::HashSet<String>,
    pub(super) sessions: Vec<SyncedSession>,
    pub(super) folder_scope: Option<(String, String)>, // computer host and normalized cwd
    pub(super) accounts_expanded: bool,
    commands: Vec<Command>,
    selected: Option<String>,
    pub(super) loading: bool,
    submitting: bool,
    /// Only the submitted draft may be cleared by its asynchronous response.
    submitted_draft: Option<(String, String)>,
    /// A failover comes from a specific computer tab, not the drawer editor.
    submitted_chat: Option<(u64, Option<String>)>,
    /// The independent Cloud fork input owns neither the drawer nor chat draft.
    fork_editor: Option<gpui::EntityId>,
    uncertain_submission: bool,
    uncertain_command: Option<(String, String)>,
    polling: Option<String>,
    error: Option<String>,
    // A successful catalog doesn't validate a failed command or notification
    // read. Retain these independently through refresh starts and retries.
    catalog_outage: Option<ReadOutage>,
    commands_outage: Option<ReadOutage>,
    transfer_outage: Option<ReadOutage>,
    lookup_outage: Option<ReadOutage>,
    /// Additional pages explicitly requested in the drawer.
    pub(super) visible_pages: usize,
    pub(super) folder_pages: usize,
    /// Latest time this account actually saw each computer session live.
    last_live: std::collections::HashMap<String, u64>,
    external_open: u64,
    pub(super) external_loading: bool,
    external_retry: Option<(String, Option<String>)>,
}

impl State {
    fn serverless_hint(row: &SyncedSession) -> bool {
        row.can_transfer() && (row.runtime.as_deref() == Some("serverless")
            || (row.live && row.context.as_ref().and_then(|c| c.runtime.as_deref()) == Some("serverless")))
    }

    fn remember_runtime(&mut self, row: &SyncedSession) {
        if Self::serverless_hint(row) {
            let hint = self.hosted.entry(row.session_id.clone()).or_default();
            hint.native |= row.native_serverless();
            hint.started |= row.busy || row.pending_delivery == Some(true)
                || row.message_count.is_some_and(|n| n > 0)
                || row.last_message_preview.as_deref().is_some_and(|s| !s.is_empty());
        }
    }

    fn known_serverless(&self, row: &SyncedSession) -> bool {
        Self::serverless_hint(row) || self.hosted.contains_key(&row.session_id)
    }

    /// Preserve stable input order for ties. The drawer sorts the merged feed
    /// by presence and activity without reordering the underlying inventories.
    pub(super) fn replace_sessions(&mut self, sessions: Vec<SyncedSession>) {
        let order: std::collections::HashMap<_, _> = self
            .sessions
            .iter()
            .enumerate()
            .map(|(i, s)| (s.session_id.clone(), i))
            .collect();
        let mut sessions: Vec<_> = sessions
            .into_iter()
            .filter(SyncedSession::can_transfer)
            .collect();
        for session in &sessions {
            self.remember_runtime(session);
        }
        sessions.sort_by_key(|s| order.get(&s.session_id).copied().unwrap_or(usize::MAX));
        let now = super::sidebar::now_ms();
        self.last_live = sessions
            .iter()
            .filter_map(|s| {
                let seen = if s.can_message() {
                    now
                } else {
                    self.last_live(&s.session_id)?
                };
                Some((s.session_id.clone(), seen))
            })
            .collect();
        self.sessions = sessions;
    }

    pub(super) fn last_live(&self, id: &str) -> Option<u64> {
        self.last_live.get(id).copied()
    }

    /// Receipts have IDs but no host. Don't attribute one to an ambiguous
    /// inventory entry or to a similarly named Cloud session.
    pub(super) fn messaged_sessions(&self) -> impl Iterator<Item = (&str, &str)> {
        self.commands.iter()
            .filter(|c| c.kind == "message" && c.status == "done")
            .filter_map(|c| {
                let id = c.session_id.as_deref()?;
                let mut rows = self.sessions.iter().filter(|s| s.session_id == id);
                let host = super::session_facts::clean(rows.next()?.host.as_deref())?;
                rows.next().is_none().then_some((host, id))
            })
    }

    pub(super) fn visible_limit(&self) -> usize {
        self.visible_pages
            .saturating_add(1)
            .saturating_mul(SESSION_PAGE_SIZE)
    }
}

fn same_account(current: Option<&Account>, expected: &Account) -> bool {
    current.is_some_and(|a| a.api_key == expected.api_key && a.api_base == expected.api_base)
}

#[cfg(test)]
impl State {
    pub(super) fn fixture() -> Self {
        let sessions = serde_json::from_value(serde_json::json!([
            {"session_id":"local-work","source":"local","title":"Local work","host":"laptop","last_message_preview":"Add tests for the new continuation flow"},
            {"session_id":"local-pending","source":"local","title":"Pending continuation"},
            {"session_id":"local-done","source":"local","title":"Completed continuation"}
        ])).unwrap();
        let commands = serde_json::from_value(serde_json::json!([
            {"command_id":"pending","kind":"transfer","session_id":"local-pending","status":"running"},
            {"command_id":"done","kind":"transfer","session_id":"local-done","status":"done","result_session_id":"cloud-new"}
        ])).unwrap();
        Self {
            sessions,
            commands,
            selected: Some("local-work".into()),
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn resolved_laptop_notification_never_opens_cloud_or_sends_inline_reply(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(super::super::init);
        let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
        view.update(cx, |app, cx| {
            let tab = app.active_tab;
            app.composer
                .update(cx, |input, cx| input.set_text("cloud draft", cx));
            app.drawer_search
                .update(cx, |input, cx| input.set_text("unrelated filter", cx));
            app.apply_external_sessions(
                "local-work".into(),
                Some("reply from push".into()),
                Some(app.phone_path_epoch),
                State::fixture().sessions,
                cx,
            );
            let local_tab = app.active_tab;
            assert_ne!(local_tab, tab);
            assert_eq!(app.tab_order, [tab, local_tab]);
            assert!(app.connection.is_none());
            assert!(app.auto_send.is_none());
            assert!(!app.drawer_open);
            assert!(app.is_local_chat());
            assert!(
                !app.local_chat_cloud_failover(&app.session),
                "wait for a successful sync"
            );
            assert_eq!(app.synced.selected.as_deref(), Some("local-work"));
            assert_eq!(app.composer.read(cx).text(), "reply from push");
            assert!(app.session.transcript.is_empty());
            app.open_external_session("local-work".into(), Some("second push reply".into()), cx);
            assert_eq!(app.tab_order, [tab, local_tab]);
            assert!(app.connection.is_none());
            assert!(app.auto_send.is_none());
            assert_eq!(
                app.composer.read(cx).text(),
                "reply from push",
                "a second notification must not overwrite the local draft"
            );
            app.focus_tab(tab, cx);
            assert_eq!(app.composer.read(cx).text(), "cloud draft");
        });
    }

    #[gpui::test]
    fn resolved_cloud_notification_keeps_existing_tab_opening_behavior(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(super::super::init);
        let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
        view.update(cx, |app, cx| {
            let mut sessions = State::fixture().sessions;
            sessions.push(
                serde_json::from_value(
                    serde_json::json!({"session_id":"cloud-work","source":"cloud"}),
                )
                .unwrap(),
            );
            let path = app.phone_path_epoch;
            app.on_push(crate::notify::PushEvent::NetworkUnavailable(true), cx);
            app.on_push(crate::notify::PushEvent::NetworkUnavailable(false), cx);
            app.apply_external_sessions("cloud-work".into(), Some("Review first".into()), Some(path), sessions, cx);
            assert_eq!(app.tab_order.len(), 2);
            assert!(!app.drawer_open);
            assert!(app.synced.selected.is_none());
            assert!(app.auto_send.is_none() && app.session.transcript.is_empty());
            assert_eq!(app.composer.read(cx).text(), "Review first");
        });
    }

    #[gpui::test]
    fn unsynced_notification_target_does_not_guess_a_cloud_host(cx: &mut gpui::TestAppContext) {
        cx.update(super::super::init);
        let (view, cx) = cx.add_window_view(super::super::lifecycle_coverage::fixture_app);
        view.update(cx, |app, cx| {
            let tab = app.active_tab;
            app.apply_external_sessions("not-synced-yet".into(), None, None, vec![], cx);
            assert_eq!(app.tab_order, [tab]);
            assert!(app.connection.is_none());
            assert!(app.drawer_open);
            assert!(app.synced.error.as_deref().unwrap().contains("not synced"));
            assert!(app.synced.external_retry.is_some());
        });
    }

    #[test]
    fn refresh_preserves_existing_row_order_and_updates_content() {
        let mut state = State::fixture();
        let mut refreshed = state.sessions.clone();
        refreshed.reverse();
        refreshed[2].title = Some("Updated work".into());
        state.replace_sessions(refreshed);
        assert_eq!(
            state
                .sessions
                .iter()
                .map(|s| s.session_id.as_str())
                .collect::<Vec<_>>(),
            ["local-work", "local-pending", "local-done"]
        );
        assert_eq!(state.sessions[0].label(), "Updated work");
    }

    #[gpui::test]
    fn refresh_and_error_leave_synced_row_bounds_unchanged(cx: &mut gpui::TestAppContext) {
        use super::super::navigation_coverage::{drawer, mount};
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.synced = State::fixture();
            app.synced.selected = None;
            app.synced.commands.clear();
            for i in 0..9 {
                app.synced.sessions.push(serde_json::from_value(serde_json::json!({
                    "session_id": format!("extra-{i}"), "source": "local", "title": format!("Extra {i}")
                })).unwrap());
            }
            app.synced.visible_pages = 1;
            cx.notify();
        });
        drawer(&view, cx);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let overview = cx.debug_bounds("drawer-overview").unwrap();
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: overview.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-70.))),
            touch_phase: gpui::TouchPhase::Moved,
            modifiers: gpui::Modifiers::default(),
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let selectors = [
            "drawer-local-session-local-work",
            "drawer-local-session-local-pending",
            "drawer-local-session-local-done",
        ];
        let before = selectors.map(|s| cx.debug_bounds(s).unwrap());
        for (loading, error) in [(true, None), (false, Some("A long refresh error that should never wrap and move the computer rows below it".to_string())), (false, None)] {
            view.update(cx, |app, cx| {
                app.synced.loading = loading;
                app.synced.error = error;
                cx.notify();
            });
            cx.update(|window, cx| window.draw(cx).clear(cx));
            for (selector, bounds) in selectors.into_iter().zip(before) {
                assert_eq!(cx.debug_bounds(selector).unwrap(), bounds, "{selector} moved during refresh");
            }
            assert!(cx.debug_bounds("transfer-local-work").is_none(), "refresh must not insert continuation controls into unselected rows");
        }
    }

    #[gpui::test]
    fn continuation_controls_hit_test_offline_busy_uncertain_and_completed(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::navigation_coverage::{drawer, mount, tap};
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.synced = State::fixture();
            app.synced.sessions.truncate(1);
            app.synced.sessions[0].last_message_preview = None;
            app.synced.commands.clear();
            app.transfer_input
                .update(cx, |input, cx| input.set_text("Continue fixture", cx));
            cx.notify();
        });
        drawer(&view, cx);
        for state in ["ready", "loading", "submitting", "uncertain", "pending"] {
            view.update(cx, |app, cx| {
                app.synced.loading = state == "loading";
                app.synced.submitting = state == "submitting";
                app.synced.uncertain_submission = state == "uncertain";
                app.synced.commands = if state == "pending" {
                    serde_json::from_value(serde_json::json!([
                        {"command_id":"pending", "kind":"transfer", "session_id":"local-work", "status":"running"}
                    ])).unwrap()
                } else { vec![] };
                cx.notify();
            });
            let (_, feedback) = haptics::capture(|| tap(cx, "transfer-local-work"));
            assert!(
                feedback.is_empty(),
                "offline continuation {state} must not submit"
            );
            view.read_with(cx, |app, cx| {
                assert_eq!(app.tab_order, [0]);
                assert_eq!(app.transfer_input.read(cx).text(), "Continue fixture");
                assert!(app.connection.is_none());
            });
        }
        view.update(cx, |app, cx| {
            app.synced.loading = false;
            app.synced.submitting = false;
            app.synced.uncertain_submission = false;
            app.synced.commands = serde_json::from_value(serde_json::json!([
                {"command_id":"done", "kind":"transfer", "session_id":"local-work", "status":"done", "result_session_id":"cloud-fixture"}
            ])).unwrap();
            cx.notify();
        });
        tap(cx, "open-transfer-local-work");
        view.read_with(cx, |app, _| {
            assert_eq!(app.tab_order.len(), 2);
            assert!(!app.drawer_open);
            assert_eq!(
                app.synced.sessions[0].session_id, "local-work",
                "local original stays intact"
            );
            assert!(app.connection.is_none());
        });
    }

    #[test]
    fn last_seen_is_retained_only_for_known_computer_sessions() {
        let mut state = State::default();
        let mut sessions: Vec<SyncedSession> = serde_json::from_value(serde_json::json!([
            {"session_id":"one","source":"local","live":true},
            {"session_id":"two","source":"local","live":false}
        ]))
        .unwrap();
        state.replace_sessions(sessions.clone());
        let last = state.last_live("one").unwrap();
        assert_eq!(state.last_live("two"), None);
        sessions[0].live = false;
        state.replace_sessions(sessions);
        assert_eq!(state.last_live("one"), Some(last));
        state.replace_sessions(Vec::new());
        assert_eq!(state.last_live("one"), None);
    }

    #[gpui::test]
    fn local_sidebar_discloses_more_and_searches_hidden_sessions(cx: &mut gpui::TestAppContext) {
        cx.update(super::super::init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut app = MobileApp::new_offline(
                super::super::SafeArea {
                    top: 20.,
                    bottom: 0.,
                },
                window,
                cx,
            );
            app.screen = Screen::Chat;
            app.account = Some(Account {
                given_name: None,
                name: None,
                email: Some("preview@example.invalid".into()),
                api_key: "offline-fixture".into(),
                api_base: "https://example.invalid/v1".into(),
            });
            app.device = Some((390., 844.));
            app.drawer_open = true;
            app.drawer_t = 1.;
            app.synced.sessions = (0..42)
                .map(|i| {
                    serde_json::from_value(serde_json::json!({
                "session_id": format!("local-{i}"), "source": "local", "title": format!("Work {i}")
            })).unwrap()
                })
                .collect();
            app
        });
        cx.simulate_resize(gpui::size(px(390.), px(844.)));
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        assert!(cx.debug_bounds("drawer-local-session-local-19").is_some());
        assert!(cx.debug_bounds("drawer-local-session-local-20").is_none());
        // Debug bounds include clipped rows. Scroll the actual overview, not
        // an offscreen debug target, before tapping its disclosure control.
        let overview = cx.debug_bounds("drawer-overview").unwrap();
        let scroll_at = overview.center();
        for _ in 0..60 {
            let more = cx.debug_bounds("drawer-see-more").unwrap();
            if overview.contains(&more.center()) {
                break;
            }
            cx.simulate_event(gpui::ScrollWheelEvent {
                position: scroll_at,
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-60.))),
                touch_phase: gpui::TouchPhase::Moved,
                modifiers: gpui::Modifiers::default(),
            });
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        let more = cx.debug_bounds("drawer-see-more").unwrap();
        assert!(
            overview.contains(&more.center()),
            "disclosure must be inside the actual overview viewport"
        );
        cx.simulate_click(more.center(), gpui::Modifiers::default());
        view.update(cx, |app, _| assert_eq!(app.synced.visible_limit(), 40));
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        assert!(cx.debug_bounds("drawer-local-session-local-39").is_some());
        assert!(cx.debug_bounds("drawer-local-session-local-40").is_none());
        view.update(cx, |app, cx| {
            app.drawer_search
                .update(cx, |input, cx| input.set_text("Work 41", cx));
            cx.notify();
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        assert!(cx.debug_bounds("drawer-local-session-local-41").is_some());
        assert!(cx.debug_bounds("drawer-see-more").is_none());
        let row = cx.debug_bounds("drawer-local-session-local-41").unwrap();
        let overview = cx.debug_bounds("drawer-overview").unwrap();
        assert!(
            overview.contains(&row.center()),
            "filtered session must be reachable in the overview viewport"
        );
        cx.simulate_click(row.center(), gpui::Modifiers::default());
        view.update(cx, |app, _| {
            assert_eq!(app.synced.selected.as_deref(), Some("local-41"));
            assert!(app.is_local_chat());
            assert!(!app.drawer_open);
            assert!(
                !app.local_chat_cloud_failover(&app.session),
                "wait for a successful sync"
            );
        });
    }

    #[gpui::test]
    fn unavailable_continuation_and_refresh_stay_silent(cx: &mut gpui::TestAppContext) {
        cx.update(super::super::init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            MobileApp::new_offline(
                super::super::SafeArea {
                    top: 20.,
                    bottom: 0.,
                },
                window,
                cx,
            )
        });
        view.update(cx, |app, cx| {
            let (_, feedback) = haptics::capture(|| {
                app.continue_synced_in_cloud(cx);
                app.refresh_synced_sessions(cx);
            });
            assert!(feedback.is_empty(), "offline actions stay silent");
            app.offline = false;
            let (_, feedback) = haptics::capture(|| app.continue_synced_in_cloud(cx));
            assert!(feedback.is_empty(), "missing account stays silent");
            app.account = Some(Account {
                given_name: None,
                name: None,
                api_key: "fixture".into(),
                api_base: "http://127.0.0.1:9".into(),
                email: None,
            });
            app.synced = State::fixture();
            let (_, feedback) = haptics::capture(|| app.continue_synced_in_cloud(cx));
            assert!(feedback.is_empty(), "empty continuation stays silent");
            app.transfer_input.update(cx, |input, cx| input.set_text("Keep this draft", cx));
            app.on_push(crate::notify::PushEvent::NetworkUnavailable(true), cx);
            let (_, feedback) = haptics::capture(|| app.continue_synced_in_cloud(cx));
            assert!(feedback.is_empty() && !app.synced.submitting);
            app.on_push(crate::notify::PushEvent::NetworkUnavailable(false), cx);
            assert!(app.synced.submitted_draft.is_none() && !app.synced.uncertain_submission);
            assert_eq!(app.transfer_input.read(cx).text(), "Keep this draft");
            app.synced.submitting = true;
            let (_, feedback) = haptics::capture(|| app.continue_synced_in_cloud(cx));
            assert!(feedback.is_empty(), "busy continuation stays silent");
        });
    }

    #[test]
    fn stale_account_results_are_rejected() {
        let account = Account {
            given_name: None,
            name: None,
            api_key: "key-one".into(),
            api_base: "https://example.test/v1".into(),
            email: None,
        };
        let mut other = account.clone();
        assert!(same_account(Some(&account), &account));
        assert!(!same_account(None, &account));
        other.api_key = "key-two".into();
        assert!(!same_account(Some(&other), &account));
        other = account.clone();
        other.api_base = "https://other.test/v1".into();
        assert!(!same_account(Some(&other), &account));
    }

    #[test]
    fn synced_session_display_title_edit_counts_and_todos() {
        let s: SyncedSession = serde_json::from_value(serde_json::json!({
            "session_id": "session_fox_1764000000000_abcd",
            "source": "local",
            "host": "laptop",
            "live": true,
            "busy": false,
            "transcript_bytes": 48_000,
            "edit_stats": { "added": 12, "removed": 3 },
            "todos": [
                { "id": "a", "content": "x", "status": "completed", "priority": "high" },
                { "id": "b", "content": "y", "status": "pending", "priority": "high" }
            ]
        }))
        .unwrap();
        assert_eq!(s.todo_snapshot().unwrap().todos.len(), 2);
        assert_eq!(s.display_title(), "Fox");
        let e = s.edit_stats.unwrap();
        assert_eq!((e.added, e.removed, e.approximate), (12, 3, false));
        let titled: SyncedSession = serde_json::from_value(serde_json::json!({
            "session_id": "session_fox_1764000000000_abcd",
            "title": "  Fix sidebar  ",
            "source": "local",
            "host": "desktop",
            "live": true,
            "busy": true
        }))
        .unwrap();
        assert_eq!(titled.display_title(), "Fix sidebar");
    }
}

impl MobileApp {
    /// Resolve unknown notification/deep-link targets before opening SSH. A
    /// laptop session ID is not an attachable session on the cloud machine.
    pub(super) fn open_external_session(
        &mut self,
        id: String,
        reply: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.resolve_external_session(id, reply, Some(self.phone_path_epoch), cx);
    }

    fn resolve_external_session(
        &mut self,
        id: String,
        reply: Option<String>,
        send_path: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let Some(account) = self.account.clone() else {
            return;
        };
        self.keep_current_tab();
        self.synced.external_open += 1;
        if !self.synced.external_retry.as_ref().is_some_and(|(old, _)| old == &id) {
            self.synced.lookup_outage = None;
        }
        if self.route_known_local_chat(&id, reply.clone(), cx) {
            self.synced.external_loading = false;
            self.synced.external_retry = None;
            self.synced.lookup_outage = None;
            return;
        }
        let already_open = self.session.session_id.as_deref() == Some(&id)
            || self
                .parked
                .iter()
                .any(|p| p.session.session_id.as_deref() == Some(&id));
        if self.offline || already_open {
            self.synced.external_loading = false;
            self.synced.external_retry = None;
            self.synced.lookup_outage = None;
            self.screen = Screen::Chat;
            self.close_drawer(cx);
            self.open_session_at_path(id, reply, send_path, cx);
            return;
        }
        let generation = self.synced.external_open;
        let origin_tab = self.active_tab;
        let origin_session = self.session.session_id.clone();
        let auth_generation = self.auth_generation;
        self.synced.external_retry = Some((id.clone(), reply.clone()));
        self.screen = Screen::Chat;
        self.drawer_open = true;
        self.synced.external_loading = true;
        self.synced.error = None;
        let request_account = account.clone();
        let request_id = id.clone();
        let task =
            cx.background_spawn(async move { mobile_sync::read_lookup(&request_account, &request_id) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.auth_generation != auth_generation
                    || !same_account(this.account.as_ref(), &account)
                    || this.synced.external_open != generation
                {
                    return;
                }
                this.synced.external_loading = false;
                if !this.external_lookup_origin_current(origin_tab, &origin_session) {
                    this.synced.external_retry = None;
                    this.synced.lookup_outage = None;
                    cx.notify();
                    return;
                }
                match result {
                    Ok(session) => {
                        this.synced.lookup_outage = None;
                        this.synced.external_retry = None;
                        let mut sessions = this.synced.sessions.clone();
                        sessions.retain(|s| s.session_id != id);
                        sessions.push(session);
                        this.apply_external_sessions(id, reply, send_path, sessions, cx);
                    }
                    Err(failure) => {
                        ReadOutage::record(&mut this.synced.lookup_outage, failure);
                        this.fallback_startup_cloud(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn external_lookup_origin_current(&self, tab: u64, session: &Option<String>) -> bool {
        self.active_tab == tab && &self.session.session_id == session
    }

    fn apply_external_sessions(
        &mut self,
        id: String,
        reply: Option<String>,
        send_path: Option<u64>,
        sessions: Vec<SyncedSession>,
        cx: &mut Context<Self>,
    ) {
        let local = sessions
            .iter()
            .find(|s| s.session_id == id && s.can_transfer())
            .cloned();
        let cloud = sessions
            .iter()
            .any(|s| s.session_id == id && s.source == "cloud");
        self.synced.replace_sessions(sessions);
        if let Some(session) = local {
            self.open_local_chat(session, reply, cx);
        } else if cloud {
            self.close_drawer(cx);
            self.open_session_at_path(id, reply, send_path, cx);
        } else {
            self.drawer_open = true;
            self.synced.external_retry = Some((id, reply));
            self.synced.error = Some("Session is not synced yet. Enable mobile sync on its computer, then tap here to retry.".into());
        }
    }

    pub(super) fn begin_startup_local(&mut self, cx: &mut Context<Self>) {
        self.synced.startup_list_pending = true;
        self.prepare_startup_route(cx);
        self.refresh_synced_sessions(cx);
        self.prepare_next_cloud();
    }

    pub(super) fn prepare_next_cloud(&mut self) {
        if self.offline || self.synced.next_cloud.as_ref().is_some_and(|p| p.fresh()) { return; }
        if let Some(account) = &self.account {
            self.synced.next_cloud = super::Config::cloud(account.clone()).prepare_cloud();
        }
    }

    pub(super) fn refresh_synced_sessions(&mut self, cx: &mut Context<Self>) {
        self.request_synced_refresh(false, cx);
    }

    // A live report expires after 45s. The old once-per-launch flag meant a
    // new chat could have no quota data even with a computer still online.
    // Schedule at most one wakeup. Only a still-visible surface renews it.
    pub(super) fn keep_visible_inventory_fresh(&mut self, cx: &mut Context<Self>) {
        if cfg!(test) || self.offline || self.account.is_none() || self.synced.inventory_timer {
            return;
        }
        let period = std::time::Duration::from_secs(30);
        let remaining = self.synced.last_request.map_or(std::time::Duration::ZERO, |at| period.saturating_sub(at.elapsed()));
        if remaining.is_zero() {
            if self.doom_scrolling() {
                self.refresh_agents_status(cx);
                self.refresh_review_cloud();
            }
            self.refresh_connected_limits();
            self.refresh_synced_sessions(cx);
        }
        let delay = if remaining.is_zero() { period } else { remaining };
        let generation = self.auth_generation;
        self.synced.inventory_timer = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                if this.auth_generation == generation {
                    this.synced.inventory_timer = false;
                    cx.notify();
                }
            });
        }).detach();
    }

    pub(super) fn refresh_foreground_layout(&mut self, cx: &mut Context<Self>) {
        self.begin_foreground_route();
        self.prepare_next_cloud();
        // A request which started before suspension may describe a completely
        // different desktop. Its callbacks must not undo a fresher result.
        self.request_synced_refresh(true, cx);
    }

    fn request_synced_refresh(&mut self, foreground: bool, cx: &mut Context<Self>) {
        if self.offline || (self.synced.loading && !foreground) {
            return;
        }
        let Some(account) = self.account.clone() else {
            return;
        };
        self.synced.loading = true;
        self.synced.last_request = Some(std::time::Instant::now());
        self.synced.error = None;
        self.synced.refresh_epoch += 1;
        let epoch = self.synced.refresh_epoch;
        let generation = self.auth_generation;
        if self.waiting_for_layout() {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(STARTUP_DISCOVERY_LIMIT)
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.auth_generation == generation && this.synced.refresh_epoch == epoch {
                        this.fallback_startup_cloud(cx);
                    }
                });
            })
            .detach();
        }
        let request_account = account.clone();
        let task = cx.background_spawn(async move { mobile_sync::read_list(&request_account) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let applied = this.update(cx, |this, cx| {
                this.apply_synced_catalog(&account, generation, epoch, foreground, result, cx)
            });
            if !matches!(applied, Ok(true)) {
                return;
            }
            // Opening a conversation must not wait for the transfer receipts.
            let request_account = account.clone();
            let commands = cx
                .background_spawn(async move { mobile_sync::read_commands(&request_account) })
                .await;
            this.update(cx, |this, cx| {
                this.complete_synced_commands(&account, generation, epoch, commands, cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn continue_synced_in_cloud(&mut self, cx: &mut Context<Self>) {
        if self.offline || self.phone_offline() {
            return;
        }
        if self.synced.loading
            || self.synced.submitting
            || self.synced.uncertain_submission
            || self.synced.polling.is_some()
        {
            return;
        }
        let Some(account) = self.account.clone() else {
            return;
        };
        let Some(session) = self
            .synced
            .sessions
            .iter()
            .find(|s| Some(&s.session_id) == self.synced.selected.as_ref())
            .cloned()
        else {
            return;
        };
        if !self.copy_available(&session) {
            return;
        }
        let draft = self.transfer_input.read(cx).text().to_string();
        if draft.trim().is_empty() {
            return;
        }
        self.start_explicit_copy(account, session, draft, cx);
    }

    /// Continue a synced session that has no live computer receiver.
    pub(in crate::app) fn submit_local_chat_cloud_failover(
        &mut self,
        session: SyncedSession,
        text: String,
        cx: &mut Context<Self>,
    ) {
        if self.offline || self.phone_offline() || self.synced.submitting || self.synced.uncertain_submission
            || self.synced.known_serverless(&session)
            || !self.local_chat_cloud_failover(&self.session)
            || self.session.session_id.as_ref() != Some(&session.session_id)
            || !self.computer_session(self.active_tab).is_some_and(|s| {
                s.session_id == session.session_id && s.host == session.host && !s.live
            })
        {
            return;
        }
        let Some(account) = self.account.clone() else {
            return;
        };
        if self.local_transfer_in_flight(&session.session_id) {
            return;
        }
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.session.error_banner = None;
        self.synced.submitted_chat = Some((self.active_tab, session.host.clone()));
        self.start_cloud_transfer(account, session, text, false, cx);
    }

    fn copy_available(&self, session: &SyncedSession) -> bool {
        if !session.can_transfer() || self.local_transfer_in_flight(&session.session_id)
            || self.synced.uncertain_submission || self.synced.submitting || self.synced.polling.is_some()
            || self.synced.chats.keys().any(|&tab| {
                self.computer_session(tab).is_some_and(|s| s.session_id == session.session_id)
                    && self.pending_computer_delivery(tab)
            })
        {
            return false;
        }
        !self.synced.known_serverless(session) || self.native_copy_check(session).is_some()
    }

    fn start_explicit_copy(&mut self, account: Account, session: SyncedSession, text: String, cx: &mut Context<Self>) {
        if !self.synced.known_serverless(&session) {
            // Older servers retain their existing protocol. An unknown row
            // can never opt into copying a hosted session by mistake.
            self.start_cloud_transfer(account, session, text, false, cx);
            return;
        }
        let Some(check) = self.native_copy_check(&session) else {
            self.synced.fork_editor = None;
            self.toast("Wait for this chat to finish syncing");
            return;
        };
        let editor = self.synced.fork_editor;
        let generation = self.auth_generation;
        self.synced.submitting = true;
        self.synced.submitted_draft = Some((session.session_id.clone(), text.clone()));
        let task = cx.background_spawn(async move { (check.verify(), check) });
        cx.spawn(async move |this, cx| {
            let (verified, check) = task.await;
            let _ = this.update(cx, |app, cx| {
                if !app.synced_request_current(&account, generation) { return; }
                app.synced.submitting = false;
                app.synced.submitted_draft = None;
                let same_input = if let Some(editor) = editor {
                    app.shortcut_input().is_some_and(|input| {
                        input.entity_id() == editor && input.read(cx).text().trim() == text
                    })
                } else {
                    app.drawer_open && app.synced.selected.as_ref() == Some(&session.session_id)
                        && app.transfer_input.read(cx).text() == text
                };
                if !verified || !same_input || !check.current(app) || !app.copy_available(&session) {
                    app.synced.fork_editor = None;
                    app.toast("Couldn’t verify this chat. No copy was made.");
                    cx.notify();
                    return;
                }
                app.start_cloud_transfer(account, session, text, true, cx);
            });
        }).detach();
        cx.notify();
    }

    fn record_cloud_transfer(&mut self, session: &SyncedSession, text: &str) {
        self.synced.submitting = true;
        self.synced.submitted_draft = Some((session.session_id.clone(), text.to_owned()));
        // A fork sends its first prompt to a new chat, not the original one.
        if self.synced.fork_editor.is_none() && !self.synced.known_serverless(session) {
            self.prompt_returns_to_inbox(Self::computer_review_id(session));
        }
    }

    fn start_cloud_transfer(
        &mut self,
        account: Account,
        session: SyncedSession,
        text: String,
        explicit_copy: bool,
        cx: &mut Context<Self>,
    ) {
        self.record_cloud_transfer(&session, &text);
        let generation = self.auth_generation;
        haptics::play(Haptic::Light);
        self.synced.error = None;
        let request_account = account.clone();
        let task = cx.background_spawn(async move {
            if explicit_copy {
                mobile_sync::explicit_copy(&request_account, &session, &text)
            } else {
                mobile_sync::transfer(&request_account, &session, &text)
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.complete_synced_transfer(&account, generation, result, cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn synced_request_current(&self, account: &Account, generation: u64) -> bool {
        generation == self.auth_generation && same_account(self.account.as_ref(), account)
    }

    pub(super) fn apply_synced_catalog(
        &mut self,
        account: &Account,
        generation: u64,
        epoch: u64,
        foreground: bool,
        result: Result<Vec<SyncedSession>, mobile_sync::ReadFailure>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.synced_request_current(account, generation) || self.synced.refresh_epoch != epoch {
            return false;
        }
        let sessions = match result {
            Ok(sessions) => sessions,
            Err(failure) => {
                self.synced.loading = false;
                ReadOutage::record(&mut self.synced.catalog_outage, failure);
                self.fallback_startup_cloud(cx);
                cx.notify();
                return false;
            }
        };
        self.synced.catalog_outage = None;
        // Keep the initial non-niri behavior, but discover newly positioned
        // clients on each fresh list. A closed phone tab stays dismissed until
        // explicitly reopened or a later laptop focus event targets it.
        let first = std::mem::take(&mut self.synced.startup_list_pending);
        let mut reopened = false;
        // Empty live reports may still carry computer-wide account limits.
        // Keep the inventory for those, but never create tabs for them.
        for session in sessions.iter().filter(|s| s.has_history()) {
            let layout = session.live_layout();
            if let Some(at) = layout.and_then(|p| p.focused_at_ms) {
                reopened |= self.synced.layout.history.refocused(&session.session_id, at);
            }
            if layout.is_some() || self.remembered_computer(session) {
                self.seed_startup_local(session, cx);
            }
        }
        if reopened {
            self.save_tab_history();
        }
        if first {
            for session in sessions
                .iter()
                .filter(|s| s.has_history() && s.can_message() && s.live_layout().is_none())
            {
                self.seed_startup_local(session, cx);
            }
        }
        self.refresh_laptop_tiles(&sessions);
        self.synced.replace_sessions(sessions);
        self.route_fresh_layout(foreground, cx);
        self.mirror_laptop_closes(foreground, cx);
        self.refresh_map_windows(cx);
        // Moving a window changes its Live Activity tile even when there is
        // no new agent text. The activity cache suppresses identical updates.
        if !self.offline && self.agents_status.is_some() {
            self.sync_live_activity();
        }
        cx.notify();
        true
    }

    #[cfg(test)]
    fn complete_synced_refresh(
        &mut self,
        account: &Account,
        generation: u64,
        result: Result<(Vec<SyncedSession>, Result<Vec<Command>, String>), String>,
        cx: &mut Context<Self>,
    ) {
        let epoch = self.synced.refresh_epoch;
        let (sessions, commands) = match result {
            Ok((sessions, commands)) => (Ok(sessions), commands),
            Err(error) => (Err(error), Ok(vec![])),
        };
        let unavailable = |_| mobile_sync::ReadFailure::Unreachable;
        if self.apply_synced_catalog(account, generation, epoch, false, sessions.map_err(unavailable), cx) {
            self.complete_synced_commands(account, generation, epoch, commands.map_err(unavailable), cx);
        }
    }

    fn complete_synced_commands(
        &mut self,
        account: &Account,
        generation: u64,
        epoch: u64,
        result: Result<Vec<Command>, mobile_sync::ReadFailure>,
        cx: &mut Context<Self>,
    ) {
        if !self.synced_request_current(account, generation) || self.synced.refresh_epoch != epoch {
            return;
        }
        self.synced.loading = false;
        match result {
            Ok(mut commands) => {
                self.synced.commands_outage = None;
                // A list request can predate a successful copy POST. A stale
                // inventory cannot drop the source's pending-delivery gate.
                if let Some(previous) = self.synced.commands.iter().find(|command| {
                    self.synced.polling.as_ref() == Some(&command.command_id)
                        && command.kind == "transfer"
                        && matches!(command.status.as_str(), "queued" | "running")
                }) && !commands.iter().any(|c| c.command_id == previous.command_id
                    && c.kind == previous.kind && c.session_id == previous.session_id
                    && matches!(c.status.as_str(), "queued" | "running" | "failed" | "done"))
                {
                    commands.insert(0, previous.clone());
                }
                // A command list cannot correlate a lost POST with an unknown
                // receipt ID. Another client may submit the same source. Only
                // the exact known command may release the duplicate guard.
                if self.synced.uncertain_submission {
                    let reconciled =
                        self.synced
                            .uncertain_command
                            .as_ref()
                            .is_some_and(|(id, source)| {
                                commands.iter().any(|c| {
                                    &c.command_id == id
                                        && c.kind == "transfer"
                                        && c.session_id.as_ref() == Some(source)
                                        && (c.status == "failed" || c.destination(source).is_ok())
                                })
                            });
                    self.synced.uncertain_submission = !reconciled;
                    if reconciled {
                        self.synced.submitted_draft = None;
                        self.synced.uncertain_command = None;
                    } else {
                        self.synced.error = Some("Could not confirm whether cloud continuation was accepted. Retry refresh, not submission.".into());
                    }
                }
                self.synced.commands = commands;
                if let Some(command) = self
                    .synced
                    .commands
                    .iter()
                    .find(|c| {
                        c.kind == "transfer" && matches!(c.status.as_str(), "queued" | "running")
                    })
                    .cloned()
                {
                    self.poll_transfer(command, account.clone(), cx);
                }
            }
            Err(failure) => { ReadOutage::record(&mut self.synced.commands_outage, failure); }
        }
        cx.notify();
    }

    fn complete_synced_transfer(
        &mut self,
        account: &Account,
        generation: u64,
        result: Result<Command, String>,
        cx: &mut Context<Self>,
    ) {
        if !self.synced_request_current(account, generation) {
            return;
        }
        self.synced.submitting = false;
        let submitted_draft = self.synced.submitted_draft.take();
        let submitted_chat = self.synced.submitted_chat.take();
        let fork_editor = self.synced.fork_editor.take();
        match result {
            Ok(command) => {
                if let Some(editor) = fork_editor {
                    if self.shortcut_input().is_some_and(|input| input.entity_id() == editor
                        && submitted_draft.as_ref().is_some_and(|(_, text)| input.read(cx).text().trim() == text)) {
                        self.dismiss_shortcut(cx);
                    }
                } else if let Some((source, text)) = submitted_draft.as_ref() {
                    if submitted_chat.is_none()
                        && self.synced.selected.as_deref() == Some(source.as_str())
                        && self.transfer_input.read(cx).text() == *text
                    {
                        self.transfer_input
                            .update(cx, |input, cx| input.set_text("", cx));
                    }
                    if let Some((tab, host)) = submitted_chat
                        && self.active_tab == tab
                        && self.computer_session(tab).is_some_and(|s| s.host == host && s.session_id == *source)
                        && self.session.session_id.as_deref() == Some(source.as_str())
                        && self.composer.read(cx).text().trim() == text.trim()
                    {
                        self.composer.update(cx, |input, cx| input.set_text("", cx));
                        self.feel_sent();
                    }
                }
                self.synced.commands.insert(0, command.clone());
                self.poll_transfer(command, account.clone(), cx);
            }
            Err(error) => {
                // A lost response may have enqueued successfully. Reconcile before retrying.
                haptics::play(Haptic::Error);
                if fork_editor.is_some() {
                    self.toast("Check Cloud sessions before retrying");
                }
                self.synced.submitted_draft = submitted_draft;
                self.synced.uncertain_submission = true;
                self.synced.error = Some(format!("{error}. Refresh sessions before retrying."));
                self.refresh_synced_sessions(cx);
            }
        }
        cx.notify();
    }

    fn complete_transfer_poll(
        &mut self,
        account: &Account,
        generation: u64,
        id: &str,
        source: &str,
        result: Result<Command, mobile_sync::ReadFailure>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.synced_request_current(account, generation)
            || self.synced.polling.as_deref() != Some(id)
        {
            return true;
        }
        let result = match result {
            Ok(command) => {
                self.synced.transfer_outage = None;
                if command.command_id != id
                    || command.kind != "transfer"
                    || command.session_id.as_deref() != Some(source)
                {
                    self.synced.polling = None;
                    self.synced.uncertain_submission = true;
                    self.synced.uncertain_command = Some((id.into(), source.into()));
                    self.synced.error = Some(
                        "Cloud continuation returned a different command, session or kind".into(),
                    );
                    cx.notify();
                    return true;
                }
                self.synced
                    .commands
                    .retain(|c| c.command_id != command.command_id);
                self.synced.commands.insert(0, command.clone());
                command.destination(source)
            }
            Err(failure) => {
                if ReadOutage::record(&mut self.synced.transfer_outage, failure) {
                    cx.notify();
                }
                return false;
            }
        };
        match result {
            Ok(None) => {
                self.synced.error = None;
                cx.notify();
                false
            }
            Ok(Some(destination)) => {
                self.synced.polling = None;
                self.synced.error = None;
                let active_source = self.session.session_id.as_deref() == Some(source)
                    && !self.synced.hosted.contains_key(source)
                    && (!self.drawer_open || self.synced.selected.as_deref() == Some(source));
                if active_source {
                    self.synced.selected = None;
                    self.screen = Screen::Chat;
                    self.drawer_open_session(destination, cx);
                } else {
                    haptics::play(Haptic::Success);
                }
                cx.notify();
                true
            }
            Err(error) => {
                self.synced.polling = None;
                // A malformed terminal response is not evidence that the
                // transfer failed. Keep duplicate submissions blocked.
                self.synced.uncertain_submission = self
                    .synced
                    .commands
                    .first()
                    .is_some_and(|c| c.status != "failed");
                self.synced.uncertain_command = self
                    .synced
                    .uncertain_submission
                    .then(|| (id.into(), source.into()));
                haptics::play(Haptic::Error);
                self.synced.error = Some(error);
                cx.notify();
                true
            }
        }
    }

    fn poll_transfer(&mut self, command: Command, account: Account, cx: &mut Context<Self>) {
        if self.offline {
            return;
        }
        if self.synced.polling.is_some() {
            return;
        }
        let Some(source) = command.session_id.clone() else {
            return;
        };
        let id = command.command_id;
        self.synced.transfer_outage = None;
        self.synced.polling = Some(id.clone());
        let generation = self.auth_generation;
        cx.spawn(async move |this, cx| {
            // Polling resumes from the account's command list after reopening the app.
            for _ in 0..1800 {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                let active = this
                    .update(cx, |this, _| {
                        this.synced_request_current(&account, generation)
                            && this.synced.polling.as_deref() == Some(&id)
                    })
                    .unwrap_or(false);
                if !active {
                    return;
                }
                let a = account.clone();
                let command_id = id.clone();
                let result = cx
                    .background_spawn(async move { mobile_sync::read_command(&a, &command_id) })
                    .await;
                let stop = this
                    .update(cx, |this, cx| {
                        this.complete_transfer_poll(&account, generation, &id, &source, result, cx)
                    })
                    .unwrap_or(true);
                if stop {
                    return;
                }
            }
            this.update(cx, |this, cx| {
                if this.synced_request_current(&account, generation)
                    && this.synced.polling.as_deref() == Some(&id)
                {
                    this.synced.polling = None;
                    this.synced.transfer_outage = None;
                    this.synced.error = Some(
                        "Cloud continuation is still pending. Refresh to check its status.".into(),
                    );
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn drawer_issue(&self) -> Option<Notice> {
        self.phone_notice()
            .or_else(|| self.synced.lookup_outage.filter(|_| self.synced.external_retry.is_some()).map(Notice::from))
            .or_else(|| self.synced.transfer_outage.map(ReadOutage::receipt_notice))
            .or_else(|| self.synced.catalog_outage.or(self.synced.commands_outage).map(Notice::from))
    }

    /// Refresh feedback sits outside the scrolling rows so it cannot displace
    /// a session under the user's finger. Failed external opens remain tappable.
    pub(super) fn drawer_sync_status(
        &self,
        t: &Theme,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let issue = self.drawer_issue();
        let owner = (self.auth_generation, self.synced.external_open);
        let retry = self.synced.external_retry.is_some() && !self.synced.external_loading && !self.phone_offline();
        let delayed = issue.is_none() && (self.synced.loading || self.synced.external_loading)
            && super::connection_feedback::slow_wait(
                SharedString::from(format!("sync-wait-{}-{}-{}", self.auth_generation, self.synced.refresh_epoch, self.synced.external_open)),
                window, cx,
            );
        let mut size = crate::system::fs(12.);
        let status = if let Some(issue) = issue {
            issue.schedule("drawer-outage", window, cx);
            let (title, fitted) = issue.fitted_title(self.drawer_width() - 36., 12.);
            size = px(fitted);
            title
        } else if let Some(error) = self.synced.error.clone() {
            error
        } else if delayed {
            "Sync is taking longer than usual".into()
        } else if self.synced.external_loading {
            "Finding notification's session…".into()
        } else if self.synced.loading {
            if self.synced.sessions.is_empty() {
                "Loading synced sessions…".into()
            } else {
                "Refreshing synced sessions…".into()
            }
        } else {
            String::new()
        };
        (!status.is_empty()).then(|| {
            let spoken = issue.map_or_else(|| status.clone(), Notice::spoken_title);
            div()
                .id("drawer-local-status")
                .debug_selector(|| "drawer-local-status".into())
                .aria_label(if retry { format!("{spoken}. Tap to retry opening this session.") } else { spoken })
                .role(if retry { gpui::Role::Button } else { gpui::Role::Status })
                .when(retry, |d| d
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if owner == (this.auth_generation, this.synced.external_open)
                            && !this.synced.external_loading && !this.phone_offline()
                            && let Some((id, reply)) = this.synced.external_retry.clone()
                        {
                            this.resolve_external_session(id, reply, None, cx);
                        }
                    })))
                .flex_none()
                .flex().flex_col().justify_center()
                .min_h(px(if retry { 44. } else { 20. }))
                .mx(px(16.))
                .text_size(size)
                .text_color(
                    if self
                        .synced
                        .error
                        .as_deref()
                        .is_some_and(|e| e != mobile_sync::SYNC_UNAVAILABLE) || issue.is_some()
                    {
                        t.error
                    } else if delayed {
                        t.warning
                    } else {
                        t.text_muted
                    },
                )
                .child(div().truncate().child(status))
                .when(retry, |d| d.child(super::label("Tap to retry", t.text, 11.)))
                .into_any_element()
        })
    }

    pub(super) fn drawer_continuation(
        &self,
        session: &SyncedSession,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let sid = &session.session_id;
        let hosted = self.synced.known_serverless(session);
        let native = hosted.then(|| self.tab_order.iter().find_map(|&tab| {
            let state = self.tab_session(tab)?;
            (state.session_id.as_ref() == Some(sid)).then(|| self.native_status_for(state)).flatten()
        })).flatten();
        let selected = self.synced.selected.as_ref() == Some(sid) && (!session.can_message() || native.is_some());
        let latest = self
            .synced
            .commands
            .iter()
            .find(|c| c.kind == "transfer" && c.session_id.as_ref() == Some(sid));
        let destination = latest.and_then(|c| c.destination(sid).ok().flatten());
        let pending = (selected && (self.synced.submitting || self.synced.uncertain_submission))
            || latest.is_some_and(|c| matches!(c.status.as_str(), "queued" | "running"));
        if !selected
            && !pending
            && destination.is_none()
            && !latest.is_some_and(|c| c.status == "failed")
        {
            return None;
        }
        let mut row = div().flex_none().px(px(18.)).flex().flex_col().gap(px(4.));
        // Keep the list dense. Selecting a continuation reveals its preview.
        if let Some(preview) = session.last_message_preview.as_ref().filter(|_| selected && !hosted) {
            row = row.child(
                div()
                    .max_h(px(60.))
                    .overflow_hidden()
                    .text_size(crate::system::fs(12.))
                    .text_color(t.text_secondary)
                    .child(preview.clone()),
            );
        }
        if let Some(destination) = destination {
            row = row.child(
                div()
                    .id(SharedString::from(format!("open-transfer-{sid}")))
                    .debug_selector({
                        let sid = sid.clone();
                        move || format!("open-transfer-{sid}")
                    })
                    .a11y_text_button()
                    .min_h(px(28.))
                    .text_size(crate::system::fs(12.))
                    .cursor_pointer()
                    .text_color(t.accent)
                    .child(if hosted { "Open Cloud copy" } else { "Open cloud continuation" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.screen = Screen::Chat;
                        this.drawer_open_session(destination.clone(), cx);
                    })),
            );
        }
        if let Some(command) = latest.filter(|c| c.status == "failed") {
            row = row.child(
                div()
                    .text_size(crate::system::fs(12.))
                    .text_color(t.error)
                    .child(
                        command
                            .error
                            .clone()
                            .unwrap_or_else(|| "Cloud continuation failed. You can retry.".into()),
                    ),
            );
        }
        let offer_copy = selected && (!hosted || self.copy_available(session));
        if selected {
            row = row.child(
                div()
                    .text_size(crate::system::fs(12.))
                    .text_color(t.text_muted)
                    .child(if hosted {
                        native.map_or("Checking serverless chat…", |status| status.label())
                    } else { "Synced conversation · read-only on this phone" }),
            );
        }
        if offer_copy {
            // Transcript content belongs in the shared chat viewport, not
            // flattened into the narrow session drawer. The row opens that
            // read-only view, while continuation stays an explicit action.
            row = row.child(div().text_size(crate::system::fs(12.)).text_color(t.text_secondary).child(if hosted {
                "Optional: copy the last computer sync into a separate Cloud chat. Newer replies may be missing. Files and running tools stay where they are."
            } else { "Creates a new cloud session from synced text. Local files and running tools are not moved. The original stays intact." }))
            .child(self.transfer_input.clone());
        }
        if offer_copy || pending {
            let sid = sid.clone();
            row = row.child(
                div()
                    .id(SharedString::from(format!("transfer-{sid}")))
                    .debug_selector({
                        let sid = sid.clone();
                        move || format!("transfer-{sid}")
                    })
                    .a11y_text_button()
                    .min_h(px(if selected { 44. } else { 26. }))
                    .text_size(crate::system::fs(12.))
                    .cursor_pointer()
                    .text_color(if pending || self.phone_offline() { t.text_muted } else { t.accent })
                    .child(if hosted && pending {
                        "Checking Cloud copy…"
                    } else if hosted {
                        "Create Cloud copy"
                    } else if pending {
                        "Continuing in cloud…"
                    } else {
                        "Continue in cloud"
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if pending || this.synced.loading || this.phone_offline() {
                            return;
                        }
                        if this.synced.selected.as_ref() == Some(&sid) {
                            this.continue_synced_in_cloud(cx);
                        } else {
                            this.synced.selected = Some(sid.clone());
                            haptics::play(Haptic::Selection);
                            this.transfer_input
                                .update(cx, |input, cx| input.set_text("", cx));
                        }
                        cx.notify();
                    })),
            );
        }
        Some(row.into_any_element())
    }
}
