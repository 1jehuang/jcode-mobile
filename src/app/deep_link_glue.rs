//! Glue between `ios_ext` and the app: deep links open sessions, and the
//! Live Activity mirrors the account's busy sessions.

use futures::StreamExt;
use gpui::Context;

use super::MobileApp;
use crate::ios_ext::{self, DeepLink};

#[cfg(test)]
mod tests {
    use super::*;
    use jcode_mobile_core::ConnectionPhase;
    use crate::app::{init, lifecycle_coverage::fixture_app};
    use gpui::TestAppContext;

    #[gpui::test]
    fn activity_follows_live_computer_not_focus_or_transcript_state(cx: &mut TestAppContext) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(fixture_app);
        view.update(cx, |app, cx| {
            let inventory = |column, live| serde_json::from_value(serde_json::json!([{
                "session_id":"build", "source":"local", "host":"Laptop", "live":live,
                "layout":{"output":1,"workspace":2,"column":column,"row":2,
                          "active":true,"focused":false,"focused_at_ms":1}
            }])).unwrap();
            app.synced.replace_sessions(inventory(3, true));
            assert!(app.route_known_local_chat("build", None, cx));
            app.agents_status = Some(serde_json::from_value(serde_json::json!({
                "running":0,"waiting":1,"errored":0,
                "items":[{"id":"build","title":"Build","origin":"Laptop","state":"waiting"}]
            })).unwrap());
            let now = (app.synced.last_live("build").unwrap() / 1000) as i64;
            let before = app.activity_snapshot(now);
            let item = &before.items[0];
            assert_eq!(item.state, jcode_mobile_core::agents::AgentState::Waiting);
            assert_eq!(serde_json::to_value(item.position).unwrap(),
                serde_json::json!({"output":1,"workspace":2,"column":3,"row":2}));
            assert!(app.activity_snapshot(now + 46).items[0].position.is_none());
            app.synced.replace_sessions(inventory(1, true));
            let now = (app.synced.last_live("build").unwrap() / 1000) as i64;
            let moved = app.activity_snapshot(now);
            assert!(!before.same_content(&moved));
            assert_eq!(moved.items[0].position.unwrap().column.get(), 1);
            app.agents_status.as_mut().unwrap().items[0].origin = Some("Cloud".into());
            assert!(app.activity_snapshot(now).items[0].position.is_none());
            app.agents_status = Some(moved);
            app.synced.replace_sessions(inventory(1, false));
            assert!(app.activity_snapshot(now).items[0].position.is_none());
            app.synced.replace_sessions(vec![]);
            assert!(app.activity_snapshot(now).items[0].position.is_some());
            for at in [now - 1, now + 46] {
                assert!(app.activity_snapshot(at).items[0].position.is_none());
            }
        });
    }

    #[test]
    fn offline_parser_fixtures_do_not_install_global_url_channels() {
        for (url, expected) in [
            ("jcode://new/", Some(DeepLink::NewSession { prompt: None })),
            (
                "jcode://ask?text=%20hello+%E2%9C%93%20&unused=x",
                Some(DeepLink::NewSession {
                    prompt: Some("hello ✓".into()),
                }),
            ),
            (
                "jcode://new?text=%20%20",
                Some(DeepLink::NewSession { prompt: None }),
            ),
            (
                "jcode://new?text=literal%ZZ%",
                Some(DeepLink::NewSession {
                    prompt: Some("literal%ZZ%".into()),
                }),
            ),
            (
                "jcode://session/fixture%2Done/",
                Some(DeepLink::OpenSession {
                    session_id: "fixture-one".into(),
                }),
            ),
            ("jcode://session/", None),
            ("https://fixture.invalid/session/one", None),
            ("jcode://unknown", None),
        ] {
            assert_eq!(ios_ext::parse(url), expected, "{url}");
        }
    }

    #[gpui::test]
    fn cold_signed_out_links_never_queue_prompts_or_create_tabs(cx: &mut TestAppContext) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(fixture_app);
        view.update(cx, |app, cx| {
            app.sign_out(cx);
            let tab = app.active_tab;
            for url in [
                "jcode://new?text=not-authorized",
                "jcode://draft?text=not-authorized",
                "jcode://session/unknown",
                "jcode://new",
            ] {
                app.on_deep_link(ios_ext::parse(url).unwrap(), cx);
                assert_eq!(app.active_tab, tab);
                assert_eq!(app.tab_order, vec![tab]);
                assert!(app.auto_send.is_none());
                assert!(app.connection.is_none());
            }
        });
    }

    #[gpui::test]
    fn shared_draft_route_never_sends_on_connection_and_preserves_other_tab(cx: &mut TestAppContext) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(fixture_app);
        view.update(cx, |app, cx| {
            let original = app.active_tab;
            app.composer.update(cx, |input, cx| input.set_text("Unrelated draft", cx));
            app.auto_send = Some("original pending request".into());
            let shared = " Shared text ✓\nhttps://example.invalid/?q=a&b=c ";
            let link = ios_ext::parse("jcode://draft?text=%20Shared+text+%E2%9C%93%0Ahttps%3A%2F%2Fexample.invalid%2F%3Fq%3Da%26b%3Dc%20").unwrap();
            app.on_deep_link(link, cx);
            let draft_tab = app.active_tab;
            assert_ne!(draft_tab, original);
            assert_eq!(app.composer.read(cx).text(), shared);
            assert!(app.auto_send.is_none() && app.connection.is_none());
            app.session.phase = ConnectionPhase::Connected;
            app.session.session_id = Some("draft-only-fixture".into());
            app.flush_pending_send(cx);
            assert!(app.session.transcript.is_empty(), "connection must not submit shared content");
            assert_eq!(app.composer.read(cx).text(), shared);
            app.focus_tab(original, cx);
            assert_eq!(app.composer.read(cx).text(), "Unrelated draft");
            assert_eq!(app.auto_send.as_deref(), Some("original pending request"));
            app.focus_tab(draft_tab, cx);
            assert!(app.auto_send.is_none());
            assert_eq!(app.composer.read(cx).text(), shared);
            // Legacy user-invoked new/ask links retain their existing contract.
            app.on_deep_link(ios_ext::parse("jcode://new?text=explicit+request").unwrap(), cx);
            assert_eq!(app.auto_send.as_deref(), Some("explicit request"));
            app.on_push(crate::notify::PushEvent::NetworkUnavailable(true), cx);
            app.on_deep_link(ios_ext::parse("jcode://ask?text=review+first").unwrap(), cx);
            app.on_push(crate::notify::PushEvent::NetworkUnavailable(false), cx);
            app.session.phase = ConnectionPhase::Connected;
            app.session.session_id = Some("later".into());
            app.flush_pending_send(cx);
            assert!(app.session.transcript.is_empty() && app.auto_send.is_none());
            assert_eq!(app.composer.read(cx).text(), "review first");
        });
    }

    #[gpui::test]
    fn warm_links_reuse_active_and_parked_sessions_and_replace_pending_prompt(
        cx: &mut TestAppContext,
    ) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(fixture_app);
        view.update(cx, |app, cx| {
            let first = app.active_tab;
            app.session.session_id = Some("fixture-one".into());
            app.composer
                .update(cx, |input, cx| input.set_text("saved original", cx));
            app.on_deep_link(ios_ext::parse("jcode://session/fixture-one").unwrap(), cx);
            assert_eq!(app.active_tab, first);
            assert!(app.parked.is_empty());
            app.on_deep_link(
                ios_ext::parse("jcode://ask?text=queued+prompt").unwrap(),
                cx,
            );
            let second = app.active_tab;
            assert_ne!(second, first);
            assert_eq!(app.auto_send.as_deref(), Some("queued prompt"));
            assert!(app.composer.read(cx).text().is_empty());
            assert!(
                app.connection.is_none(),
                "offline dispatch never starts a connection"
            );
            app.on_deep_link(ios_ext::parse("jcode://new").unwrap(), cx);
            assert!(
                app.auto_send.is_none(),
                "plain new must not inherit a previous prompt"
            );
            app.on_deep_link(ios_ext::parse("jcode://session/fixture-one").unwrap(), cx);
            assert_eq!(app.active_tab, first);
            assert_eq!(app.composer.read(cx).text(), "saved original");
            let count = app.tab_order.len();
            app.on_deep_link(ios_ext::parse("jcode://session/fixture-one").unwrap(), cx);
            assert_eq!(
                app.tab_order.len(),
                count,
                "warm repeated links must not duplicate tabs"
            );
            app.on_deep_link(ios_ext::parse("jcode://session/not-open").unwrap(), cx);
            assert_eq!(app.tab_order.len(), count + 1);
            assert!(app.connection.is_none());
        });
    }
}

