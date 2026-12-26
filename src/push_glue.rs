//! Glue between `notify` push events and the app: token registration with the
//! account, badge reset on foreground, tap-to-open, and inline replies.

use futures::StreamExt;
use gpui::{AppContext as _, Context};
use jcode_mobile_core::agents;
use jcode_mobile_core::cloud::{self, PushDevice};
use jcode_mobile_core::{ConnectionPhase, SessionState};

use super::MobileApp;
use crate::notify::{self, PushEvent};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{init, lifecycle_coverage::fixture_app};
    use gpui::TestAppContext;

    #[gpui::test]
    fn agents_completion_cannot_restore_an_old_account_live_activity(cx: &mut TestAppContext) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(fixture_app);
        view.update(cx, |app, cx| {
            let expected = app.account.clone().unwrap();
            let generation = app.auth_generation;
            let private = agents::AgentsState {
                running: 1,
                items: vec![agents::AgentItem {
                    id: "private-old-session".into(),
                    title: "Confidential old account task".into(),
                    state: agents::AgentState::Running,
                    detail: "Private project path".into(),
                    origin: None, position: None, since: None, plan: None,
                    done: None, active: None, total: None,
                }],
                ..Default::default()
            };
            app.sign_out(cx);
            app.complete_agents_status(&expected, generation, private.clone());
            assert!(app.agents_status.is_none(), "stale response restored signed-out Live Activity");
            app.adopt_account(expected.clone(), cx);
            app.complete_agents_status(&expected, generation, private.clone());
            assert!(app.agents_status.is_none(), "same credentials bypassed auth epoch ownership");
            let mut wrong_origin = expected.clone();
            wrong_origin.api_base = "https://different-control-plane.invalid".into();
            app.complete_agents_status(&wrong_origin, app.auth_generation, private.clone());
            assert!(app.agents_status.is_none(), "status crossed control-plane origin");
            app.complete_agents_status(&expected, app.auth_generation, private.clone());
            assert_eq!(app.agents_status.as_ref(), Some(&private));
            app.live_tokens.push("old-account-live-token".into());
            app.push_token = Some("device-token-kept-across-accounts".into());
            app.sign_out(cx);
            assert!(app.live_tokens.is_empty());
            assert_eq!(app.push_token.as_deref(), Some("device-token-kept-across-accounts"));
            assert!(app.agents_status.is_none(), "logout retained account status cache");
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    #[gpui::test]
    fn offline_token_and_foreground_are_local_only_even_with_account(cx: &mut TestAppContext) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(fixture_app);
        view.update(cx, |app, cx| {
            app.on_push(PushEvent::Token("fixture-token".into()), cx);
            assert_eq!(app.push_token.as_deref(), Some("fixture-token"));
            app.on_push(PushEvent::Foreground, cx);
            assert!(app.connection.is_none());
            assert!(app.session.transcript.is_empty());
            app.sign_out(cx);
            app.on_push(PushEvent::Foreground, cx);
            app.on_push(PushEvent::Token("rotated-fixture-token".into()), cx);
            assert_eq!(app.push_token.as_deref(), Some("rotated-fixture-token"));
            assert!(app.account.is_none());
        });
    }

    #[gpui::test]
    fn mocked_connected_and_processing_inline_replies_preserve_draft(cx: &mut TestAppContext) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(fixture_app);
        view.update(cx, |app, cx| {
            // Fake connection state. No socket exists, send only applies local intent.
            app.session.phase = ConnectionPhase::Connected;
            app.session.session_id = Some("push-fixture".into());
            app.composer
                .update(cx, |input, cx| input.set_text("unrelated typing", cx));
            let tab = app.active_tab;
            app.on_push(
                PushEvent::Open {
                    session_id: "push-fixture".into(),
                },
                cx,
            );
            assert_eq!(app.active_tab, tab);
            app.on_push(
                PushEvent::Reply {
                    session_id: "push-fixture".into(),
                    text: "first reply".into(),
                },
                cx,
            );
            assert_eq!(app.session.transcript.last().unwrap().text, "first reply");
            assert!(!app.session.transcript.last().unwrap().is_queued);
            assert!(app.session.is_processing);
            app.on_push(
                PushEvent::Reply {
                    session_id: "push-fixture".into(),
                    text: "interrupt reply".into(),
                },
                cx,
            );
            assert_eq!(
                app.session.transcript.last().unwrap().text,
                "interrupt reply"
            );
            assert!(app.session.transcript.last().unwrap().is_queued);
            assert_eq!(app.composer.read(cx).text(), "unrelated typing");
            assert!(app.auto_send.is_none() && app.connection.is_none());
        });
    }

    #[gpui::test]
    fn offline_notification_reply_is_saved_apart_from_an_existing_editor(cx: &mut TestAppContext) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(fixture_app);
        view.update(cx, |app, cx| {
            app.session.session_id = Some("push-fixture".into());
            app.session.phase = ConnectionPhase::Connected;
            app.composer.update(cx, |input, cx| input.set_text("another draft", cx));
            app.on_push(PushEvent::NetworkUnavailable(true), cx);
            app.on_push(PushEvent::Reply {
                session_id: "push-fixture".into(),
                text: "reply for review".into(),
            }, cx);
            app.on_push(PushEvent::NetworkUnavailable(false), cx);
            app.flush_pending_send(cx);
            assert!(app.session.transcript.is_empty() && app.auto_send.is_none());
            assert_eq!(app.composer.read(cx).text(), "another draft");
            assert!(app.session.has_recalled_prompt());
            app.composer.update(cx, |input, cx| input.set_text("", cx));
            app.restore_recalled_prompt(cx);
            assert_eq!(app.composer.read(cx).text(), "reply for review");
            assert!(!app.session.has_recalled_prompt());
        });
    }

    #[gpui::test]
    fn offline_disconnected_reply_waits_and_parked_session_is_reused(cx: &mut TestAppContext) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(fixture_app);
        view.update(cx, |app, cx| {
            let first = app.active_tab;
            app.session.session_id = Some("parked-fixture".into());
            app.composer
                .update(cx, |input, cx| input.set_text("parked draft", cx));
            app.new_tab(cx);
            let count = app.tab_order.len();
            app.on_push(
                PushEvent::Reply {
                    session_id: "parked-fixture".into(),
                    text: "deferred reply".into(),
                },
                cx,
            );
            assert_eq!(app.active_tab, first);
            assert_eq!(app.tab_order.len(), count);
            assert_eq!(app.auto_send.as_deref(), Some("deferred reply"));
            assert!(app.session.transcript.is_empty());
            assert_eq!(app.composer.read(cx).text(), "parked draft");
            app.on_push(
                PushEvent::Open {
                    session_id: "new-fixture".into(),
                },
                cx,
            );
            assert_eq!(app.tab_order.len(), count + 1);
            assert!(app.connection.is_none());
            app.sign_out(cx);
            let tab = app.active_tab;
            for event in [
                PushEvent::Open {
                    session_id: "ignored".into(),
                },
                PushEvent::Reply {
                    session_id: "ignored".into(),
                    text: "not authorized".into(),
                },
            ] {
                app.on_push(event, cx);
                assert_eq!(app.active_tab, tab);
                assert!(app.session.transcript.is_empty());
                assert!(app.parked.is_empty());
            }
        });
    }
}

