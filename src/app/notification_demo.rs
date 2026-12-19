//! Offline, desktop-only Notification Center. The same .apns files can be
//! dropped into Apple's Simulator. Only the system UI and chats are mocked:
//! taps and inline replies go through the app's normal push route.

use super::*;
use crate::notify::{AppleAction, PushEvent};
use crate::system::fs;
use gpui::{FontWeight, img, rgb};
use jcode_mobile_core::ApiEvent;
use std::sync::Arc;

mod action_icon;
mod art;
mod live;
#[cfg(test)]
mod tests;

const FIXTURES: [&str; 5] = [
    include_str!("notification_demo/turn_done.apns"),
    include_str!("notification_demo/turn_error.apns"),
    include_str!("notification_demo/needs_input.apns"),
    include_str!("notification_demo/wake.apns"),
    include_str!("notification_demo/quiet.apns"),
];
const WAKE: usize = 3;
const LOCAL_WAKE: usize = FIXTURES.len();

#[derive(Clone)]
struct Sample {
    session: String,
    title: SharedString,
    subtitle: SharedString,
    body: SharedString,
    input: bool,
    quiet: bool,
}

impl Sample {
    fn from_fixture(json: &str) -> Self {
        let data: serde_json::Value = serde_json::from_str(json).expect("bundled .apns fixture");
        let alert = &data["aps"]["alert"];
        Self {
            session: data["session_id"].as_str().unwrap().into(),
            title: alert["title"].as_str().unwrap().to_owned().into(),
            subtitle: alert["subtitle"].as_str().unwrap().to_owned().into(),
            body: alert["body"].as_str().unwrap().to_owned().into(),
            input: data["aps"]["category"] == "JCODE_INPUT",
            quiet: data["aps"]["interruption-level"] == "passive",
        }
    }

    fn seed(&self, session: &mut SessionState) {
        seed_chat(
            session,
            self.session.clone(),
            self.title.split(" · ").next().unwrap().into(),
            self.body.to_string(),
        );
    }

    fn local_wake(&self) -> Self {
        let mut session = SessionState::default();
        self.seed(&mut session);
        session.apply(ConnectionOutput::Event(ApiEvent::WakeRequested {
            session_id: self.session.clone(),
            reason: "task".into(),
            notification: self.body.to_string(),
        }));
        let alert = session
            .alerts
            .pop()
            .expect("offline wake produces a local alert");
        Self {
            session: alert.session_id.unwrap(),
            title: jcode_core::notification::title(&alert.title, None).into(),
            subtitle: "".into(),
            body: alert.body.into(),
            input: false,
            quiet: false,
        }
    }
}

