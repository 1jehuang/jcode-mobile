//! A login lets us authenticate, not share content with a model provider.
use super::*;

const POLICY: &str = "https://jcode.sh/privacy";
pub(super) const WITHDRAW: &str =
    "Signing out withdraws permission to share with AI on this device.";

/// Only account cleanup and an explicit choice can use these credentials.
pub(super) struct PendingAccount {
    account: Account,
    options: bool,
}

impl PendingAccount {
    pub(super) fn new(account: Account) -> Self {
        Self {
            account,
            options: false,
        }
    }
}

pub(super) fn permission_store(offline: bool) -> Option<PrefsStore> {
    // The desktop phone harness can opt in to the iOS flow, never out of it on iOS.
    let preview = cfg!(all(target_os = "linux", debug_assertions))
        && std::env::var_os("JCODE_MOBILE_PREVIEW_AI_PERMISSION").is_some();
    (!offline && (cfg!(target_os = "ios") || preview)).then(PrefsStore::default_location)
}

pub(super) fn policy_button(t: &Theme) -> gpui::Stateful<gpui::Div> {
    outline_button("privacy-policy", "Privacy Policy", true, t)
        .flex_none()
        .a11y_button("Open Privacy Policy")
        .on_click(|_, _, cx| cx.open_url(POLICY))
}

impl MobileApp {
    pub(super) fn account_for_cleanup(&self) -> Option<&Account> {
        self.account
            .as_ref()
            .or_else(|| self.pending_account.as_ref().map(|p| &p.account))
    }

    pub(super) fn shows_privacy_policy(&self) -> bool {
        cfg!(target_os = "ios") || (cfg!(target_os = "linux") && self.device.is_some())
    }

    pub(super) fn select_reports(&mut self, scope: Option<u64>) {
        self.report_scope = scope;
        if !self.offline {
            jcode_mobile_core::diagnostics::select_ios_reports(scope);
        }
    }

    pub(super) fn stop_reports(&mut self) -> bool {
        if self.report_scope.is_none() {
            return true;
        }
        self.select_reports(None);
        if let (Some(store), Some(account)) = (&self.ai_sharing, &self.account)
            && store.set_reports(account, false).is_err()
        {
            self.toast("Diagnostics stopped, but the setting could not be saved.");
            return false;
        }
        true
    }

