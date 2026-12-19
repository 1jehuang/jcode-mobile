//! The map and horizontal drags borrow an attached cloud tab's live catalog.
//! A parked startup window stays dormant until selected and attached.
use super::{Account, Connection, ConnectionPhase, MobileApp, ParkedTab, Screen, account_profile};
use futures::StreamExt;
use gpui::{AppContext as _, Context};
use jcode_mobile_core::{ApiEvent, connection::WindowHistory};

struct Window {
    tab: u64,
    id: String,
}

impl Window {
    fn vacant<'a>(app: &MobileApp, tab: &'a ParkedTab) -> Option<&'a str> {
        let s = &tab.session;
        let id = s.session_id.as_deref()?;
        (tab.id != app.active_tab
            && tab.lazy_startup
            && tab.connection.is_none()
            && tab.auto_send.is_none()
            && s.connection_epoch == 0
            && s.phase == ConnectionPhase::Disconnected
            && !s.is_processing
            && s.pending_interrupts.is_empty()
            && s.transcript.is_empty()
            && s.images.is_empty()
            && !app.session_is_local_chat(s))
        .then_some(id)
    }

    fn current(&self, app: &MobileApp, account: &Account, generation: u64) -> bool {
        app.history_preview_visible(self.tab)
            && !app.offline
            && app.screen == Screen::Chat
            && app.auth_generation == generation
            && account_profile::same_account(app.account.as_ref(), account)
            && app
                .parked
                .iter()
                .any(|p| p.id == self.tab && Self::vacant(app, p) == Some(self.id.as_str()))
    }

    async fn load(
        self,
        source: (u64, u64),
        request: WindowHistory,
        this: &gpui::WeakEntity<MobileApp>,
        mut cx: gpui::AsyncApp,
        account: &Account,
        generation: u64,
    ) {
        // Check both ends before starting a queued read and again on completion.
        let live = |app: &MobileApp, request: &WindowHistory| {
            app.map_cloud_sources()
                .any(|(owner, attached, link)| owner == source && request.current(link, attached))
        };
        if !this
            .read_with(&cx, |app, _| {
                self.current(app, account, generation) && live(app, &request)
            })
            .unwrap_or(false)
        {
            return;
        }
        let (request, history) = cx
            .background_spawn(async move {
                let history = request.read();
                (request, history)
            })
            .await;
        let Some(history) = history else { return };
        let _ = this.update(&mut cx, |app, cx| {
            if live(app, &request) && self.install(app, account, generation, history) {
                cx.notify();
            }
        });
    }

    fn install(
        &self,
        app: &mut MobileApp,
        account: &Account,
        generation: u64,
        history: ApiEvent,
    ) -> bool {
        if !self.current(app, account, generation)
            || !matches!(&history, ApiEvent::History { session_id, .. } if session_id == &self.id)
        {
            return false;
        }
        let Some(p) = app.parked.iter_mut().find(|p| p.id == self.tab) else {
            return false;
        };
        p.session.apply_peek_history(history);
        true
    }
}

impl MobileApp {
    fn map_cloud_sources(&self) -> impl Iterator<Item = ((u64, u64), &str, &Connection)> {
        std::iter::once((self.active_tab, &self.session, self.connection.as_ref()))
            .chain(
                self.parked
                    .iter()
                    .map(|p| (p.id, &p.session, p.connection.as_ref())),
            )
            .filter_map(|(tab, session, connection)| {
                let link = connection?;
                if session.phase != ConnectionPhase::Connected
                    || self.session_is_local_chat(session)
                {
                    return None;
                }
                Some((
                    (tab, session.connection_epoch),
                    session.session_id.as_deref()?,
                    link,
                ))
            })
    }

