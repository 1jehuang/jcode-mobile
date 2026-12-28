//! The chat open here and the Jcode window focused on the computer stay the
//! same, and swipes on a ring worn at the computer move both. Off by default: only this switch may keep a connection to the cloud machine open.
use super::{MobileApp, Screen, a11y::A11yExt as _, label, outline_button};
use crate::theme::Theme;
use gpui::{AnyElement, Context, div, prelude::*, px};
use jcode_mobile_core::{
    PrefsStore,
    ring_remote::{RingRemote, Step, Update},
};

#[derive(Default)]
pub(super) struct RingFollow {
    remote: Option<RingRemote>,
    status: Option<Update>,
    /// The chat both sides last agreed on, so neither one answers the other
    /// with the same or an older chat.
    focus: Option<String>,
    /// The computer sends its focused chat, so its ring steps would count twice.
    synced: bool,
}

impl MobileApp {
    /// Match the connection to the switch and the signed-in account.
    /// `asked` is a tap on the switch, which may look the machine up.
    pub(super) fn sync_ring(&mut self, asked: bool, cx: &mut Context<Self>) {
        self.ring = RingFollow::default();
        if !self.prefs.follow_ring || self.offline {
            return;
        }
        let Some(account) = self.account.clone() else {
            return;
        };
        let generation = self.auth_generation;
        let (remote, mut updates) = RingRemote::start(account, asked);
        self.ring.remote = Some(remote);
        cx.spawn(async move |this, cx| {
            // Replacing or dropping the remote closes this channel.
            while let Some(update) = updates.recv().await {
                let live = this.update(cx, |this, cx| {
                    let live = this.account.is_some() && this.auth_generation == generation;
                    if live {
                        this.ring_update(update, cx);
                    }
                    live
                });
                if !matches!(live, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn wake_ring(&self) {
        if let Some(remote) = &self.ring.remote {
            remote.wake();
        }
    }

    fn ring_update(&mut self, update: Update, cx: &mut Context<Self>) {
        match update {
            Update::Step(step) if !self.ring.synced => self.ring_step(step, cx),
            Update::Step(_) => {}
            Update::Tabs { focus, tabs } => self.follow_tabs(focus, &tabs, cx),
            status => {
                self.ring.status = Some(status);
                cx.notify();
            }
        }
    }

    fn ring_yields(&self) -> bool {
        self.screen != Screen::Chat
            || self.map.visible()
            || self.drawer_open
            || self.has_tab_interaction()
            || self.voice.recording.is_some()
    }

    /// The computer focused another chat, or its tabs changed.
    fn follow_tabs(&mut self, focus: String, tabs: &[String], cx: &mut Context<Self>) {
        self.ring.synced = true;
        let here: Vec<&str> = self.tab_order.iter()
            .filter(|&&id| self.laptop_tile(id).is_some())
            .filter_map(|&id| Some(self.computer_session(id)?.session_id.as_str()))
            .collect();
        let same = here.len() == tabs.len() && here.iter().zip(tabs).all(|(id, tab)| id.ends_with(tab.as_str()));
        if !same && self.synced.last_request.is_none_or(|at| at.elapsed() > std::time::Duration::from_secs(5)) {
            self.refresh_synced_sessions(cx);
        }
        if self.ring.focus.as_ref() == Some(&focus) || self.prefs.mobile_tab_only {
            return;
        }
        let target = self.tab_order.iter().copied()
            .find(|&id| self.computer_session(id).is_some_and(|s| s.session_id == focus));
        self.ring.focus = Some(focus);
        // Never pull a half-written message out from under the person.
        if self.ring_yields() || !self.composer.read(cx).text().is_empty() {
            return;
        }
        if let Some(id) = target.filter(|&id| id != self.active_tab) {
            self.swipe.finish_settle();
            self.focus_tab(id, cx);
        }
    }

    /// The person opened a tab here. Focus its window on the computer.
    pub(super) fn share_focused_tab(&mut self) {
        let Some(remote) = &self.ring.remote else {
            return;
        };
        let Some(id) = self.computer_session(self.active_tab).map(|s| s.session_id.clone()) else {
            return;
        };
        if self.ring.focus.as_ref() != Some(&id) {
            remote.focus(&id);
            self.ring.focus = Some(id);
        }
    }

    /// The same move as a finished swipe. A finger, a recording or an open
    /// sheet on this phone always wins, and the ends never create a chat.
    pub(super) fn ring_step(&mut self, step: Step, cx: &mut Context<Self>) {
        if self.ring_yields() {
            return;
        }
        let (previous, next) = self.swipe_neighbors();
        let (direction, target) = match step {
            Step::Left => (-1, previous),
            Step::Right => (1, next),
        };
        if let Some(id) = target {
            self.swipe.finish_settle();
            self.record_review_page(direction, id);
            self.focus_tab(id, cx);
        }
    }

    pub(super) fn render_ring_setting(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let on = self.prefs.follow_ring;
        let title = if on { "Sync tabs: On" } else { "Sync tabs: Off" };
        let hint = match (on, &self.ring.status) {
            (_, _) if self.prefs.mobile_tab_only => "Tabs close only on this phone while Opening tab is set to Last on phone.",
            (false, _) => "Follow the same chat. Close a tab here to close matching idle Jcode windows and tabs on your computer.",
            (true, Some(Update::Connected)) => "Connected. Closing a tab here also closes matching idle Jcode windows and tabs on your computer.",
            (true, Some(Update::NoRelay)) => "Set up the relay to follow focus. You can still close matching idle Jcode tabs from here.",
            (true, Some(Update::Unreachable)) => "Trying to reconnect. You can still close matching idle Jcode tabs from here.",
            (true, _) => "Connecting… Closing a tab here also closes matching idle Jcode windows and tabs on your computer.",
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                outline_button("follow-ring", title, true, t)
                    .text_size(crate::system::fs(14.).min(px(22.5)))
                    .a11y_button(title)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.prefs.follow_ring = !this.prefs.follow_ring;
                        if !this.offline && PrefsStore::default_location().save(&this.prefs).is_err() {
                            this.prefs.follow_ring = !this.prefs.follow_ring;
                            this.toast("Could not save tab sync.");
                        } else {
                            crate::haptics::play(crate::haptics::Haptic::Selection);
                            this.sync_ring(true, cx);
                        }
                        cx.notify();
                    })),
            )
            .child(label(hint, t.text_secondary, 11.).whitespace_normal())
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::account_coverage::{mount, settle_settings_fixture, tap};
    use crate::app::navigation_coverage;
    use gpui::TestAppContext;

    #[gpui::test]
    fn ring_steps_match_swipes_and_yield_to_the_phone(cx: &mut TestAppContext) {
        let (view, cx) = navigation_coverage::mount(cx);
        view.update(cx, |app, cx| {
            let rows = [("first", 1), ("second", 2), ("third", 3)].map(|(id, column)| {
                serde_json::from_value(serde_json::json!({
                    "source": "local", "live": true, "session_id": id, "host": "alpha", "title": id,
                    "layout": {"output": 1, "workspace": 1, "column": column, "row": 1,
                        "focused": column == 1, "active": false}
                }))
                .unwrap()
            });
            let account = app.account.clone().unwrap();
            let (generation, epoch) = (app.auth_generation, app.synced.refresh_epoch);
            assert!(app.apply_synced_catalog(&account, generation, epoch, false, Ok(rows.into()), cx));
            let first = app.tab_order.iter().copied()
                .find(|&id| app.tab_session(id).unwrap().session_id.as_deref() == Some("first"))
                .unwrap();
            app.focus_tab(first, cx);
            let start = app.active_tab;
            let target = app.swipe_neighbors().1.expect("a chat to the right");
            let (step, back) = (Step::Right, Step::Left);
            app.ring_update(Update::Step(step), cx);
            assert_eq!(app.active_tab, target);
            app.ring_update(Update::Step(back), cx);
            assert_eq!(app.active_tab, start);

            // The computer's focused chat opens here once, and only once.
            let focused = app.computer_session(target).unwrap().session_id.clone();
            let heard = |focus: &str| Update::Tabs { focus: focus.into(), tabs: vec![] };
            app.ring_update(heard(&focused), cx);
            assert_eq!(app.active_tab, target);
            app.focus_tab(start, cx);
            app.ring_update(heard(&focused), cx);
            assert_eq!(app.active_tab, start, "a tab order change must not move the phone");
            app.ring_update(Update::Step(step), cx);
            assert_eq!(app.active_tab, start, "the focused chat already covers ring steps");
            app.ring.synced = false;

            // Running off either end stays put and never makes a chat.
            let tabs = app.tab_order.len();
            for _ in 0..tabs + 2 {
                app.ring_update(Update::Step(Step::Left), cx);
            }
            assert_eq!(app.swipe_neighbors().0, None);
            assert_eq!(app.tab_order.len(), tabs);

            let current = app.active_tab;
            app.screen = Screen::Settings;
            app.ring_update(Update::Step(Step::Right), cx);
            app.screen = Screen::Chat;
            app.drawer_open = true;
            app.ring_update(Update::Step(Step::Right), cx);
            assert_eq!(app.active_tab, current);
        });
    }

    #[gpui::test]
    fn the_switch_is_off_until_tapped(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        let _style = crate::system::settings_fixture(1.6, true, true);
        cx.simulate_resize(gpui::size(gpui::px(320.), gpui::px(844.)));
        view.update(cx, |app, cx| {
            assert!(!app.prefs.follow_ring);
            app.device = Some((320., 844.));
            app.screen = Screen::Settings;
            cx.notify();
        });
        settle_settings_fixture(&view, cx);
        assert!(cx.debug_bounds("follow-ring").is_none());
        tap(cx, "settings-devices");
        tap(cx, "follow-ring");
        let b = cx.debug_bounds("follow-ring").unwrap();
        assert!(b.left() >= gpui::px(0.) && b.right() <= gpui::px(320.), "{b:?}");
        view.read_with(cx, |app, _| {
            assert!(app.prefs.follow_ring);
            assert!(app.ring.remote.is_none(), "offline previews never connect");
        });
        tap(cx, "follow-ring");
        view.read_with(cx, |app, _| assert!(!app.prefs.follow_ring));
    }
}
