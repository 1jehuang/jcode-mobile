//! Settings contains account and device controls, not a second session inspector.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Section {
    Account,
    Devices,
    Cloud,
    Gestures,
    GitHub,
}

impl MobileApp {
    pub(super) fn set_settings_section(&mut self, section: Option<Section>) {
        // A second tap may only confirm a warning the user is still looking at.
        // Never interrupt an in-flight deletion or the separate sign-in flow.
        if self.settings_section == Some(Section::Account)
            && self.delete_step == 1
            && self.pending_account.is_none()
        {
            self.delete_step = 0;
        }
        if section == Some(Section::GitHub) {
            self.load_github_settings();
        }
        self.settings_section = section;
    }

    fn account_settings(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let identity = self.account.as_ref().map(account_profile::login_label);
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .when_some(identity, |panel, name| {
                panel.child(
                    label(name.clone(), t.text_secondary, 12.)
                        .id("settings-identity")
                        .max_w_full()
                        .truncate()
                        .role(gpui::Role::Label)
                        .aria_label(name),
                )
            })
            .children(self.saved_defaults(t, cx))
            .children(self.render_apple_link(cx))
            .when(self.shows_privacy_policy(), |panel| {
                panel
                    .when(self.ai_sharing.is_some() || self.offline, |p| {
                        p.child(self.render_reports_choice(t, cx))
                    })
                    .child(privacy::policy_button(t))
                    .child(
                        label(privacy::WITHDRAW, t.text_secondary, 12.)
                            .id("sharing-withdrawal")
                            .whitespace_normal()
                            .role(gpui::Role::Label)
                            .aria_label(privacy::WITHDRAW),
                    )
            })
            .child(
                outline_button("sign-out", "Sign out", true, t)
                    .text_color(t.error)
                    .a11y_text_button()
                    .on_click(cx.listener(|this, _, _, cx| this.sign_out(cx))),
            )
            .child(self.render_account_deletion(t, cx))
            .into_any_element()
    }

    fn device_settings(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(self.render_ring_setting(t, cx))
            .when(self.offline || cfg!(any(target_os = "ios", test)), |d| {
                d.child(self.render_wearables_setting(t, cx))
            })
            .when(
                cfg!(target_os = "ios")
                    || (cfg!(target_os = "linux") && self.offline && self.device.is_some()),
                |d| d.child(self.render_dictation_settings(t, cx)),
            )
            .into_any_element()
    }

    pub(super) fn render_settings(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .min_h(px(48.))
            .px(px(14.))
            .bg(t.background)
            .child(
                div()
                    .id("back")
                    .debug_selector(|| "back".into())
                    .a11y_button("Back")
                    .min_h(px(44.))
                    .min_w(px(48.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .child(label("‹ back", t.text_strong, 13.))
                    .on_click(cx.listener(|this, _, window, cx| {
                        window.blur(cx);
                        window.dismiss_virtual_keyboard();
                        this.feel_back();
                        cx.notify();
                    })),
            )
            .child(div().flex_1().flex().justify_center().child(label(
                "settings",
                t.text_strong,
                13.,
            )))
            .child(div().w(px(48.)));

        let mut list = div()
            .flex()
            .flex_col()
            .min_w_0()
            .flex_none()
            .px(px(12.))
            .rounded(px(12.))
            .ink_border(12., t.text_muted);
        for (section, id, title) in [
            (Section::Account, "settings-account", "Account & privacy"),
            (Section::Devices, "settings-devices", "Devices"),
            (Section::Cloud, "settings-cloud", "Cloud machine"),
            (Section::Gestures, "gesture-guide", "Gesture guide"),
            (Section::GitHub, "settings-github", "GitHub"),
        ] {
            let expanded = self.settings_section == Some(section);
            let action = if expanded { "Collapse" } else { "Show" };
            let row = div()
                .id(id)
                .debug_selector(move || id.into())
                .a11y_button(format!("{action} {title}"))
                .w_full()
                .min_h(px(52.))
                .py(px(8.))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .cursor_pointer()
                .active(|d| d.bg(t.surface))
                .child(
                    label(title, t.text_strong, 14.)
                        .min_w_0()
                        .flex_1()
                        .whitespace_normal(),
                )
                .child(label(
                    if expanded { "▴" } else { "▾" },
                    t.text_secondary,
                    14.,
                ))
                .on_click(cx.listener(move |this, _, window, cx| {
                    window.blur(cx);
                    window.dismiss_virtual_keyboard();
                    this.set_settings_section((!expanded).then_some(section));
                    cx.notify();
                }));
            if section != Section::Account {
                list = list.child(ink_divider(t.border));
            }
            list = list.child(row);
            if expanded {
                let content = match section {
                    Section::Account => self.account_settings(t, cx),
                    Section::Devices => self.device_settings(t, cx),
                    Section::Cloud => self.render_cloud_machine(t, cx),
                    Section::Gestures => gesture_map(t).into_any_element(),
                    Section::GitHub => self.render_github_settings(t, cx),
                };
                list = list.child(div().flex_none().pb(px(16.)).child(content));
            }
        }
        let page = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .p(px(16.))
            .child(list)
            .when(private_firefox::available(), |panel| {
                panel.child(
                    outline_button("private-firefox", "Private Firefox", true, t)
                        .a11y_text_button()
                        .on_click(cx.listener(|this, _, _, cx| this.private_firefox(None, cx))),
                )
            });
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .child(
                div()
                    .id("settings")
                    .flex_1()
                    .overflow_y_scroll()
                    .child(page),
            )
            .into_any_element()
    }
}