impl MobileApp {
    pub(super) fn install_push(&mut self, cx: &mut Context<Self>) {
        let mut tokens = crate::ios_ext::install_live_tokens();
        cx.spawn(async move |this, cx| {
            while let Some((kind, token)) = tokens.next().await {
                if this.update(cx, |this, cx| this.register_live_token(kind, token, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut rx = notify::install();
        cx.spawn(async move |this, cx| {
            while let Some(event) = rx.next().await {
                if this.update(cx, |this, cx| this.on_push(event, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn on_push(&mut self, event: PushEvent, cx: &mut Context<Self>) {
        match event {
            PushEvent::NetworkUnavailable(unavailable) => {
                // Repeated observations (including foreground re-registration)
                // must not move the start of an ongoing phone outage.
                if self.phone_offline_since.is_some() == unavailable {
                    return;
                }
                self.phone_offline_since = unavailable.then(std::time::SystemTime::now);
                jcode_mobile_core::connection::set_phone_offline(unavailable);
                self.phone_path_epoch = self.phone_path_epoch.wrapping_add(1);
                if unavailable {
                    // A wake in progress still has its original text and
                    // attachments in the editor. Require a fresh Send tap.
                    self.waking_draft = None;
                    self.revoke_native_preflights();
                    self.hold_queued_computer_messages();
                } else if !self.offline {
                    // A returning path proves nothing about a particular link.
                    // Probe existing connections only, never attach or resend.
                    for link in self.connection.iter().chain(self.parked.iter().filter_map(|p| p.connection.as_ref())) {
                        link.wake();
                    }
                }
                cx.notify();
            }
            PushEvent::Token(token) => {
                self.push_token = Some(token);
                self.register_push(cx);
                self.refresh_agents_status(cx);
            }
            PushEvent::Foreground => {
                if self.offline {
                    return;
                }
                notify::clear_badge();
                self.wake_ring();
                jcode_mobile_core::timing::event("app foreground", &format!("tabs={}", 1 + self.parked.len()));
                // Sockets often die silently while suspended. Probe every
                // live tab now and cut any pending reconnect backoff short.
                for c in self.connection.iter().chain(self.parked.iter().filter_map(|p| p.connection.as_ref())) {
                    c.wake();
                }
                if let Some(account) = self.account.clone() {
                    self.refresh_foreground_layout(cx);
                    // Live VM tabs are already probed above. Never dial a
                    // remembered VM when only on-demand workspaces are open.
                    self.refresh_agents_status(cx);
                    cx.background_spawn(async move {
                        if let Err(e) = cloud::reset_badge(&account) {
                            log::debug!("push: badge reset failed: {e}");
                        }
                    })
                    .detach();
                }
            }
            PushEvent::Open { session_id } => self.open_external_session(session_id, None, cx),
            PushEvent::Reply { session_id, text } => self.open_external_session(session_id, Some(text), cx),
        }
    }

    /// Register the current APNs token with the signed-in account. Called on
    /// token arrival and after sign-in.
    /// Fetch the account-wide agent view so the Live Activity covers agents
    /// on every host, not only this app's open tabs.
    pub(super) fn refresh_agents_status(&mut self, cx: &mut Context<Self>) {
        if self.offline {
            return;
        }
        let Some(account) = self.account.clone() else { return };
        let expected = account.clone();
        let generation = self.auth_generation;
        let task = cx.background_spawn(async move {
            jcode_mobile_core::timing::timed("agents status", || agents::fetch_status(&account))
        });
        cx.spawn(async move |this, cx| {
            match task.await {
                Ok(state) => {
                    let _ = this.update(cx, |this, cx| {
                        this.complete_agents_status(&expected, generation, state);
                        // A running session without a known start has no repaint timer.
                        if this.doom_scrolling() || this.session.is_processing {
                            cx.notify();
                        }
                    });
                }
                Err(e) => log::debug!("agents: status fetch failed: {e}"),
            }
        })
        .detach();
    }

    fn complete_agents_status(
        &mut self,
        expected: &jcode_mobile_core::Account,
        generation: u64,
        state: agents::AgentsState,
    ) {
        if generation != self.auth_generation
            || !super::account_profile::same_account(self.account.as_ref(), expected)
        {
            return;
        }
        self.agents_status = Some(state);
        if !self.offline {
            self.sync_live_activity();
        }
    }

    fn register_live_token(&mut self, kind: agents::LiveTokenKind, token: String, cx: &mut Context<Self>) {
        if self.offline {
            return;
        }
        let Some(account) = self.account.clone() else { return };
        if !self.live_tokens.contains(&token) {
            self.live_tokens.push(token.clone());
        }
        let device = self.push_token.clone();
        cx.background_spawn(async move {
            match agents::register_live_token(
                &account,
                kind,
                &token,
                notify::push_environment(),
                notify::BUNDLE_ID,
                device.as_deref(),
            ) {
                Ok(()) => log::info!("push: live activity token registered ({kind:?})"),
                Err(e) => log::warn!("push: live token register failed: {e}"),
            }
        })
        .detach();
    }

    pub(super) fn register_push(&mut self, cx: &mut Context<Self>) {
        if self.offline {
            return;
        }
        let (Some(account), Some(token)) = (self.account.clone(), self.push_token.clone()) else {
            return;
        };
        let device = PushDevice {
            token,
            environment: notify::push_environment(),
            bundle_id: notify::BUNDLE_ID.into(),
            device_name: Some("iPhone".into()),
        };
        cx.background_spawn(async move {
            match cloud::register_push(&account, &device) {
                Ok(()) => log::info!("push: device registered"),
                Err(e) => log::warn!("push: register failed: {e}"),
            }
        })
        .detach();
    }

    /// Forget the token server-side (sign-out). Fire and forget.
    pub(super) fn unregister_push(&mut self, cx: &mut Context<Self>) {
        // Local account data is always discarded, including in offline
        // fixtures. Only native and service effects belong below the guard.
        let live = std::mem::take(&mut self.live_tokens);
        self.agents_status = None;
        if self.offline {
            return;
        }
        crate::ios_ext::sync_live(&agents::AgentsState::default());
        let Some(account) = self.account_for_cleanup().cloned() else {
            return;
        };
        let device = self.push_token.clone();
        cx.background_spawn(async move {
            if let Some(token) = device {
                let _ = cloud::unregister_push(&account, &token);
            }
            for t in live {
                let _ = agents::unregister_live_token(&account, &t);
            }
        })
        .detach();
    }

    /// Focus the tab showing `session_id`, or resume it in a new tab.
    pub(super) fn open_session(
        &mut self,
        session_id: String,
        reply: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.open_session_at_path(session_id, reply, Some(self.phone_path_epoch), cx);
    }

    /// A failed-lookup Retry authorizes opening the chat, not sending a reply.
    pub(super) fn open_session_at_path(
        &mut self,
        session_id: String,
        reply: Option<String>,
        send_path: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        if self.account.is_none() {
            return;
        }
        if self.route_known_local_chat(&session_id, reply.clone(), cx) {
            return;
        }
        if self.session.session_id.as_deref() != Some(session_id.as_str()) {
            let parked = self
                .parked
                .iter()
                .find(|p| p.session.session_id.as_deref() == Some(session_id.as_str()))
                .map(|p| p.id);
            match parked {
                Some(tab) => self.focus_tab(tab, cx),
                None => {
                    let id = self.next_tab;
                    self.next_tab += 1;
                    self.tab_order.push(id);
                    self.park_active(cx);
                    self.active_tab = id;
                    self.session = SessionState::default();
                    self.start_connection(Some(session_id.clone()), cx);
                }
            }
        }
        // A same-ID notification or a new tab bypasses focus_tab. Reveal
        // the requested conversation before dispatching its inline reply.
        self.reveal_review_tab(cx);
        if let Some(text) = reply {
            if self.phone_offline() || send_path != Some(self.phone_path_epoch) {
                // The cached Cloud phase can outlive the phone path. Keep an
                // inline reply separate from any typing, picker or voice draft.
                self.session.save_unsent_prompt(session_id, text);
                self.restore_recalled_prompt(cx);
            } else if self.session.phase != ConnectionPhase::Connected {
                // pump sends it once the resumed session connects
                self.queue_external_prompt(Some(text));
                if self.session.phase == ConnectionPhase::Sleeping && let Some(c) = &self.connection {
                    c.resume();
                }
            } else {
                self.send_prompt(text, Vec::new());
            }
        }
        self.follow = true;
        cx.notify();
    }
}
