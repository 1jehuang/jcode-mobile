//! Opt-in Git access for mobile Cloud turns. The UI keeps only display state.
use super::*;
use jcode_mobile_core::github;

const ACCESS: &str =
    "During a turn, sandbox code can fetch and push to your selected repositories.";
const SECURITY: &str = "Your phone stores the token securely. Only the Jcode runtime gets it for new mobile Cloud turns, never the agent or sandbox.";
const SETUP: &str = "Create a fine-grained token. Choose “Only select repositories” and set Contents to “Read and write”. Paste here, never in chat. This clears the copied token.";
const DISCONNECT: &str =
    "Disconnecting affects future turns only. To revoke the token, manage it on GitHub.";
const COPY_FIRST: &str = "Copy a fine-grained GitHub token first, then try again.";
const VERIFY_FAILED: &str =
    "Could not verify with GitHub. Check the token and your connection, then try again.";
const SAVE_FAILED: &str = "Could not save the token securely. Unlock your phone and try again.";
const REMOVE_FAILED: &str = "Could not disconnect. Try again or revoke the token on GitHub.";

#[derive(Default)]
pub(super) struct State {
    login: Option<String>,
    checking: bool,
    error: Option<&'static str>,
}

// Take ownership of one text item, never a list of paths, a photo, or a
// concatenation of multiple clipboard items. Core validates the token itself.
fn clipboard_token(item: gpui::ClipboardItem) -> Option<String> {
    let mut entries = item.into_entries();
    let (Some(gpui::ClipboardEntry::String(text)), None) = (entries.next(), entries.next()) else {
        return None;
    };
    let mut token = text.into_text();
    token.truncate(token.trim_end().len());
    token.drain(..token.len() - token.trim_start().len());
    token.starts_with("github_pat_").then_some(token)
}

