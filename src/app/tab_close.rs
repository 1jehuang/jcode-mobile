//! The drawer swipe and both close menus share this path. Automatic tab
//! reconciliation must never echo a close back to the computer.
use super::{LIVE_FOR_MS, MobileApp};
use crate::app::sidebar::now_ms;
use gpui::{AppContext, Context};
use jcode_mobile_core::mobile_sync::ViewClose;

impl MobileApp {
    fn syncs_tab_closes(&self) -> bool {
        self.prefs.follow_ring
            && !self.prefs.mobile_tab_only
            && !self.offline
            && !self.phone_offline()
    }

    fn computer_close(&self, tab: u64, now: u64, cx: &gpui::App) -> Option<ViewClose> {
        let seed = self.computer_session(tab)?;
        let session = self.tab_session(tab)?;
        let id = &seed.session_id;
        if session.session_id.as_ref() != Some(id)
            || !seed.can_message()
            || session.owns_recall()
            || self.protected_computer_close(tab)
            || self.voice_pending_on(tab)
            || self.media_owns_tab(tab)
            || self.synced.starting_sessions.contains(id)
        {
            return None;
        }
        if tab == self.active_tab {
            if session.is_processing
                || self.auto_send.is_some()
                || self.waking_draft.is_some()
                || !self.composer.read(cx).text().is_empty()
                || !self.attach.pending.is_empty()
                || self.voice.busy
                || self.voice.starting
                || self.voice.recording.is_some()
            {
                return None;
            }
        } else {
            let parked = self.parked.iter().find(|p| p.id == tab)?;
            if parked.auto_send.is_some()
                || !parked.attachments.is_empty()
                || !parked.preview_composer.read(cx).text().is_empty()
            {
                return None;
            }
        }
        // Active chats poll their transcript. Parked ones may have only a
        // catalog row, and their old processing flag need not be current.
        let mut entries = self.synced.sessions.iter().filter(|s| &s.session_id == id);
        let catalog = entries.next();
        if entries.next().is_some() || catalog.is_some_and(|s| s.host != seed.host) {
            return None;
        }
        let polled = self.computer_context_poll_ms(tab);
        let seen = self.synced.last_live(id);
        let (row, at) = if polled > seen {
            (seed, polled?)
        } else {
            (catalog?, seen?)
        };
        if row.updated_at_ms < seed.updated_at_ms || now.checked_sub(at)? >= LIVE_FOR_MS {
            return None;
        }
        row.view_close(now)
    }

