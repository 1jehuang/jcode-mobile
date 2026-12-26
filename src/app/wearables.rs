//! An R1 ring and G2 glasses connected to this phone. A swipe moves one chat,
//! the glasses show the open chat. Off by default, since turning it on asks
//! for Bluetooth and takes both devices away from the Even app.
use super::{MobileApp, a11y::A11yExt as _, label, outline_button};
use crate::ios_ext::{self, WearableEvent};
use crate::theme::Theme;
use futures::StreamExt as _;
use gpui::{AnyElement, Context, Task, div, prelude::*, px};
use jcode_mobile_core::{
    PrefsStore, Role, SessionState,
    wearables::{Device, Heard, TEXT_LIMIT, Wearables},
};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(500);
/// `CBManagerState` values.
const UNSUPPORTED: i32 = 2;
const DENIED: i32 = 3;
const OFF: i32 = 4;

#[derive(Default)]
pub(super) struct WearablesLink {
    device: Wearables,
    bluetooth: i32,
    page_error: Option<i32>,
    tasks: Vec<Task<()>>,
}

impl MobileApp {
    /// Match the Bluetooth links to the switch and the signed-in account.
    pub(super) fn sync_wearables(&mut self, cx: &mut Context<Self>) {
        let on = self.prefs.wearables && !self.offline && self.account.is_some();
        if on != self.wearables.tasks.is_empty() {
            return;
        }
        if !on {
            ios_ext::write_wearables(self.wearables.device.close());
            self.wearables = WearablesLink::default();
            ios_ext::stop_wearables();
            return;
        }
        let Some(mut events) = ios_ext::start_wearables() else {
            self.wearables.bluetooth = UNSUPPORTED;
            return;
        };
        self.wearables.tasks = vec![
            cx.spawn(async move |this, cx| {
                while let Some(event) = events.next().await {
                    if this.update(cx, |this, cx| this.wearable_event(event, cx)).is_err() {
                        break;
                    }
                }
            }),
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(TICK).await;
                    if this.update(cx, |this, _| this.poll_wearables()).is_err() {
                        break;
                    }
                }
            }),
        ];
    }

    fn poll_wearables(&mut self) {
        let title = self.session.session_title.clone()
            .or_else(|| self.computer_session(self.active_tab).map(|s| s.display_title()));
        self.wearables.device.show(&glance(title.as_deref(), &self.session));
        ios_ext::write_wearables(self.wearables.device.poll(Instant::now()));
    }

    fn wearable_event(&mut self, event: WearableEvent, cx: &mut Context<Self>) {
        let link = &mut self.wearables;
        match event {
            WearableEvent::Bluetooth(state) => link.bluetooth = state,
            WearableEvent::Linked(device, largest) => {
                if device != Device::Ring {
                    link.device.limit_writes(largest);
                }
                ios_ext::write_wearables(link.device.linked(device, Instant::now()));
            }
            WearableEvent::Lost(device) => link.device.lost(device),
            WearableEvent::Packet(device, bytes) => match link.device.received(device, &bytes) {
                Some(Heard::Step(step)) => {
                    self.ring_step(step, cx);
                    // Show the new chat now, not on the next tick.
                    self.poll_wearables();
                    return;
                }
                Some(Heard::GlassesReady) => link.page_error = None,
                Some(Heard::Refused(code)) => link.page_error = Some(code),
                Some(Heard::PageClosed) | None => return,
            },
        }
        cx.notify();
    }

    pub(super) fn render_wearables_setting(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let on = self.prefs.wearables;
        let title = if on { "Even R1 + G2: On" } else { "Even R1 + G2: Off" };
        let hint = if on {
            status(&self.wearables)
        } else {
            "Close the Even app first. Turning this on connects your ring and shares the current chat with your glasses.".into()
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                outline_button("wearables", title, true, t)
                    .text_size(crate::system::fs(14.).min(px(22.5)))
                    .a11y_button(title)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.prefs.wearables = !this.prefs.wearables;
                        if !this.offline && PrefsStore::default_location().save(&this.prefs).is_err() {
                            this.prefs.wearables = !this.prefs.wearables;
                            this.toast("Could not save the ring and glasses setting.");
                        } else {
                            crate::haptics::play(crate::haptics::Haptic::Selection);
                            this.sync_wearables(cx);
                        }
                        cx.notify();
                    })),
            )
            .child(label(hint, t.text_secondary, 11.).whitespace_normal())
            .into_any_element()
    }
}