impl MobileApp {
    /// Keep the same offline chat and drawer interaction on builds that predate
    /// this section. Only the synthetic display state changes when Settings opens.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    pub(super) fn seed_github_preview(&mut self, demo: &str) {
        if !self.offline {
            return;
        }
        let mut state = State::default();
        match demo {
            "todos-github" => (),
            "todos-github-checking" => state.checking = true,
            "todos-github-connected" => state.login = Some("octocat".into()),
            "todos-github-error" => state.error = Some(VERIFY_FAILED),
            _ => return,
        }
        self.github = state;
        self.set_settings_section(Some(settings::Section::GitHub));
    }

    fn github_account(&self) -> Option<&Account> {
        self.account.as_ref().filter(|a| github::supported(a))
    }

    pub(super) fn load_github_settings(&mut self) {
        // Look up the display name once on opening, never on each frame.
        if !self.offline {
            self.github.login = self.github_account().and_then(github::connected);
        }
    }

    fn github_action(&self, generation: u64) -> Option<&Account> {
        if self.offline
            || self.auth_generation != generation
            || self.screen != Screen::Settings
            || self.settings_section != Some(settings::Section::GitHub)
        {
            return None;
        }
        self.github_account()
    }

    fn github_result(
        &mut self,
        result: Result<Option<String>, &'static str>,
        cx: &mut Context<Self>,
    ) {
        self.github.checking = false;
        match result {
            Ok(login) => {
                self.github.login = login;
                self.github.error = None;
                haptics::play(Haptic::Success);
            }
            Err(message) => {
                // A failed removal must not look like a successful disconnect.
                self.github.error = Some(message);
                haptics::play(Haptic::Error);
            }
        }
        cx.notify();
    }

    fn paste_and_connect_github(&mut self, generation: u64, cx: &mut Context<Self>) {
        if self.github.checking || self.github.login.is_some() {
            return;
        }
        let Some(account) = self.github_action(generation).cloned() else {
            return;
        };
        if self.phone_offline() {
            return self.github_result(Err("Connect to the internet to verify with GitHub."), cx);
        }
        // The only pasteboard read is a direct consequence of this button tap.
        let Some(token) = cx.read_from_clipboard().and_then(clipboard_token) else {
            return self.github_result(Err(COPY_FIRST), cx);
        };
        // Do this in the tap, not after the HTTP request: the user could
        // have copied something else by then. Leave ordinary prose alone.
        if token.len() >= "github_pat_".len() + 20
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            // GPUI represents empty text as None, a no-op for UIPasteboard.
            // A space instead forces a real replacement.
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(" ".into()));
        }
        self.github.checking = true;
        self.github.error = None;
        haptics::play(Haptic::Light);
        cx.notify();
        let task = cx.background_spawn(async move { github::verify(token).ok() });
        cx.spawn(async move |this, cx| {
            let verified = task.await;
            this.update(cx, |this, cx| {
                this.complete_github_check(&account, generation, verified, cx);
            })
            .ok();
        })
        .detach();
    }

    fn complete_github_check(
        &mut self,
        expected: &Account,
        generation: u64,
        verified: Option<github::Login>,
        cx: &mut Context<Self>,
    ) {
        // A login can be replaced (even with the same account) while GitHub
        // verifies. Only the original login may commit anything to secure storage.
        let Some(account) = self.github_account() else {
            return;
        };
        if self.offline
            || !self.github.checking
            || self.auth_generation != generation
            || !account_profile::same_account(Some(account), expected)
        {
            return;
        }
        let result = verified.ok_or(VERIFY_FAILED).and_then(|login| {
            // Save the latest profile, not an older copy from before the request.
            github::connect(account, login).map_err(|_| SAVE_FAILED)?;
            github::connected(account).map(Some).ok_or(SAVE_FAILED)
        });
        self.github_result(result, cx);
    }

    fn disconnect_github(&mut self, generation: u64, cx: &mut Context<Self>) {
        if self.github.login.is_none() {
            return;
        }
        let Some(account) = self.github_action(generation) else {
            return;
        };
        let result = github::disconnect(account)
            .map(|()| None)
            .map_err(|_| REMOVE_FAILED);
        self.github_result(result, cx);
    }

    pub(super) fn render_github_settings(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let generation = self.auth_generation;
        let copy = |id: &'static str, text: &'static str| {
            label(text, t.text_secondary, 12.)
                .id(id)
                .debug_selector(move || id.into())
                .whitespace_normal()
                .role(gpui::Role::Label)
                .aria_label(text)
        };
        if !self.offline && self.github_account().is_none() {
            return copy(
                "github-unavailable",
                "Connect GitHub in the mobile app with a Jcode Cloud account.",
            )
            .into_any_element();
        }
        let link = |id: &'static str, title: &'static str, url: &'static str| {
            outline_button(id, title, true, t)
                .flex_none()
                .text_size(self.provider_font(14., title, 16.))
                .a11y_text_button()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.github_action(generation).is_some() {
                        cx.open_url(url);
                    }
                }))
        };
        let mut panel = div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(10.))
            .when_some(self.github.login.as_ref(), |panel, login| {
                let identity = format!("Connected as @{login}");
                panel.child(
                    label(identity.clone(), t.text_strong, 13.)
                        .id("github-identity")
                        .debug_selector(|| "github-identity".into())
                        .max_w_full()
                        .whitespace_normal()
                        .role(gpui::Role::Status)
                        .aria_label(identity),
                )
            })
            .child(copy("github-access", ACCESS))
            .child(copy("github-security", SECURITY));
        if self.github.login.is_some() {
            panel = panel.child(copy("github-revocation", DISCONNECT)).child(
                outline_button("github-disconnect", "Disconnect", true, t)
                    .flex_none()
                    .text_color(t.error)
                    .a11y_button("Disconnect GitHub for future turns")
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.disconnect_github(generation, cx)),
                    ),
            );
        } else {
            let checking = self.github.checking;
            let title = if checking {
                "Verifying…"
            } else {
                "Paste and connect"
            };
            panel = panel
                .child(copy("github-setup", SETUP))
                .child(link(
                    "github-create",
                    "Create token on GitHub",
                    github::CREATE_URL,
                ))
                .child(
                    outline_button("github-connect", title, !checking, t)
                        .flex_none()
                        .text_size(self.provider_font(14., title, 16.))
                        .when(checking, |b| {
                            b.text_color(t.text_secondary)
                                .role(gpui::Role::Status)
                                .aria_label("Verifying token with GitHub")
                        })
                        .when(!checking, |b| {
                            b.a11y_button("Paste and connect to GitHub")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.paste_and_connect_github(generation, cx)
                                }))
                        }),
                );
        }
        panel
            .when_some(self.github.error, |panel, message| {
                panel.child(
                    copy("github-error", message)
                        .text_color(t.error)
                        .role(gpui::Role::Status),
                )
            })
            .child(link(
                "github-manage",
                "Manage tokens on GitHub",
                github::MANAGE_URL,
            ))
            .into_any_element()
    }
}