    pub(in crate::app) fn share_tab_close(&self, tab: u64, cx: &mut Context<Self>) {
        if !self.syncs_tab_closes() {
            return;
        }
        let Some(close) = self.computer_close(tab, now_ms(), cx) else {
            return;
        };
        let Some(account) = self.account.clone() else {
            return;
        };
        let generation = self.auth_generation;
        // Closing on the phone never waits for a network round trip. Recheck
        // login and dismissal before posting, not just on the response path.
        cx.spawn(async move |this, cx| {
            let current = |app: &Self| {
                app.syncs_tab_closes()
                    && app.synced_request_current(&account, generation)
                    && app.synced.layout.history.dismissed(close.session_id())
            };
            if !this.read_with(cx, |app, _| current(app)).unwrap_or(false) {
                return;
            }
            let owner = account.clone();
            let id = close.session_id().to_owned();
            let sent = cx
                .background_spawn(async move { close.submit(&owner) })
                .await;
            if sent.is_err() {
                let _ = this.update(cx, |app, cx| {
                    if app.synced_request_current(&account, generation)
                        && app.synced.layout.history.dismissed(&id)
                        && app.syncs_tab_closes()
                    {
                        app.toast("Closed here. Check your computer.");
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ios_feel::overlay_coverage::session_shortcut_tests::api;
    use crate::app::navigation_coverage::{drawer, mount, swipe_drawer_tab, tap};
    use gpui::TestAppContext;
    use jcode_mobile_core::{SessionImage, mobile_sync::SyncedSession};
    use serde_json::json;

    fn live() -> SyncedSession {
        serde_json::from_value(json!({
            "session_id":"parent", "source":"local", "live":true, "host":"laptop",
            "context":{"close_token":"ab".repeat(16)}
        }))
        .unwrap()
    }

    fn open_linked_chat(app: &mut MobileApp, base: String, cx: &mut Context<MobileApp>) {
        let account = app.account.as_mut().unwrap();
        account.api_key = "action-test".into();
        account.api_base = base;
        app.synced.replace_sessions(vec![live()]);
        app.composer
            .update(cx, |input, cx| input.set_text("Keep this draft", cx));
        app.open_local_chat(live(), None, cx);
    }

    #[gpui::test]
    fn drawer_lift_closes_only_the_linked_computer_tab(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (view, cx) = mount(cx);
        let (base, server) = api("local_close", "parent", &[]);
        view.update(cx, |app, cx| {
            open_linked_chat(app, base, cx);
            app.focus_tab(0, cx);
            app.prefs.follow_ring = true;
        });
        drawer(&view, cx);
        view.update(cx, |app, _| app.offline = false);
        swipe_drawer_tab(cx, "drawer-local-session-parent");
        cx.dispatcher.run_until_parked();
        server.join().unwrap();
        view.update(cx, |app, cx| {
            app.offline = true;
            assert_eq!(app.tab_order, [0]);
            assert_eq!(app.active_tab, 0);
            assert_eq!(app.composer.read(cx).text(), "Keep this draft");
            assert!(app.synced.layout.history.dismissed("parent"));
            assert_eq!(app.synced.sessions[0].session_id, "parent");
            assert!(app.synced.commands.is_empty());
        });
    }

    #[gpui::test]
    fn tab_menu_closes_active_computer_tab_and_restores_neighbor(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (view, cx) = mount(cx);
        let (base, server) = api("local_close", "parent", &[]);
        view.update(cx, |app, cx| {
            app.session.session_id = Some("neighbor".into());
            open_linked_chat(app, base, cx);
            app.tab_menu = Some(app.active_tab);
            app.prefs.follow_ring = true;
            app.offline = false;
            cx.notify();
        });
        tap(cx, "tm-close");
        cx.dispatcher.run_until_parked();
        server.join().unwrap();
        view.update(cx, |app, cx| {
            app.offline = true;
            assert!(app.tab_menu.is_none());
            assert_eq!(app.tab_order, [0]);
            assert_eq!(app.active_tab, 0);
            assert_eq!(app.session.session_id.as_deref(), Some("neighbor"));
            assert_eq!(app.composer.read(cx).text(), "Keep this draft");
            assert!(app.synced.layout.history.dismissed("parent"));
            assert!(!app.synced.layout.history.dismissed("neighbor"));
        });
    }

    #[gpui::test]
    fn only_fresh_matching_idle_views_are_eligible(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.open_local_chat(live(), None, cx);
            let tab = app.active_tab;
            app.synced.replace_sessions(vec![live()]);
            let now = app.synced.last_live("parent").unwrap();
            assert!(!app.syncs_tab_closes());
            app.offline = false;
            assert!(!app.syncs_tab_closes());
            app.prefs.follow_ring = true;
            assert!(app.syncs_tab_closes());
            app.prefs.mobile_tab_only = true;
            assert!(!app.syncs_tab_closes());
            app.prefs.mobile_tab_only = false;
            app.offline = true;
            assert!(!app.syncs_tab_closes());
            assert!(app.computer_close(tab, now, cx).is_some());
            assert!(app.computer_close(0, now, cx).is_none());
            assert!(app.computer_close(tab, now + LIVE_FOR_MS, cx).is_none());
            assert!(app.computer_close(tab, now - 1, cx).is_none());
            app.session.is_processing = true;
            assert!(app.computer_close(tab, now, cx).is_none());
            app.session.is_processing = false;
            app.attach
                .pending
                .push(SessionImage::new("image/jpeg", vec![1]));
            assert!(app.computer_close(tab, now, cx).is_none());
            app.attach.pending.clear();
            app.synced.sessions[0].host = Some("other".into());
            assert!(app.computer_close(tab, now, cx).is_none());
            app.synced.sessions[0] = live();
            app.synced.sessions.push(live());
            assert!(app.computer_close(tab, now, cx).is_none());
            app.synced.sessions.pop();
            app.synced.sessions[0].busy = true;
            assert!(app.computer_close(tab, now, cx).is_none());
            app.synced.sessions[0] = live();
            app.composer
                .update(cx, |input, cx| input.set_text("Draft", cx));
            assert!(app.computer_close(tab, now, cx).is_none());
            app.focus_tab(0, cx);
            assert!(app.computer_close(tab, now, cx).is_none());
            let photo = SessionImage::new("image/jpeg", vec![1, 2]);
            app.parked
                .iter_mut()
                .find(|p| p.id == tab)
                .unwrap()
                .attachments
                .push(photo.clone());
            app.close_tab(tab, cx);
            app.open_local_chat(live(), None, cx);
            assert_eq!(app.composer.read(cx).text(), "Draft");
            assert_eq!(app.attach.pending, [photo]);
        });
    }

    #[gpui::test]
    fn automatic_removal_or_reopening_before_dispatch_never_posts(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        for reason in ["automatic", "reopened", "signed out", "disabled"] {
            view.update(cx, |app, cx| {
                app.offline = true;
                app.prefs.follow_ring = true;
                app.account.as_mut().unwrap().api_base =
                    format!("http://{}/v1", listener.local_addr().unwrap());
                app.synced.replace_sessions(vec![live()]);
                app.open_local_chat(live(), None, cx);
                let tab = app.active_tab;
                assert!(app.computer_close(tab, now_ms(), cx).is_some());
                app.offline = false;
                app.remove_tab(tab, reason != "automatic", cx);
                assert_eq!(
                    app.synced.layout.history.dismissed("parent"),
                    reason != "automatic"
                );
                match reason {
                    "reopened" => {
                        app.offline = true;
                        app.open_local_chat(live(), None, cx);
                        app.offline = false;
                    }
                    "signed out" => app.auth_generation = app.auth_generation.wrapping_add(1),
                    "disabled" => app.prefs.follow_ring = false,
                    _ => {}
                }
            });
            cx.dispatcher.run_until_parked();
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock,
                "{reason}"
            );
        }
    }
}