fn status(link: &WearablesLink) -> String {
    match link.bluetooth {
        UNSUPPORTED => return "This device can't connect to a ring or glasses.".into(),
        DENIED => return "Bluetooth is blocked for Jcode. Allow it in the Settings app.".into(),
        OFF => return "Bluetooth is off.".into(),
        _ => {}
    }
    if let Some(code) = link.page_error {
        return format!("The glasses refused the page (code {code}).");
    }
    match (link.device.ring_linked(), link.device.glasses_ready()) {
        (true, true) => "Ring and glasses connected.",
        (true, false) => "Ring connected. Looking for glasses…",
        (false, true) => "Glasses connected. Looking for a ring…",
        (false, false) => "Looking for a ring and glasses. Close the Even app if it's open.",
    }
    .into()
}

/// The chat's name, then the end of its latest reply.
fn glance(title: Option<&str>, session: &SessionState) -> String {
    let title: String = title.map(str::trim).filter(|t| !t.is_empty()).unwrap_or("New session").chars().take(32).collect();
    let reply = session.transcript.iter().rev()
        .find(|entry| entry.role == Role::Assistant && !entry.text.trim().is_empty())
        .map(|entry| entry.text.split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    let room = TEXT_LIMIT.saturating_sub(title.len() + 1);
    let mut start = reply.len().saturating_sub(room);
    while !reply.is_char_boundary(start) {
        start += 1;
    }
    format!("{title}\n{}", &reply[start..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::account_coverage::{mount, settle_settings_fixture, tap};
    use crate::app::{Screen, navigation_coverage};
    use gpui::TestAppContext;

    #[gpui::test]
    fn a_ring_packet_opens_the_next_chat(cx: &mut TestAppContext) {
        let (view, cx) = navigation_coverage::mount(cx);
        view.update(cx, |app, cx| {
            let rows = [("first", 1), ("second", 2)].map(|(id, column)| {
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
            let start = app.tab_order.iter().copied()
                .find(|&id| app.tab_session(id).unwrap().session_id.as_deref() == Some("first"))
                .unwrap();
            app.focus_tab(start, cx);
            let next = app.swipe_neighbors().1.expect("a chat to the right");
            app.wearable_event(WearableEvent::Linked(Device::Ring, 182), cx);
            let swipe = |gesture| WearableEvent::Packet(Device::Ring, vec![0, 9, 0x61, 0, gesture, 1, 0, 9, 9, 0, 0]);
            app.wearable_event(swipe(4), cx);
            assert_eq!(app.active_tab, next);
            app.wearable_event(swipe(1), cx);
            assert_eq!(app.active_tab, next, "a tap does nothing");
            app.wearable_event(swipe(5), cx);
            assert_eq!(app.active_tab, start);
        });
    }

    #[gpui::test]
    fn the_switch_is_off_until_tapped(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        let _style = crate::system::settings_fixture(1.6, true, true);
        cx.simulate_resize(gpui::size(gpui::px(320.), gpui::px(844.)));
        view.update(cx, |app, cx| {
            assert!(!app.prefs.wearables);
            app.device = Some((320., 844.));
            app.screen = Screen::Settings;
            cx.notify();
        });
        settle_settings_fixture(&view, cx);
        assert!(cx.debug_bounds("wearables").is_none());
        tap(cx, "settings-devices");
        tap(cx, "wearables");
        let b = cx.debug_bounds("wearables").unwrap();
        assert!(b.left() >= gpui::px(0.) && b.right() <= gpui::px(320.), "{b:?}");
        view.read_with(cx, |app, _| {
            assert!(app.prefs.wearables);
            assert!(app.wearables.tasks.is_empty(), "offline previews never use Bluetooth");
        });
        tap(cx, "wearables");
        view.read_with(cx, |app, _| assert!(!app.prefs.wearables));
    }

    #[test]
    fn glance_keeps_the_end_of_the_reply_within_the_limit() {
        let mut session = SessionState::default();
        assert_eq!(glance(None, &session), "New session\n");
        session.transcript.push(jcode_mobile_core::TranscriptEntry {
            id: 1, role: Role::Assistant, text: format!("{} the end", "é".repeat(300)),
            reasoning: String::new(), tool_calls: vec![], is_streaming: false, is_queued: false,
        });
        let text = glance(Some("Fix login"), &session);
        assert!(text.len() <= TEXT_LIMIT && text.starts_with("Fix login\n") && text.ends_with("the end"));
    }
}