#[cfg(all(test, not(any(target_os = "ios", target_os = "android"))))]
mod tests {
    use super::*;
    use account_coverage::{account, mount, settle_settings_fixture, tap};
    use gpui::{ClipboardItem, TestAppContext};

    fn phone_account() -> Account {
        Account {
            api_base: cloud::DEFAULT_API_BASE.into(),
            ..account()
        }
    }

    #[test]
    fn github_clipboard_ignores_other_text_and_trims_whitespace() {
        let paste = |s: &str| clipboard_token(ClipboardItem::new_string(s.into()));
        for unrelated in [
            "",
            "\n",
            "a private draft",
            "ghp_classic",
            "text github_pat_!",
        ] {
            assert!(paste(unrelated).is_none());
        }
        assert_eq!(paste("  github_pat_!\r\n").as_deref(), Some("github_pat_!"));
    }

    #[gpui::test]
    fn github_custom_origin_cannot_offer_paste(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.screen = Screen::Settings;
            app.account = Some(account());
            app.offline = false;
            cx.notify();
        });
        settle_settings_fixture(&view, cx);
        tap(cx, "settings-github");
        assert!(cx.debug_bounds("github-unavailable").is_some());
        for id in [
            "github-create",
            "github-connect",
            "github-manage",
            "github-disconnect",
        ] {
            assert!(cx.debug_bounds(id).is_none());
        }
        view.update(cx, |app, _| app.offline = true);
    }

    // Only debug desktop builds can exercise the phone's account gate.
    #[cfg(debug_assertions)]
    #[gpui::test]
    fn github_links_and_paste_require_explicit_taps(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            // Only the GPUI test platform handles clipboard and URL requests.
            // This synthetic account has never been activated in secure storage.
            app.account = Some(phone_account());
            app.screen = Screen::Settings;
            app.offline = false;
            app.composer
                .update(cx, |input, cx| input.set_text("unsent draft", cx));
            cx.write_to_clipboard(ClipboardItem::new_string("another private draft".into()));
            cx.notify();
        });
        settle_settings_fixture(&view, cx);
        assert!(cx.debug_bounds("github-connect").is_none());
        tap(cx, "settings-github");
        assert!(cx.debug_bounds("github-error").is_none());
        assert!(cx.cx.opened_url().is_none());
        tap(cx, "github-create");
        assert_eq!(cx.cx.opened_url().as_deref(), Some(github::CREATE_URL));
        tap(cx, "github-manage");
        assert_eq!(cx.cx.opened_url().as_deref(), Some(github::MANAGE_URL));
        tap(cx, "github-connect");
        view.read_with(cx, |app, _| assert_eq!(app.github.error, Some(COPY_FIRST)));
        cx.update(|_, cx| {
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some("another private draft")
            );
        });
        // Overlong synthetic token: consumed from the clipboard but always
        // rejected locally. No network request is possible in this test.
        cx.update(|_, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(format!(
                "github_pat_{}",
                "a".repeat(245)
            )))
        });
        tap(cx, "github-connect");
        cx.run_until_parked();
        view.update(cx, |app, cx| {
            assert_eq!(app.github.error, Some(VERIFY_FAILED));
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some(" ")
            );
            assert!(!app.github.checking && app.github.login.is_none());
            assert_eq!(app.composer.read(cx).text(), "unsent draft");
            assert!(app.session.transcript.is_empty() && app.login_token.is_none());
            app.offline = true;
        });
        tap(cx, "settings-cloud");
        assert!(cx.debug_bounds("github-connect").is_none());
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn github_results_belong_to_one_login(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            let expected = phone_account();
            app.account = Some(expected.clone());
            app.github.checking = true;
            let old = app.auth_generation;
            app.adopt_account(expected.clone(), cx);
            assert!(!app.github.checking);
            let current = app.auth_generation;
            app.github.checking = true;
            app.offline = false;
            app.complete_github_check(&expected, old, None, cx);
            let mut other = expected.clone();
            other.api_key.push_str("-other");
            app.complete_github_check(&other, current, None, cx);
            app.complete_github_check(&account(), current, None, cx);
            assert!(app.github.checking && app.github.error.is_none());
            app.complete_github_check(&expected, current, None, cx);
            assert_eq!(app.github.error, Some(VERIFY_FAILED));
            app.offline = true;

            // Model the secure-store results without creating a token.
            app.github_result(Ok(Some("octocat".into())), cx);
            app.github_result(Err(REMOVE_FAILED), cx);
            assert_eq!(app.github.login.as_deref(), Some("octocat"));
            assert_eq!(app.github.error, Some(REMOVE_FAILED));
            app.github_result(Ok(None), cx);
            assert!(app.github.login.is_none() && app.github.error.is_none());
            app.github_result(Ok(Some("octocat".into())), cx);
            app.adopt_account(other, cx);
            assert!(app.github.login.is_none());
            app.github_result(Ok(Some("new-owner".into())), cx);
            app.sign_out(cx);
            assert!(app.github.login.is_none() && app.github.error.is_none());
        });
    }

    #[gpui::test]
    fn github_previews_are_offline_and_fit_the_phone(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1., true, false);
        let (view, cx) = mount(cx);
        for demo in [
            "todos-github",
            "todos-github-checking",
            "todos-github-error",
            "todos-github-connected",
        ] {
            let connected = demo == "todos-github-connected";
            view.update(cx, |app, cx| {
                app.safe = SafeArea {
                    top: 47.,
                    bottom: 34.,
                };
                app.screen = Screen::Settings;
                app.seed_github_preview(demo);
                assert!(app.offline && app.account.is_none());
                cx.notify();
            });
            settle_settings_fixture(&view, cx);
            assert_eq!(
                cx.debug_bounds("github-error").is_some(),
                demo == "todos-github-error"
            );
            assert_eq!(cx.debug_bounds("github-identity").is_some(), connected);
            assert_eq!(cx.debug_bounds("github-create").is_none(), connected);
            let target = if connected {
                "github-disconnect"
            } else {
                "github-connect"
            };
            for selector in ["settings-github", target, "github-manage"] {
                let b = cx.debug_bounds(selector).unwrap();
                assert!(
                    b.left() >= px(0.)
                        && b.right() <= px(390.)
                        && b.bottom() <= px(810.)
                        && b.size.height >= px(44.),
                    "{demo} {selector} {b:?}"
                );
            }
            // Even with an eligible account, an offline fixture cannot open a
            // browser, paste, or mutate the protected account record.
            view.update(cx, |app, _| app.account = Some(phone_account()));
            tap(cx, target);
            tap(cx, "github-manage");
            assert!(cx.cx.opened_url().is_none());
            view.read_with(cx, |app, _| {
                assert_eq!(app.github.login.is_some(), connected);
                assert_eq!(app.github.checking, demo == "todos-github-checking");
                assert_eq!(app.github.error.is_some(), demo == "todos-github-error");
            });
            view.update(cx, |app, _| app.account = None);
        }
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn github_large_text_actions_stay_reachable(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1.8, true, true);
        let (view, cx) = mount(cx);
        cx.simulate_resize(gpui::size(px(320.), px(568.)));
        view.update(cx, |app, cx| {
            app.device = Some((320., 568.));
            app.screen = Screen::Settings;
            app.account = Some(phone_account());
            app.offline = false;
            cx.notify();
        });
        settle_settings_fixture(&view, cx);
        tap(cx, "settings-github");
        for id in [
            "github-access",
            "github-security",
            "github-setup",
            "github-create",
            "github-connect",
            "github-manage",
        ] {
            let b = cx.debug_bounds(id).unwrap();
            assert!(
                b.left() >= px(0.) && b.right() <= px(320.) && b.size.height >= px(44.),
                "{id}: {b:?}"
            );
        }
        tap(cx, "github-create");
        assert_eq!(cx.cx.opened_url().as_deref(), Some(github::CREATE_URL));
        tap(cx, "github-connect");
        view.update(cx, |app, cx| {
            assert_eq!(app.github.error, Some(COPY_FIRST));
            app.github_result(Ok(Some("a".repeat(39))), cx);
        });
        account_coverage::draw(cx);
        let identity = cx.debug_bounds("github-identity").unwrap();
        assert!(identity.right() <= px(320.) && identity.size.height > px(44.));
        tap(cx, "github-manage");
        assert_eq!(cx.cx.opened_url().as_deref(), Some(github::MANAGE_URL));
        // The visible login is synthetic: the real store refuses to remove a
        // credential for an account it has never activated.
        tap(cx, "github-disconnect");
        view.update(cx, |app, _| {
            assert_eq!(app.github.error, Some(REMOVE_FAILED));
            assert!(app.github.login.is_some());
            app.offline = true;
        });
    }
}
