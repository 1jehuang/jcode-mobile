//! Offline, desktop-only Notification Center. The same .apns files can be
//! dropped into Apple's Simulator. Only the system UI and chats are mocked:
//! taps and inline replies go through the app's normal push route.

use super::*;
use crate::notify::PushEvent;
use crate::system::fs;
use gpui::{FontWeight, img, rgb};
use jcode_mobile_core::ApiEvent;
use std::sync::Arc;

#[cfg(test)]
mod tests;

const FIXTURES: [&str; 4] = [
    include_str!("notification_demo/turn_done.apns"),
    include_str!("notification_demo/turn_error.apns"),
    include_str!("notification_demo/needs_input.apns"),
    include_str!("notification_demo/wake.apns"),
];

#[derive(Clone)]
struct Sample {
    session: String,
    title: SharedString,
    subtitle: SharedString,
    body: SharedString,
    input: bool,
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
        }
    }

    fn seed(&self, session: &mut SessionState) {
        session.session_id = Some(self.session.clone());
        session.session_title = Some(self.title.split(" · ").next().unwrap().into());
        session.phase = ConnectionPhase::Connected;
        session.apply_synced_messages(
            serde_json::from_value(serde_json::json!([
                {"seq": 1, "role": "assistant", "text": self.body.as_ref()}
            ]))
            .unwrap(),
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Center,
    Reply(usize),
    Chat,
}

pub(super) struct State {
    samples: [Sample; FIXTURES.len()],
    page: Page,
    pub(super) reply: Entity<TextInput>,
    icon: Arc<gpui::Image>,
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
        let samples = FIXTURES.map(Sample::from_fixture);
        for (index, sample) in samples.iter().enumerate() {
            if index != 0 {
                self.insert_empty_tab_after(self.active_tab, cx);
            }
            sample.seed(&mut self.session);
        }
        let reply = cx.new(|cx| {
            let mut field = TextInput::new("Message jcode", cx);
            field.config.input_action = gpui::TextInputAction::Send;
            field
        });
        cx.subscribe(&reply, |app, _, event, cx| match event {
            TextInputEvent::Submit => app.submit_notification_reply(cx),
            _ => cx.notify(),
        })
        .detach();
        self.notification_demo = Some(Box::new(State {
            samples,
            page: Page::Center,
            reply,
            icon: Arc::new(gpui::Image::from_bytes(
                gpui::ImageFormat::Png,
                include_bytes!("../../ios-res/AppIcon60x60@2x.png").to_vec(),
            )),
        }));
    }

    fn notification_page(&mut self, page: Page, cx: &mut Context<Self>) {
        let Some(demo) = &mut self.notification_demo else {
            return;
        };
        demo.reply.update(cx, |input, cx| input.set_text("", cx));
        demo.page = page;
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
        self.notification_page(Page::Chat, cx);
    }
}