    pub(super) fn render_reports_choice(&self, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        const DETAILS: &str = "Help Jcode fix issues by sharing crash reports, app and connection events, timings, device model, and software versions. This is optional and linked to your account.";
        let generation = self.auth_generation;
        let current = self.report_scope;
        let title = if current.is_some() {
            "Diagnostics: On"
        } else {
            "Diagnostics: Off"
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .flex_none()
            .child(
                label(DETAILS, t.text_secondary, 12.)
                    .whitespace_normal()
                    .id("diagnostics-disclosure")
                    .role(gpui::Role::Label)
                    .aria_label(DETAILS),
            )
            .child(
                outline_button("diagnostics-choice", title, true, t)
                    .text_size(self.provider_font(14., title, 0.))
                    .a11y_text_button()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if generation != this.auth_generation || current != this.report_scope {
                            return;
                        }
                        if current.is_some() {
                            this.stop_reports();
                        } else if this
                            .apple_link
                            .as_ref()
                            .is_some_and(|p| p.read(cx).verifying())
                        {
                            this.toast("Finish linking your account first.");
                        } else if let (Some(store), Some(account)) =
                            (&this.ai_sharing, &this.account)
                        {
                            match store.set_reports(account, true) {
                                Ok(scope) => this.select_reports(scope),
                                Err(_) => this.toast("Could not save the diagnostics setting."),
                            }
                        } else if this.offline {
                            // A desktop offline demo has neither a login nor an uploader.
                            this.select_reports(Some(1));
                        }
                        cx.notify();
                    })),
            )
    }

    fn decide_ai_sharing(&mut self, generation: u64, allow: bool, cx: &mut Context<Self>) {
        if generation != self.auth_generation || self.pending_account.is_none() {
            return;
        }
        if !allow {
            self.sign_out(cx);
            return;
        }
        if self.delete_step != 0 || self.pending_account.as_ref().is_some_and(|p| p.options) {
            return;
        }
        let Some(PendingAccount { account, .. }) = self.pending_account.take() else {
            return;
        };
        if let Some(store) = &self.ai_sharing {
            // An unavailable settings file can never silently grant future access.
            // The explicit choice still applies for this session.
            let _ = store.allow_ai_sharing(&account);
        }
        self.activate_account(account, cx);
    }

    fn account_options(&mut self, generation: u64, options: bool, cx: &mut Context<Self>) {
        if generation != self.auth_generation || self.delete_step == 2 {
            return;
        }
        if let Some(pending) = self.pending_account.as_mut() {
            pending.options = options;
            self.delete_step = 0;
            self.delete_error = None;
            cx.notify();
        }
    }

    pub(super) fn render_account_deletion(&self, t: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let generation = self.auth_generation;
        let step = self.delete_step;
        let title = match step {
            0 => "Delete account",
            1 => "Tap again to permanently delete",
            _ => "Deleting account…",
        };
        let enabled = self.account_for_cleanup().is_some() && step < 2;
        const WARNING: &str =
            "Cancels your subscription and erases your jcode.sh account. This cannot be undone.";
        div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                outline_button("delete-account", title, enabled, t)
                    .text_color(t.error)
                    .text_size(self.provider_font(14., title, 0.))
                    .a11y_text_button()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if enabled && generation == this.auth_generation && this.delete_step == step
                        {
                            this.delete_account_tap(cx);
                        }
                    })),
            )
            .when(step == 1, |d| {
                d.child(
                    label(WARNING, t.text_muted, 12.)
                        .whitespace_normal()
                        .id("delete-warning")
                        .role(gpui::Role::Label)
                        .aria_label(WARNING),
                )
            })
            .when_some(self.delete_error.clone(), |d, e| {
                d.child(
                    label(e.clone(), t.error, 12.)
                        .whitespace_normal()
                        .id("delete-error")
                        .role(gpui::Role::Status)
                        .aria_label(e),
                )
            })
    }

    pub(super) fn render_ai_permission(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let generation = self.auth_generation;
        let pending = self.pending_account.as_ref().expect("pending login");
        let title = if pending.options {
            "Account options"
        } else {
            "Share data with AI?"
        };
        let paragraph = |id: &'static str, text: &'static str| {
            label(text, t.text, 14.)
                .id(id)
                .role(gpui::Role::Label)
                .aria_label(text)
                .w_full()
                .min_w_0()
                .flex_none()
                .whitespace_normal()
                .line_height(crate::system::fs(21.))
        };
        let page = div()
            .id(if pending.options {
                "account-options"
            } else {
                "ai-sharing"
            })
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(20.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(div().flex_1().min_h_0())
            .child(
                label(title, t.text_strong, 20.)
                    .id("sharing-title")
                    .role(gpui::Role::Label)
                    .aria_label(title)
                    .flex_none()
                    .whitespace_normal()
                    .line_height(crate::system::fs(28.)),
            )
            .when_some(pending.account.email.clone(), |d, email| {
                d.child(
                    label(email.clone(), t.text_secondary, 13.)
                        .w_full()
                        .flex_none()
                        .truncate()
                        .id("sharing-identity")
                        .role(gpui::Role::Label)
                        .aria_label(email),
                )
            });
        if pending.options {
            return page
                .child(paragraph("sharing-off", "AI sharing is off on this device. You can manage your account without turning it on."))
                .child(policy_button(t))
                .child(outline_button("sharing-back", "Back", self.delete_step < 2, t)
                    .flex_none().a11y_text_button()
                    .on_click(cx.listener(move |this, _, _, cx| this.account_options(generation, false, cx))))
                .child(outline_button("sign-out", "Sign out", true, t)
                    .flex_none().text_color(t.error).a11y_text_button()
                    .on_click(cx.listener(move |this, _, _, cx| this.decide_ai_sharing(generation, false, cx))))
                .child(self.render_account_deletion(t, cx))
                .child(div().flex_1().min_h_0())
                .into_any_element();
        }
        page
            .child(paragraph("sharing-chat", "To answer you, Jcode sends messages, attachments, relevant code and tool results to the AI providers you use, such as OpenAI, Anthropic or Google. This can include personal information."))
            .child(paragraph("sharing-services", "When you dictate, Jcode Cloud streams your audio to Nari for transcription. Live previews can load external sites and share what you enter with them."))
            .child(paragraph("sharing-withdrawal", "Sign out in Settings to withdraw permission on this device."))
            .child(policy_button(t))
            .child(outline_button("allow-ai-sharing", "Allow sharing", true, t)
                .flex_none().a11y_text_button()
                .on_click(cx.listener(move |this, _, _, cx| this.decide_ai_sharing(generation, true, cx))))
            .child(outline_button("decline-ai-sharing", "Decline and sign out", true, t)
                .flex_none().text_size(self.provider_font(14., "Decline and sign out", 0.)).a11y_text_button()
                .on_click(cx.listener(move |this, _, _, cx| this.decide_ai_sharing(generation, false, cx))))
            .child(outline_button("sharing-account", "Account options", true, t)
                .flex_none().a11y_text_button()
                .on_click(cx.listener(move |this, _, _, cx| this.account_options(generation, true, cx))))
            .child(div().flex_1().min_h_0())
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::account_coverage::{account, draw, mount, settle_settings_fixture, tap};
    use gpui::TestAppContext;

    fn isolated_store() -> (PrefsStore, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "jm-sharing-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir(&path).unwrap();
        (PrefsStore::new(path.join("prefs.json")), path)
    }

    #[gpui::test]
    fn privacy_links_and_ai_permission_guard_the_actual_login(cx: &mut TestAppContext) {
        let (store, dir) = isolated_store();
        let (view, cx) = mount(cx);
        tap(cx, "privacy-policy");
        assert_eq!(cx.cx.opened_url().as_deref(), Some(POLICY));
        view.update(cx, |app, cx| {
            app.ai_sharing = Some(store);
            let generation = app.begin_auth();
            app.complete_sign_in(generation, Ok(SignInOutcome::Authenticated(account())), cx);
            assert!(app.pending_account.is_some() && app.account.is_none());
            assert!(app.connection.is_none() && app.screen == Screen::SignIn);
            app.on_push(
                crate::notify::PushEvent::Reply {
                    session_id: "example".into(),
                    text: "must not send".into(),
                },
                cx,
            );
            for url in [
                "jcode://ask?text=unsent",
                "jcode://draft?text=unsent",
                "jcode://session/test",
            ] {
                app.on_deep_link(crate::ios_ext::parse(url).unwrap(), cx);
            }
            assert!(app.composer.read(cx).text().is_empty());
            assert_eq!(app.tab_order, vec![app.active_tab]);
            assert!(app.auto_send.is_none() && app.session.session_id.is_none());
        });
        tap(cx, "privacy-policy");
        view.read_with(cx, |app, _| assert!(app.account.is_none()));
        tap(cx, "allow-ai-sharing");
        view.update(cx, |app, cx| {
            assert!(app.account.is_some() && app.pending_account.is_none());
            assert!(
                app.ai_sharing
                    .as_ref()
                    .unwrap()
                    .allows_ai_sharing(&account())
            );
            app.adopt_account(account(), cx);
            assert!(app.screen == Screen::Chat && app.account.is_some());
            app.screen = Screen::Settings;
            cx.notify();
        });
        settle_settings_fixture(&view, cx);
        tap(cx, "settings-account");
        tap(cx, "privacy-policy");
        assert_eq!(cx.cx.opened_url().as_deref(), Some(POLICY));
        view.read_with(cx, |app, _| assert!(app.report_scope.is_none()));
        tap(cx, "diagnostics-choice");
        view.read_with(cx, |app, _| {
            assert!(app.report_scope.is_some());
            assert_eq!(
                app.report_scope,
                app.ai_sharing.as_ref().unwrap().report_scope(&account())
            );
        });
        tap(cx, "diagnostics-choice");
        view.read_with(cx, |app, _| {
            assert!(app.report_scope.is_none());
            assert!(
                app.account.is_some()
                    && app
                        .ai_sharing
                        .as_ref()
                        .unwrap()
                        .allows_ai_sharing(&account())
            );
        });
        tap(cx, "diagnostics-choice");
        tap(cx, "sign-out");
        view.read_with(cx, |app, _| {
            assert!(app.account.is_none());
            assert!(app.report_scope.is_none());
            assert!(
                !app.ai_sharing
                    .as_ref()
                    .unwrap()
                    .allows_ai_sharing(&account())
            );
        });
        let _ = std::fs::remove_dir_all(dir);
    }

    #[gpui::test]
    fn diagnostics_stop_even_when_the_settings_file_cannot_be_replaced(cx: &mut TestAppContext) {
        let (store, dir) = isolated_store();
        store.allow_ai_sharing(&account()).unwrap();
        store.set_reports(&account(), true).unwrap();
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.ai_sharing = Some(store);
            app.adopt_account(account(), cx);
            assert!(app.report_scope.is_some());
            app.screen = Screen::Settings;
            cx.notify();
        });
        std::fs::create_dir(dir.join("ai-sharing-v1.tmp")).unwrap();
        settle_settings_fixture(&view, cx);
        tap(cx, "settings-account");
        tap(cx, "diagnostics-choice");
        view.read_with(cx, |app, _| {
            assert!(app.report_scope.is_none() && app.account.is_some());
            assert!(
                app.ai_sharing
                    .as_ref()
                    .unwrap()
                    .report_scope(&account())
                    .is_none()
            );
        });
        let _ = std::fs::remove_dir_all(dir);
    }

    #[gpui::test]
    fn account_controls_work_without_ai_on_a_small_phone(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1.8, true, true);
        let (store, dir) = isolated_store();
        let (view, cx) = mount(cx);
        cx.simulate_resize(gpui::size(px(320.), px(568.)));
        view.update(cx, |app, cx| {
            app.device = Some((320., 568.));
            app.ai_sharing = Some(store);
            let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            app.browser_login = Some(cancel.clone());
            app.complete_browser_sign_in(&cancel, Ok(account()), cx);
            assert_eq!(app.account_for_cleanup(), Some(&account()));
            assert!(app.account.is_none());
        });
        tap(cx, "privacy-policy");
        assert_eq!(cx.cx.opened_url().as_deref(), Some(POLICY));
        for id in [
            "privacy-policy",
            "allow-ai-sharing",
            "decline-ai-sharing",
            "sharing-account",
        ] {
            let bounds = cx.debug_bounds(id).unwrap();
            assert!(
                bounds.left() >= px(0.)
                    && bounds.right() <= px(320.)
                    && bounds.size.height >= px(44.),
                "{id}: {bounds:?}"
            );
        }
        tap(cx, "sharing-account");
        tap(cx, "delete-account");
        view.update(cx, |app, cx| {
            assert_eq!(
                app.delete_step, 0,
                "never execute a deletion in an offline test"
            );
            app.delete_step = 1;
            app.decide_ai_sharing(app.auth_generation, true, cx);
            assert!(app.account.is_none());
            cx.notify();
        });
        tap(cx, "sharing-back");
        view.read_with(cx, |app, _| assert_eq!(app.delete_step, 0));
        tap(cx, "sharing-account");
        view.update(cx, |app, cx| {
            app.delete_step = 2;
            app.complete_account_deletion(
                &account(),
                app.auth_generation,
                Err("Fixture error".into()),
                cx,
            );
            assert_eq!(app.delete_error.as_deref(), Some("Fixture error"));
            assert!(app.account.is_none());
            let stale = app.auth_generation;
            app.adopt_account(account(), cx);
            assert!(app.delete_error.is_none());
            app.account_options(app.auth_generation, true, cx);
            app.delete_step = 2;
            app.complete_account_deletion(&account(), stale, Ok(()), cx);
            assert!(app.pending_account.is_some());
            app.complete_account_deletion(&account(), app.auth_generation, Ok(()), cx);
            assert!(app.account_for_cleanup().is_none() && app.connection.is_none());
        });
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[gpui::test]
    fn decline_and_stale_permission_never_activate_another_login(cx: &mut TestAppContext) {
        let (store, dir) = isolated_store();
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.ai_sharing = Some(store);
            app.adopt_account(account(), cx);
            let stale = app.auth_generation;
            let mut other = account();
            other.api_key = "different-fixture".into();
            app.adopt_account(other, cx);
            app.decide_ai_sharing(stale, true, cx);
            assert!(app.account.is_none() && app.pending_account.is_some());
            app.on_push(crate::notify::PushEvent::Token("fixture-token".into()), cx);
            app.live_tokens.push("previous-registration".into());
        });
        draw(cx);
        tap(cx, "decline-ai-sharing");
        view.read_with(cx, |app, _| {
            assert!(app.account.is_none() && app.pending_account.is_none());
            assert!(app.screen == Screen::SignIn && app.connection.is_none());
            assert!(app.auto_send.is_none());
            assert!(app.live_tokens.is_empty());
        });
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }
}