fn seed_chat(session: &mut SessionState, id: String, title: String, body: String) {
    session.session_id = Some(id);
    session.session_title = Some(title);
    session.phase = ConnectionPhase::Connected;
    session.apply_synced_messages(
        serde_json::from_value(serde_json::json!([
            {"seq":1,"role":"assistant","text":body}
        ]))
        .unwrap(),
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Center,
    Banner { slot: usize, expanded: bool },
    Actions(usize),
    Activity,
    Reply(usize),
    Chat,
}

// These are presentation scenarios, not additional APNs kinds. The same wake
// can be posted locally when APNs is unavailable, but without an Update subtitle.
#[derive(Clone, Copy)]
enum Banner {
    Remote(usize),
    LocalWake,
    VisibleSession,
}

const BANNERS: [(&str, Banner); 7] = [
    ("Finished", Banner::Remote(0)),
    ("Error", Banner::Remote(1)),
    ("Needs input", Banner::Remote(2)),
    ("Wake", Banner::Remote(WAKE)),
    ("Quiet", Banner::Remote(4)),
    ("Chat on screen", Banner::VisibleSession),
    ("Local wake", Banner::LocalWake),
];

pub(super) struct State {
    samples: Vec<Sample>,
    page: Page,
    pub(super) reply: Entity<TextInput>,
    icon: Arc<gpui::Image>,
    wallpaper: Arc<gpui::Image>,
    live: live::Live,
    from_activity: bool,
    dismissed: [bool; FIXTURES.len()],
    result: Option<&'static str>,
}

impl MobileApp {
    pub(crate) fn seed_notification_demo(&mut self, cx: &mut Context<Self>) {
        // Never replace real tabs with fixtures or attach controls to a live account.
        if !self.offline || self.device.is_none() || self.account.is_some() {
            return;
        }
        self.screen = Screen::Chat;
        self.drawer_open = false;
        self.account = Some(Account {
            api_key: String::new(),
            api_base: "https://offline.invalid".into(),
            email: None,
            name: None,
            given_name: None,
        });
        let mut samples = Vec::from(FIXTURES.map(Sample::from_fixture));
        let live = live::Live::new();
        self.synced.replace_sessions(live.computers());
        for (index, sample) in samples.iter().enumerate() {
            // The build sample is a real offline computer tab. Its notification
            // replies must remain drafts, unlike replies to the Cloud samples.
            if self.route_known_local_chat(&sample.session, None, cx) {
                sample.seed(&mut self.session);
                continue;
            }
            if index != 0 {
                self.insert_empty_tab_after(self.active_tab, cx);
            }
            sample.seed(&mut self.session);
        }
        // Same conversation, alternative transport. Don't seed another tab.
        samples.push(samples[WAKE].local_wake());
        let reply = cx.new(|cx| TextInput::new("", cx));
        cx.subscribe(&reply, |app, _, event, cx| match event {
            TextInputEvent::Submit => app.submit_notification_reply(cx),
            _ => cx.notify(),
        })
        .detach();
        let activities =
            !cfg!(test) && std::env::var("JCODE_MOBILE_ACTIVITY_PREVIEW").as_deref() == Ok("1");
        self.notification_demo = Some(Box::new(State {
            samples,
            live,
            from_activity: false,
            dismissed: [false; FIXTURES.len()],
            result: None,
            wallpaper: Arc::new(gpui::Image::from_bytes(
                gpui::ImageFormat::Jpeg,
                include_bytes!("notification_demo/wallpaper.jpg").to_vec(),
            )),
            page: if activities {
                Page::Activity
            } else {
                Page::Center
            },
            reply,
            icon: Arc::new(gpui::Image::from_bytes(
                gpui::ImageFormat::Png,
                include_bytes!("../../ios-res/AppIcon60x60@2x.png").to_vec(),
            )),
        }));
        // Timers for the activity rows are relative to each fixture's timestamp.
        // Avoid continuous frame requests and never start this source in tests.
        if !cfg!(test) {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this
                        .update(cx, |app, cx| {
                            if let Some(demo) = &app.notification_demo
                                && demo.page == Page::Activity
                                && demo.live.ticking()
                            {
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    fn notification_page(&mut self, page: Page, cx: &mut Context<Self>) {
        let Some(demo) = &mut self.notification_demo else {
            return;
        };
        demo.reply.update(cx, |input, cx| input.set_text("", cx));
        demo.from_activity = demo.page == Page::Activity;
        demo.page = page;
        self.drawer_open = false;
        self.blur_on_render = !matches!(page, Page::Reply(_));
        cx.notify();
    }

    fn submit_notification_reply(&mut self, cx: &mut Context<Self>) {
        let Some(demo) = &self.notification_demo else {
            return;
        };
        let Page::Reply(index) = demo.page else {
            return;
        };
        let text = demo.reply.read(cx).text();
        if !text.trim().is_empty() {
            self.notification_action(index, Some(text.to_owned()), cx);
        }
    }

    fn notification_action(&mut self, index: usize, reply: Option<String>, cx: &mut Context<Self>) {
        if !self.offline || self.account.is_none() {
            return;
        }
        let Some(demo) = &self.notification_demo else {
            return;
        };
        let sample = demo.samples[index].clone();
        let session_id = sample.session.clone();
        let responding = reply.is_some();
        let continued = !matches!(demo.page, Page::Reply(_)) && responding;
        let expected_draft = reply
            .as_ref()
            .filter(|_| demo.live.is_computer(&session_id))
            .cloned();
        let event = match reply {
            Some(text) => PushEvent::Reply { session_id, text },
            None => PushEvent::Open { session_id },
        };
        self.on_push(event, cx);
        // A manually closed tab opens disconnected. Stand in for its transport
        // and finish any synthetic send, so subsequent replays don't queue forever.
        if self.session.session_id.as_ref() == Some(&sample.session) {
            if self.session.phase != ConnectionPhase::Connected {
                sample.seed(&mut self.session);
                self.flush_pending_send(cx);
            }
            if responding && self.session.is_processing {
                self.session
                    .apply(ConnectionOutput::Event(ApiEvent::TurnDone {
                        session_id: sample.session,
                        pending_soft_interrupts: None,
                    }));
                self.session.alerts.clear();
            }
        }
        let local = self.is_local_chat();
        let kept_draft = expected_draft.is_some_and(|text| self.composer.read(cx).text() != text);
        if let Some(demo) = &mut self.notification_demo {
            if let Some(dismissed) = demo.dismissed.get_mut(index) {
                *dismissed = true;
            }
            demo.result = match (responding, local, continued) {
                (false, _, _) => None,
                (true, true, _) if kept_draft => Some("Laptop · Kept existing draft"),
                (true, true, _) => Some("Laptop · Draft only"),
                (true, false, true) => Some("Cloud · “Continue” simulated"),
                (true, false, false) => Some("Cloud · Reply simulated"),
            };
        }
        // Neither text input nor the preset reply foregrounds the iOS app.
        self.notification_page(if responding { Page::Center } else { Page::Chat }, cx);
    }
}

#[derive(Clone, Copy)]
enum Hold {
    Alert(usize),
    Island,
}

impl Hold {
    fn expand(self, app: &mut MobileApp, cx: &mut Context<MobileApp>) {
        match self {
            Self::Alert(i) => {
                let page = match app.notification_demo.as_ref().map(|d| d.page) {
                    Some(Page::Banner { slot, .. }) => Page::Banner {
                        slot,
                        expanded: true,
                    },
                    _ => Page::Actions(i),
                };
                app.notification_page(page, cx);
            }
            Self::Island => {
                if let Some(demo) = &mut app.notification_demo {
                    demo.live.surface = live::Surface::Expanded;
                    cx.notify();
                }
            }
        }
    }
}

// Use the same recognizer as phone gestures, so a scroll can't trigger an
// action and releasing after a hold doesn't also open the chat.
fn hold_to_expand(hold: Hold, cx: &mut Context<MobileApp>) -> impl IntoElement {
    let view = cx.entity().downgrade();
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let clip = window.content_mask().bounds;
            window.on_mouse_event(move |e: &gpui::LongPressEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Capture
                    && e.phase == gpui::TouchPhase::Started
                    && bounds.contains(&e.start_position)
                    && clip.contains(&e.start_position)
                {
                    let _ = view.update(cx, |app, cx| hold.expand(app, cx));
                    window.prevent_default();
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

fn control(id: &'static str, title: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .a11y_text_button()
        .cursor_pointer()
        .flex()
        .h(px(44.))
        .items_center()
        .justify_center()
        .text_size(px(15.))
        .child(title)
}

fn alert_panel(light: bool) -> gpui::Div {
    div()
        .flex_none()
        .rounded(px(24.))
        .border_1()
        .border_color(gpui::rgba(if light { 0xffffffcc } else { 0xffffff20 }))
        .bg(gpui::rgba(if light { 0xfffffff4 } else { 0x232326ed }))
        .text_color(rgb(if light { 0x161618 } else { 0xffffff }))
}

fn clock() -> gpui::Div {
    // Static wallpaper clock, not the time of a logged notification.
    div()
        .flex_none()
        .text_center()
        .text_color(gpui::white())
        .font_weight(FontWeight::MEDIUM)
        .child(
            div()
                .text_size(px(18.))
                .line_height(px(24.))
                .child("Friday, December 18"),
        )
        .child(
            div()
                .text_size(px(85.))
                .line_height(px(93.))
                .font_weight(FontWeight::SEMIBOLD)
                .child("9:41"),
        )
}

impl State {
    pub(super) fn replaces_camera(&self) -> bool {
        self.page == Page::Activity
            && (self.live.surface == live::Surface::Banner
                || self.live.surface != live::Surface::Lock && !self.live.current().is_empty())
    }

    fn card(
        &self,
        i: usize,
        light: bool,
        cx: &mut Context<MobileApp>,
    ) -> gpui::Stateful<gpui::Div> {
        let sample = &self.samples[i];
        let collapsed = matches!(
            self.page,
            Page::Center
                | Page::Banner {
                    expanded: false,
                    ..
                }
        );
        let age = if matches!(self.page, Page::Banner { .. }) || i == LOCAL_WAKE {
            "now"
        } else {
            ["now", "1m ago", "3m ago", "7m ago", "9m ago"][i]
        };
        let secondary = rgb(if light { 0x595960 } else { 0xc4c4cb });
        let text = div()
            .pl(px(51.))
            .when(sample.input, |d| {
                d.child(
                    div()
                        .text_size(fs(11.))
                        .line_height(fs(16.))
                        .text_color(secondary)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("TIME SENSITIVE"),
                )
            })
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(8.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_size(fs(16.))
                            .line_height(fs(21.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .when(collapsed, |d| d.truncate())
                            .child(sample.title.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(rgb(if light { 0x68686f } else { 0xb1b1b8 }))
                            .child(age),
                    ),
            )
            .when(!sample.subtitle.is_empty(), |d| {
                d.child(
                    div()
                        .w_full()
                        .text_size(fs(13.5))
                        .line_height(fs(18.))
                        .text_color(secondary)
                        .font_weight(FontWeight::MEDIUM)
                        .when(collapsed, |d| d.truncate())
                        .child(sample.subtitle.clone()),
                )
            })
            .child(
                div()
                    .w_full()
                    .mt(px(2.))
                    .text_size(fs(15.))
                    .line_height(fs(19.))
                    .text_color(rgb(if light { 0x28282b } else { 0xeeeeef }))
                    .whitespace_normal()
                    .when(collapsed, |d| d.line_clamp(3).text_ellipsis())
                    .child(sample.body.clone()),
            );
        alert_panel(light)
            .id(("alert", i))
            .debug_selector(move || format!("alert-{i}"))
            .a11y_text_button()
            .relative()
            .w_full()
            .cursor_pointer()
            .px(px(14.))
            .py(px(11.))
            .child(
                div()
                    .absolute()
                    .left(px(14.))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .child(img(self.icon.clone()).size(px(40.)).rounded(px(9.))),
            )
            .child(text)
            .when(collapsed, |d| {
                d.child(hold_to_expand(Hold::Alert(i), cx)).on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |app, _, _, cx| Hold::Alert(i).expand(app, cx)),
                )
            })
            .when(self.page != Page::Reply(i), |d| {
                d.on_click(cx.listener(move |app, _, _, cx| app.notification_action(i, None, cx)))
            })
    }

    fn actions(&self, i: usize, light: bool, cx: &mut Context<MobileApp>) -> gpui::Div {
        let actions = if self.samples[i].input {
            AppleAction::INPUT
        } else {
            AppleAction::TURN
        };
        // Banners show two actions. The body remains a separate Open target.
        let actions = if matches!(self.page, Page::Banner { .. }) {
            &actions[..2]
        } else {
            actions
        };
        let tint = rgb(if light { 0x252528 } else { 0xeeeeef }).into();
        alert_panel(light)
            .overflow_hidden()
            .children(actions.iter().copied().enumerate().map(|(index, action)| {
                let name = action.title();
                let reply = self.reply.clone();
                div()
                    .id((name, i))
                    .debug_selector(move || format!("alert-{name}-{i}"))
                    .a11y_text_button()
                    .cursor_pointer()
                    .h(px(52.))
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .px(px(22.))
                    .text_size(fs(17.).min(px(23.)))
                    .when(index > 0, |d| d.border_t_1())
                    .border_color(gpui::rgba(if light { 0x00000021 } else { 0xffffff25 }))
                    .active(|d| d.bg(gpui::rgba(0x88888838)))
                    .child(action_icon::icon(action, tint))
                    .child(name)
                    .on_click(cx.listener(move |app, _, window, cx| {
                        if let Some(placeholder) = action.placeholder() {
                            app.notification_page(Page::Reply(i), cx);
                            // Keep the entity and its submit subscription, but start a
                            // fresh field for the selected Reply or Answer action.
                            reply.update(cx, |field, cx| {
                                *field = TextInput::new(placeholder, cx);
                                field.config.input_action = gpui::TextInputAction::Send;
                            });
                            window.focus(&reply.focus_handle(cx), cx);
                        } else if action == AppleAction::Continue {
                            app.notification_action(i, Some("Continue".into()), cx);
                        } else {
                            app.notification_action(i, None, cx);
                        }
                    }))
            }))
    }

    fn banner(
        &self,
        slot: usize,
        expanded: bool,
        light: bool,
        cx: &mut Context<MobileApp>,
    ) -> impl IntoElement {
        let (title, example) = BANNERS[slot];
        let (target, hint) = match example {
            Banner::VisibleSession => (None, "No banner: this chat is already on screen."),
            Banner::Remote(i) if self.samples[i].quiet => {
                (None, "Quiet delivery: check Notification Center.")
            }
            Banner::LocalWake => (
                Some(LOCAL_WAKE),
                "Background fallback when APNs is unavailable.",
            ),
            Banner::Remote(i) if !expanded => (Some(i), "Tap to open · Hold for actions"),
            Banner::Remote(i) if self.live.is_computer(&self.samples[i].session) => {
                (Some(i), "Laptop replies stay in the draft field.")
            }
            Banner::Remote(i) if self.samples[i].input => {
                (Some(i), "Answer inline or open the conversation.")
            }
            Banner::Remote(i) => (Some(i), "Continue sends “Continue” to the Cloud chat."),
        };
        let arrow = |id, label, step| {
            control(id, label)
                .w(px(48.))
                .text_size(px(25.))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.notification_page(
                        Page::Banner {
                            slot: (slot + step) % BANNERS.len(),
                            expanded: false,
                        },
                        cx,
                    )
                }))
        };
        let controls =
            div()
                .flex_none()
                .p(px(12.))
                .rounded(px(26.))
                .bg(gpui::rgba(0x1c1c1ee8))
                .text_color(gpui::white())
                .text_center()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(6.))
                        .child(div().text_size(px(13.)).child("Offline · Alert banners"))
                        .child(
                            control("banner-back", "Notifications")
                                .text_color(rgb(0x93caff))
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.notification_page(Page::Center, cx)
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(arrow("banner-prev", "‹", BANNERS.len() - 1))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(format!(
                            "{title}   ·   {} of {}",
                            slot + 1,
                            BANNERS.len()
                        )))
                        .child(arrow("banner-next", "›", 1usize)),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(rgb(0xc4c4cb))
                        .child(hint),
                );
        div()
            .id("banner-stage")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(12.))
            .when_some(target, |d, i| {
                d.child(self.card(i, light, cx))
                    .when(expanded, |d| d.child(self.actions(i, light, cx)))
            })
            .child(div().flex_1())
            .child(controls)
    }

    fn toolbar(&self, t: &Theme, cx: &mut Context<MobileApp>) -> gpui::Div {
        let chat = self.page == Page::Chat;
        let (button, target) = match self.page {
            Page::Center => ("View chat", Page::Chat),
            Page::Chat if self.from_activity => ("Live Activity", Page::Activity),
            Page::Chat => ("Notifications", Page::Center),
            _ => ("Cancel", Page::Center),
        };
        let hint = match self.page {
            Page::Center => self.result.unwrap_or("Offline preview"),
            Page::Reply(i) | Page::Actions(i)
                if self.live.is_computer(&self.samples[i].session) =>
            {
                "Offline · Laptop draft"
            }
            Page::Reply(i) | Page::Actions(i) if self.samples[i].quiet => {
                "Offline · Quiet Cloud alert"
            }
            Page::Reply(_) | Page::Actions(_) => "Offline · Cloud reply",
            _ => "Offline preview",
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px(px(18.))
            .child(
                div()
                    .text_size(px(13.))
                    .min_w_0()
                    .truncate()
                    .text_color(if chat {
                        t.text_secondary
                    } else {
                        gpui::white().into()
                    })
                    .child(hint),
            )
            .child(
                control("alerts-toggle", button)
                    .px(px(4.))
                    .text_color(if chat { t.text } else { gpui::white().into() })
                    .on_click(cx.listener(move |app, _, _, cx| app.notification_page(target, cx))),
            )
    }

    fn center(&self, light: bool, cx: &mut Context<MobileApp>) -> impl IntoElement {
        let any = self.dismissed.iter().any(|d| *d);
        div()
            .id("alerts-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(12.))
            .pb(px(8.))
            .child(
                div()
                    .flex_none()
                    .text_color(gpui::white())
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(6.))
                    .child(
                        div()
                            .text_size(px(25.))
                            .line_height(px(32.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Notifications"),
                    )
                    .when(any, |d| {
                        d.child(control("alerts-reset", "Replay all").on_click(cx.listener(
                            |app, _, _, cx| {
                                if let Some(demo) = &mut app.notification_demo {
                                    demo.dismissed.fill(false);
                                    demo.result = None;
                                    cx.notify();
                                }
                            },
                        )))
                    }),
            )
            .children(
                (0..self.dismissed.len())
                    .filter(|i| !self.dismissed[*i])
                    .map(|i| self.card(i, light, cx)),
            )
            .when(self.dismissed.iter().all(|d| *d), |d| {
                d.child(
                    div()
                        .py(px(30.))
                        .text_center()
                        .text_color(gpui::white())
                        .child("No notifications"),
                )
            })
    }

    fn input(&self, short: bool, t: &Theme, cx: &mut Context<MobileApp>) -> gpui::Div {
        let enabled = !self.reply.read(cx).text().trim().is_empty();
        div()
            .flex()
            .items_center()
            .flex_none()
            .gap(px(10.))
            .px(px(12.))
            .py(px(if short { 3. } else { 12. }))
            .bg(t.background)
            .text_color(t.text)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family(FONT)
                    .child(self.reply.clone()),
            )
            .child(
                control("alert-send", "Send")
                    .px(px(8.))
                    .text_color(if t.background.l > 0.5 {
                        rgb(0x0058c1)
                    } else {
                        rgb(0x92caff)
                    })
                    .when(!enabled, |d| d.opacity(0.5))
                    .when(enabled, |d| {
                        d.on_click(cx.listener(|app, _, _, cx| app.submit_notification_reply(cx)))
                    }),
            )
    }

    pub(super) fn render(
        &self,
        chat: AnyElement,
        safe: SafeArea,
        short: bool,
        t: &Theme,
        cx: &mut Context<MobileApp>,
    ) -> AnyElement {
        let light = t.background.l > 0.5;
        let root = div().relative().flex().flex_col().flex_1().min_h_0();
        if self.page == Page::Chat {
            return root
                .child(self.toolbar(t, cx))
                .child(chat)
                .into_any_element();
        }
        let surface = root
            .font_family(if cfg!(target_os = "linux") {
                "Inter"
            } else {
                ".SystemUIFont"
            })
            .text_color(rgb(if light { 0x121421 } else { 0xffffff }))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(-safe.top))
                    .bottom(px(-safe.bottom))
                    .bg(rgb(0x24345e))
                    .child(
                        img(self.wallpaper.clone())
                            .size_full()
                            .object_fit(gpui::ObjectFit::Cover),
                    )
                    .when(
                        matches!(
                            self.page,
                            Page::Reply(_) | Page::Actions(_) | Page::Banner { expanded: true, .. }
                        ),
                        |d| d.child(div().absolute().inset_0().bg(gpui::rgba(0x0808098c))),
                    ),
            );
        let activity = self.page == Page::Activity;
        let expanded = activity
            && self.live.surface == live::Surface::Expanded
            && !self.live.current().is_empty();
        let surface = surface.when(safe.top >= 47. && !expanded, |d| {
            d.child(art::status_bar(
                safe,
                activity && self.live.surface == live::Surface::Lock,
            ))
        });
        if activity {
            return surface.child(self.live.render(safe, cx)).into_any_element();
        }
        if let Page::Banner { slot, expanded } = self.page {
            return surface
                .child(self.banner(slot, expanded, light, cx))
                .into_any_element();
        }
        let surface = surface.child(self.toolbar(t, cx));
        match self.page {
            Page::Center => surface
                .child(self.center(light, cx))
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .items_center()
                        .pt(px(7.))
                        .when(safe.bottom == 0., |d| d.pb(px(9.)))
                        .gap(px(4.))
                        .text_color(gpui::white())
                        .child(
                            div()
                                .text_size(px(13.))
                                .child("Tap to open · Hold for actions"),
                        )
                        .child(
                            div().flex().gap(px(6.)).children(
                                [
                                    (
                                        "alerts-banners",
                                        "Banners",
                                        Page::Banner {
                                            slot: 0,
                                            expanded: false,
                                        },
                                    ),
                                    (
                                        "alerts-live",
                                        "Live Activity & Dynamic Island",
                                        Page::Activity,
                                    ),
                                ]
                                .map(|(id, title, target)| {
                                    control(id, title)
                                        .px(px(10.))
                                        .text_size(px(13.))
                                        .bg(gpui::rgba(0x1c1c1ed9))
                                        .rounded_full()
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            app.notification_page(target, cx)
                                        }))
                                }),
                            ),
                        ),
                )
                .into_any_element(),
            Page::Actions(i) | Page::Reply(i) => {
                let replying = self.page == Page::Reply(i);
                surface
                    .child(
                        div()
                            .id(if replying {
                                "alert-reply"
                            } else {
                                "alert-detail"
                            })
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .px(px(12.))
                            .pb(px(12.))
                            .child(div().flex_1())
                            .when(replying && short, |d| {
                                d.child(
                                    div()
                                        .text_color(gpui::white())
                                        .text_size(fs(14.))
                                        .child(self.samples[i].body.clone()),
                                )
                            })
                            .when(!replying || !short, |d| d.child(self.card(i, light, cx)))
                            .when(!replying, |d| {
                                d.child(self.actions(i, light, cx)).child(div().flex_1())
                            }),
                    )
                    .when(replying, |d| d.child(self.input(short, t, cx)))
                    .into_any_element()
            }
            _ => unreachable!(),
        }
    }
}