    pub(super) fn load_map_cloud_histories(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Task<()>> {
        self.load_cloud_previews(None, cx)
    }

    pub(super) fn load_cloud_previews(
        &self,
        only: Option<u64>,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Task<()>> {
        if self.offline || (only.is_none() && !self.map.open()) || self.screen != Screen::Chat {
            return None;
        }
        let account = self.account.clone()?;
        let generation = self.auth_generation;
        let sources: Vec<_> = self.map_cloud_sources().collect();
        let reads: Vec<_> = self
            .parked
            .iter()
            .filter(|p| only.is_none_or(|tab| tab == p.id) && !self.swipe_reads.pending(p.id))
            .filter_map(|p| {
                let id = Window::vacant(self, p)?;
                sources.iter().find_map(|&(owner, attached, link)| {
                    let request = link.window_history(&account, attached, id)?;
                    Some((
                        Window {
                            tab: p.id,
                            id: id.into(),
                        },
                        owner,
                        request,
                    ))
                })
            })
            .collect();
        if reads.is_empty() {
            return None;
        }
        Some(cx.spawn(async move |this, cx| {
            futures::stream::iter(reads)
                .for_each_concurrent(2, |(window, owner, request)| {
                    window.load(owner, request, &this, cx.clone(), &account, generation)
                })
                .await;
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::navigation_coverage::{draw, mount};
    use gpui::{ScrollDelta, ScrollWheelEvent, TestAppContext, TouchPhase::*, point, px};
    use jcode_mobile_core::{Role, SessionState};

    #[gpui::test]
    fn swipe_cloud_reply_paints_only_the_exposed_window_before_lift(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            let [previous, next] = ["previous", "next"].map(|id| {
                let mut seed = SessionState::default();
                seed.session_id = Some(id.into());
                Window { tab: app.seed_startup_tab(seed, cx).unwrap(), id: id.into() }
            });
            app.tab_order.swap(0, 1);
            app.composer.update(cx, |input, cx| input.set_text("draft", cx));
            let owner = app.account.clone().unwrap();
            let generation = app.auth_generation;
            let install = |app: &mut MobileApp, window: &Window| {
                let history = serde_json::from_value(serde_json::json!({
                    "ev":"history", "session_id":window.id,
                    "messages":[{"role":"assistant", "content":"real cloud answer"}]
                })).unwrap();
                window.install(app, &owner, generation, history)
            };
            let pan = |phase, dx| ScrollWheelEvent {
                position: point(px(220.), px(300.)),
                delta: ScrollDelta::Pixels(point(px(dx), px(0.))),
                modifiers: Default::default(),
                touch_phase: phase,
            };
            app.offline = false;
            app.panel_wheel(&pan(Started, 0.), cx);
            app.panel_wheel(&pan(Moved, -8.), cx);
            assert!(next.current(app, &owner, generation));
            assert!(!install(app, &previous));
            app.panel_wheel(&pan(Cancelled, 0.), cx);
            assert!(!install(app, &next), "late answer during snap-back");
            app.panel_wheel(&pan(Started, 0.), cx);
            app.panel_wheel(&pan(Moved, 8.), cx);
            assert!(!install(app, &next));
            assert!(install(app, &previous));
            app.offline = true;
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("panel-preview-1").is_some());
        assert!(cx.debug_bounds("preview-transcript").is_some());
        view.read_with(cx, |app, cx| {
            assert!(app.swipe.finger_down() && !app.map.open());
            assert_eq!(app.active_tab, 0);
            assert_eq!(app.composer.read(cx).text(), "draft");
            assert!(app.parked.iter().all(|p| p.lazy_startup && p.connection.is_none()));
            assert_eq!(app.parked[0].session.transcript[0].text, "real cloud answer");
            assert!(app.parked[1].session.transcript.is_empty());
        });
    }

    #[gpui::test]
    fn cloud_window_installs_only_into_the_original_dormant_tab(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            let origin = app.active_tab;
            app.session.session_id = Some("attached".into());
            let active = app.session.clone();
            app.composer
                .update(cx, |input, cx| input.set_text("keep editing", cx));
            let mut seed = SessionState::default();
            seed.session_id = Some("window".into());
            let tab = app.seed_startup_tab(seed, cx).unwrap();
            let window = Window {
                tab,
                id: "window".into(),
            };
            let owner = app.account.clone().unwrap();
            let generation = app.auth_generation;
            let reply = |id: &str| {
                serde_json::from_value(serde_json::json!({
                    "ev":"history", "session_id":id, "messages":[
                        {"role":"user","content":"question"}, {"role":"assistant","content":"answer"}
                    ]
                }))
                .unwrap()
            };
            let install =
                |app: &mut MobileApp| window.install(app, &owner, generation, reply("window"));
            app.map.show_for_test();
            assert!(!install(app), "offline");
            app.offline = false;
            assert!(
                app.load_map_cloud_histories(cx).is_none(),
                "no live connection"
            );
            assert!(!window.install(app, &owner, generation + 1, reply("window")));
            let mut other = owner.clone();
            other.api_base.push_str("/different");
            assert!(!window.install(app, &other, generation, reply("window")));
            assert!(!window.install(app, &owner, generation, reply("attached")));
            app.map.set_open(false);
            assert!(!install(app), "map closed");
            app.map.show_for_test();
            app.parked[0].session.session_id = Some("replacement".into());
            assert!(!install(app));
            app.parked[0].session.session_id = Some("window".into());
            app.parked[0].auto_send = Some("keep pending".into());
            assert!(!install(app));
            assert_eq!(
                app.parked[0].auto_send.take().as_deref(),
                Some("keep pending")
            );
            assert!(install(app));
            assert!(!install(app), "never replace an existing transcript");
            let p = &app.parked[0];
            assert!(p.lazy_startup && p.connection.is_none());
            assert_eq!(p.session.phase, ConnectionPhase::Disconnected);
            assert_eq!(p.session.transcript[0].role, Role::User);
            assert_eq!(p.session.transcript[1].text, "answer");
            assert_eq!(p.session.hidden_user_prompts, None, "a short peek is not a full history");
            assert_eq!(app.active_tab, origin);
            assert_eq!(app.session, active);
            assert_eq!(app.composer.read(cx).text(), "keep editing");
            app.offline = true;
            app.focus_tab(tab, cx);
            assert_eq!(app.session.hidden_user_prompts, None, "still showing the peek");
            app.session.apply(jcode_mobile_core::ConnectionOutput::Event(reply("window")));
            assert_eq!(app.session.hidden_user_prompts, Some(0), "full attached history");
            app.offline = false;
            assert!(!install(app), "activated target");
            app.offline = true;
        });
    }
}