impl State {
    fn card(&self, i: usize, t: &Theme, blue: Hsla, cx: &mut Context<MobileApp>) -> gpui::Div {
        let sample = &self.samples[i];
        // Like app::banner, keep the labels in a width-constrained block. GPUI
        // can measure wrapped height but paint unwrapped text in a flex item.
        let title = div()
            .relative()
            .pr(px(32.))
            .child(
                div()
                    .w_full()
                    .whitespace_normal()
                    .text_size(fs(15.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.text_strong)
                    .child(sample.title.clone()),
            )
            .child(
                div()
                    .absolute()
                    .right_0()
                    .top_0()
                    .text_size(px(12.))
                    .text_color(t.text_secondary)
                    .child("now"),
            );
        let text = div()
            .pl(px(51.))
            .text_size(fs(14.))
            .line_height(fs(19.))
            .when(sample.input, |d| {
                d.child(
                    div()
                        .text_size(fs(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(blue)
                        .child("TIME SENSITIVE"),
                )
            })
            .child(title)
            .child(
                div()
                    .w_full()
                    .whitespace_normal()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(sample.subtitle.clone()),
            )
            .child(
                div()
                    .w_full()
                    .whitespace_normal()
                    .child(sample.body.clone()),
            );
        let content = div()
            .relative()
            .w_full()
            .p(px(13.))
            .child(
                div()
                    .absolute()
                    .left(px(13.))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .child(img(self.icon.clone()).size(px(40.)).rounded(px(9.))),
            )
            .child(text);
        let rule = with_alpha(t.text, 0.12);
        let card = div()
            .flex_none()
            .bg(with_alpha(t.raised, 0.82))
            .rounded(px(21.))
            .border_1()
            .border_color(rule);
        if self.page == Page::Reply(i) {
            return card.child(content);
        }

        // Expose the category's actions directly instead of requiring a long press.
        let open = || {
            cx.listener(move |app, _: &gpui::ClickEvent, _, cx| {
                app.notification_action(i, None, cx)
            })
        };
        let action = |name: &'static str| {
            div()
                .id((name, i))
                .debug_selector(move || format!("alert-{name}-{i}"))
                .a11y_text_button()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .h(px(44.))
                .cursor_pointer()
                .text_size(fs(15.).min(px(18.)))
                .text_color(blue)
                .active(|d| d.bg(t.selection))
                .child(name)
        };
        let focus = self.reply.focus_handle(cx);
        let reply = action(if sample.input { "Answer" } else { "Reply" }).on_click(cx.listener(
            move |app, _, window, cx| {
                app.notification_page(Page::Reply(i), cx);
                window.focus(&focus, cx);
            },
        ));
        let actions = div()
            .flex()
            .border_t_1()
            .border_color(rule)
            .child(reply)
            .when(!sample.input, |d| {
                d.child(
                    action("Continue").on_click(cx.listener(move |app, _, _, cx| {
                        app.notification_action(i, Some("Continue".into()), cx);
                    })),
                )
            })
            .child(action("Open").on_click(open()));
        card.child(
            content
                .id(("alert", i))
                .debug_selector(move || format!("alert-{i}"))
                .a11y_text_button()
                .cursor_pointer()
                .on_click(open()),
        )
        .child(actions)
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
        let blue: Hsla = rgb(if light { 0x0058c1 } else { 0x92caff }).into();
        let (button, target) = match self.page {
            Page::Center => ("Done", Page::Chat),
            Page::Reply(_) => ("Cancel", Page::Center),
            Page::Chat => ("Notifications", Page::Center),
        };
        // In landscape, a keyboard can leave less than one card's height.
        // Keep the destination and the message instead of clipping the card.
        let caption: SharedString = match self.page {
            Page::Reply(i) if short => self.samples[i].title.clone(),
            _ => "Offline preview".into(),
        };
        let header = div()
            .font_family(".SystemUIFont")
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .px(px(18.))
            .child(
                div()
                    .text_size(fs(13.).min(px(16.)))
                    .text_color(t.text_secondary)
                    .child(caption),
            )
            .child(
                div()
                    .id("alerts-toggle")
                    .debug_selector(|| "alerts-toggle".into())
                    .a11y_text_button()
                    .flex()
                    .items_center()
                    .h(px(44.))
                    .px(px(6.))
                    .cursor_pointer()
                    .text_size(fs(15.).min(px(18.)))
                    .text_color(blue)
                    .child(button)
                    .on_click(cx.listener(move |app, _, _, cx| app.notification_page(target, cx))),
            );
        let root = div().flex().flex_col().flex_1().min_h_0();
        if self.page == Page::Chat {
            return root.child(header).child(chat).into_any_element();
        }

        let replying = matches!(self.page, Page::Reply(_));
        let list = div()
            .id(if replying {
                "alert-detail"
            } else {
                "alerts-list"
            })
            .min_h_0()
            .flex_1()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(12.))
            .pb(px(12.));
        let list = if let Page::Reply(i) = self.page {
            if short {
                list.child(
                    div()
                        .w_full()
                        .whitespace_normal()
                        .text_size(fs(14.))
                        .line_height(fs(19.))
                        .child(self.samples[i].body.clone()),
                )
            } else {
                list.child(self.card(i, t, blue, cx))
            }
        } else {
            list.child(
                div()
                    .flex_none()
                    .pl(px(6.))
                    .text_size(fs(26.).min(px(33.)))
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.text_strong)
                    .child("Notifications"),
            )
            .children((0..self.samples.len()).map(|i| self.card(i, t, blue, cx)))
        };
        let backdrop: Hsla = rgb(if light { 0xbdd8fa } else { 0x304060 }).into();
        let background = div()
            .absolute()
            .left_0()
            .right_0()
            .top(px(-safe.top))
            .bottom(px(-safe.bottom))
            .bg(gpui::linear_gradient(
                160.,
                gpui::linear_color_stop(t.background, 0.),
                gpui::linear_color_stop(backdrop, 1.),
            ));
        root.relative()
            .font_family(".SystemUIFont")
            .child(background)
            .child(header)
            .child(list)
            .when(replying, |d| {
                let enabled = !self.reply.read(cx).text().trim().is_empty();
                let send = div()
                    .id("alert-send")
                    .debug_selector(|| "alert-send".into())
                    .a11y_text_button()
                    .h(px(44.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .text_color(blue)
                    .child("Send")
                    .when(!enabled, |d| d.opacity(0.5))
                    .when(enabled, |d| {
                        d.cursor_pointer().on_click(
                            cx.listener(|app, _, _, cx| app.submit_notification_reply(cx)),
                        )
                    });
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(10.))
                        .px(px(12.))
                        .py(px(if short { 3. } else { 12. }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(FONT)
                                .child(self.reply.clone()),
                        )
                        .child(send),
                )
            })
            .into_any_element()
    }
}