impl MobileApp {
    pub(super) fn install_deep_links(&mut self, cx: &mut Context<Self>) {
        let mut rx = ios_ext::install();
        cx.spawn(async move |this, cx| {
            while let Some(link) = rx.next().await {
                if this
                    .update(cx, |this, cx| this.on_deep_link(link, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn on_deep_link(&mut self, link: DeepLink, cx: &mut Context<Self>) {
        // External share contents and requested prompts can contain secrets.
        log::info!("deep link: {}", match &link {
            DeepLink::OpenSession { .. } => "session",
            DeepLink::NewSession { .. } => "new",
            DeepLink::NewDraft { .. } => "draft",
        });
        match link {
            DeepLink::OpenSession { session_id } => self.open_external_session(session_id, None, cx),
            DeepLink::NewDraft { text } => {
                if self.account.is_none() { return; }
                self.new_cloud_tab(super::Workspace::Discover, cx);
                // A share must never become a request merely by connecting.
                // Keep the original/parked tab's draft untouched.
                self.auto_send = None;
                self.composer.update(cx, |input, cx| input.set_text(text, cx));
                cx.notify();
            }
            DeepLink::NewSession { prompt } => {
                if self.account.is_none() {
                    return;
                }
                self.new_cloud_tab(super::Workspace::Discover, cx);
                // A prompt opened without a phone path is a draft, not a
                // request to send in the background when the path returns.
                if self.phone_offline() {
                    self.composer.update(cx, |input, cx| input.set_text(prompt.unwrap_or_default(), cx));
                } else {
                    self.queue_external_prompt(prompt);
                }
            }
        }
    }

    #[cfg(any(test, target_os = "android"))]
    pub(super) fn turn_keepalive_busy(&self) -> bool {
        !self.offline && self.account.is_some()
            && (self.session.is_processing || self.parked.iter().any(|p| !p.lazy_startup && p.session.is_processing))
    }

    pub(super) fn sync_turn_keepalive(&self) {
        #[cfg(target_os = "android")]
        crate::notify::keep_alive(self.turn_keepalive_busy());
    }

    /// Show every agent on the account in the single Live Activity: the
    /// Worker's account-wide view, corrected by this app's open tabs.
    pub(super) fn sync_live_activity(&self) {
        // This runs for both active and parked connection batches. Account-wide
        // discovery rows are never evidence that this process owns a busy turn.
        self.sync_turn_keepalive();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or_default();
        ios_ext::sync_live(&self.activity_snapshot(now));
    }

    fn activity_snapshot(&self, now: i64) -> jcode_mobile_core::agents::AgentsState {
        // A mirrored computer transcript isn't a local socket. In particular,
        // it can look idle while its agent is waiting for the user's answer.
        let local: Vec<_> = std::iter::once((self.active_tab, &self.session))
            .chain(self.parked.iter().filter(|p| !p.lazy_startup).map(|p| (p.id, &p.session)))
            .filter(|(tab, _)| self.computer_session(*tab).is_none())
            .filter_map(|(_, s)| ios_ext::local_agent(s))
            .collect();
        let mut merged = jcode_mobile_core::agents::merge(self.agents_status.as_ref(), &local, now);
        let fresh = |timestamp: i64| (0..=45).contains(&now.saturating_sub(timestamp));
        // Use the same live-only mapping as the tab strip. Never place a
        // Cloud continuation at its old computer's coordinates. Preserve the
        // Worker's position if the paged inventory hasn't reached that ID.
        for item in &mut merged.items {
            if item.origin.as_deref().is_some_and(|s| s.trim().eq_ignore_ascii_case("Cloud"))
                || local.iter().any(|a| a.id == item.id)
            {
                item.position = None;
            } else if let Some(session) = self.synced.sessions.iter().find(|s| s.session_id == item.id) {
                item.position = session.live_layout()
                    .filter(|_| self.synced.last_live(&item.id).is_some_and(|ms| fresh((ms / 1000) as i64)))
                    .map(Into::into);
            } else if !self.agents_status.as_ref().is_some_and(|s| fresh(s.updated_at)) {
                item.position = None;
            }
        }
        merged
    }
}
