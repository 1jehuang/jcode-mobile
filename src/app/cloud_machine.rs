// The home stats card is hidden for now; keep the model and its tests.
#![allow(dead_code)]
//! Read-only cloud inventory. No credential contents enter the UI or transcript.
use crate::ink_border::InkBorder;
use super::*;
use crate::haptics::{self, Haptic};
use gpui::svg;
use jcode_mobile_core::cloud_machine::{self, MachineSnapshot};
use jcode_mobile_core::cloud_login::{self, LoginStatus};

#[derive(Default)]
pub(super) struct MachineState {
    loading: bool,
    snapshot: Option<MachineSnapshot>,
    error: Option<String>,
    generation: u64,
    auto_requested: bool,
    openai: OpenAiLogin,
}

/// Phone-driven OpenAI sign-in for the cloud machine (device code).
#[derive(Default, Clone, PartialEq, Debug)]
pub(super) enum OpenAiLogin {
    #[default]
    Idle,
    Starting,
    /// Waiting for approval of this code.
    Code(String),
    SignedIn,
    Failed(String),
}

const SETUP_PROMPT: &str = "Help me set up persistent GitHub authentication on this cloud machine. First inspect where my home directory is mounted and whether it survives machine restarts and replacement. Check whether GitHub CLI is installed and authenticated without printing tokens, private keys, credential files, or secret environment values. Prefer a browser/device authorization flow that I approve myself. Before storing credentials, explain whether a secure credential store exists or whether storage would be plaintext, and ask for my approval if plaintext storage is necessary. Do not copy credentials from another machine, request secrets in chat, or overwrite existing credentials. Once approved and authenticated, configure Git to use the GitHub CLI credential helper, verify access without printing secrets, and explain what survives a restart and how to revoke access.";

impl MobileApp {
    fn start_openai_login(&mut self, cx: &mut Context<Self>) {
        if self.offline || matches!(self.cloud_machine.openai, OpenAiLogin::Starting | OpenAiLogin::Code(_)) {
            return;
        }
        let Some(account) = self.account.clone() else { return };
        haptics::play(Haptic::Light);
        self.cloud_machine.openai = OpenAiLogin::Starting;
        cx.notify();
        let start_account = account.clone();
        let generation = self.auth_generation;
        let task = cx.background_spawn(async move { cloud_login::start(&start_account) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let code = this.update(cx, |this, cx| {
                this.complete_openai_start(&account, generation, result, cx)
            }).ok().flatten();
            let Some(code) = code else { return };
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(4)).await;
                let still_waiting = this.update(cx, |this, _| {
                    this.openai_waiting(&account, generation, &code.user_code)
                }).unwrap_or(false);
                if !still_waiting { return; }
                if now_ms() > code.expires_at_ms.saturating_add(30_000) {
                    this.update(cx, |this, cx| {
                        this.complete_openai_status(&account, generation, &code.user_code,
                            OpenAiLogin::Failed("The sign-in code expired. Try again.".into()), cx);
                    }).ok();
                    return;
                }
                let poll_account = account.clone();
                let status = cx.background_spawn(async move { cloud_login::status(&poll_account) }).await;
                let next = match status {
                    Ok(LoginStatus::Waiting) | Err(_) => continue,
                    Ok(LoginStatus::SignedIn) => OpenAiLogin::SignedIn,
                    Ok(LoginStatus::Failed(reason)) => OpenAiLogin::Failed(reason),
                };
                this.update(cx, |this, cx| {
                    this.complete_openai_status(&account, generation, &code.user_code, next, cx);
                }).ok();
                return;
            }
        }).detach();
    }

    fn complete_openai_start(
        &mut self,
        expected: &Account,
        generation: u64,
        result: Result<cloud_login::DeviceCode, String>,
        cx: &mut Context<Self>,
    ) -> Option<cloud_login::DeviceCode> {
        if generation != self.auth_generation
            || !super::account_profile::same_account(self.account.as_ref(), expected)
            || self.cloud_machine.openai != OpenAiLogin::Starting
        {
            return None;
        }
        match result {
            Ok(code) => {
                self.cloud_machine.openai = OpenAiLogin::Code(code.user_code.clone());
                if !self.offline {
                    // Native effects must be below the account ownership check.
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(code.user_code.clone()));
                    let dismissed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                    if !crate::web_auth::open(&code.url, dismissed) {
                        cx.open_url(&code.url);
                    }
                }
                cx.notify();
                Some(code)
            }
            Err(error) => {
                haptics::play(Haptic::Error);
                self.cloud_machine.openai = OpenAiLogin::Failed(error);
                cx.notify();
                None
            }
        }
    }

    fn openai_waiting(&self, expected: &Account, generation: u64, code: &str) -> bool {
        generation == self.auth_generation
            && super::account_profile::same_account(self.account.as_ref(), expected)
            && matches!(&self.cloud_machine.openai, OpenAiLogin::Code(current) if current == code)
    }

    fn complete_openai_status(
        &mut self,
        expected: &Account,
        generation: u64,
        code: &str,
        next: OpenAiLogin,
        cx: &mut Context<Self>,
    ) {
        if !self.openai_waiting(expected, generation, code) {
            return;
        }
        let ok = next == OpenAiLogin::SignedIn;
        haptics::play(if ok { Haptic::Success } else { Haptic::Error });
        if ok && !self.offline { crate::web_auth::close(); }
        self.cloud_machine.openai = next;
        cx.notify();
    }

    pub(super) fn ensure_computer_stats(&mut self, cx: &mut Context<Self>) {
        if self.offline || self.account.is_none() || self.cloud_machine.auto_requested {
            return;
        }
        self.cloud_machine.auto_requested = true;
        self.refresh_cloud_machine(false, cx);
    }

    fn inspect_cloud_machine(&mut self, cx: &mut Context<Self>) {
        self.refresh_cloud_machine(true, cx);
    }

    fn refresh_cloud_machine(&mut self, interactive: bool, cx: &mut Context<Self>) {
        if self.offline || self.cloud_machine.loading {
            return;
        }
        let Some(account) = self.account.clone() else {
            return;
        };
        if interactive {
            haptics::play(Haptic::Light);
        }
        static NEXT_REQUEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        self.cloud_machine.generation =
            NEXT_REQUEST.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let generation = self.cloud_machine.generation;
        self.cloud_machine.loading = true;
        self.cloud_machine.error = None;
        let expected = account.clone();
        let task = cx.background_spawn(async move { cloud_machine::inspect(&account) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if !super::account_profile::same_account(this.account.as_ref(), &expected)
                    || this.cloud_machine.generation != generation { return; }
                this.cloud_machine.loading = false;
                match result {
                    Ok(snapshot) => this.cloud_machine.snapshot = Some(snapshot),
                    Err(_) => {
                        if interactive { haptics::play(Haptic::Error); }
                        this.cloud_machine.error = Some("Could not inspect your cloud machine. Check your connection and try again.".into());
                    }
                }
                cx.notify();
            }).ok();
        }).detach();
        cx.notify();
    }

    /// A quiet snapshot, not a live utilization monitor. Never show local-device stats.
    pub(super) fn render_computer_stats(&self, t: &Theme) -> Option<AnyElement> {
        self.account.as_ref()?;
        let state = &self.cloud_machine;
        let resources = state.snapshot.as_ref().and_then(|s| s.resources.as_ref());
        let mut card = div()
            .id("cloud-computer-stats")
            .debug_selector(|| "cloud-computer-stats".into())
            .flex_none()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(14.))
            .ink_border(14., t.text_muted)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(
                        svg()
                            .path("icons/cloud.svg")
                            .size(px(13.))
                            .text_color(t.text_muted),
                    )
                    .child(
                        label(
                            computer_title(
                                self.account.as_ref().and_then(|a| a.given_name.as_deref()),
                                self.account.as_ref().and_then(|a| a.name.as_deref()),
                            ),
                            t.text_muted,
                            12.,
                        )
                        .truncate(),
                    ),
            );
        if let Some(r) = resources {
            let stats = [
                (
                    "CPU",
                    format!(
                        "{} vCPU{}",
                        r.cpu_count,
                        if r.cpu_count == 1 { "" } else { "s" }
                    ),
                ),
                (
                    "RAM",
                    capacity(r.memory_available_bytes, r.memory_total_bytes),
                ),
                ("Disk", capacity(r.disk_available_bytes, r.disk_total_bytes)),
            ];
            let mut row = div().flex().gap(px(10.));
            for (name, value) in stats {
                row = row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(label(name, t.text_muted, 10.))
                        .child(label(value, t.text, 11.).truncate()),
                );
            }
            card = card.child(row).child(label(
                "RAM available · Disk free · At last refresh",
                t.text_muted,
                10.,
            ));
        } else {
            card = card.child(label(
                if state.loading {
                    "Checking your cloud computer…"
                } else {
                    "Computer stats unavailable · Refresh in Settings"
                },
                t.text_muted,
                11.,
            ));
        }
        Some(card.into_any_element())
    }

    pub(super) fn render_cloud_machine(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.cloud_machine;
        let mut section = div().flex().flex_col().gap(px(10.))
            .child(label("Cloud machine & saved files", t.text_strong, 13.))
            .child(label("Your original machine has its own files and sessions, separate from on-demand workspaces. Opening or refreshing it may wake it.", t.text_muted, 11.))
            .child(outline_button("open-original-cloud", "Open original cloud machine", self.account.is_some(), t)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_original_machine(cx);
                })))
            .child(outline_button("inspect-cloud-machine", if state.loading { "Checking cloud machine…" } else { "Refresh cloud machine" }, self.account.is_some() && !state.loading, t)
                .on_click(cx.listener(|this, _, _, cx| this.inspect_cloud_machine(cx))));
        if let Some(snapshot) = &state.snapshot {
            section = section.child(label("Last successful inspection", t.text_muted, 11.));
            let rows = [
                ("Home directory", snapshot.home.clone()),
                (
                    "GitHub CLI",
                    if snapshot.github_cli {
                        "Installed"
                    } else {
                        "Not installed"
                    }
                    .into(),
                ),
                (
                    "GitHub access",
                    if snapshot.github_authenticated {
                        "Authenticated at refresh"
                    } else {
                        "Not authenticated / unavailable"
                    }
                    .into(),
                ),
                (
                    "Saved GitHub config",
                    present(snapshot.github_config_present).into(),
                ),
                ("Possible SSH key files", snapshot.ssh_key_count.to_string()),
                (
                    "Git credential file",
                    present(snapshot.git_credentials_present).into(),
                ),
            ];
            for (name, value) in rows {
                section = section.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(label(name, t.text_muted, 11.))
                        .child(
                            div()
                                .text_size(crate::system::fs(12.))
                                .text_color(t.text)
                                .child(value),
                        ),
                );
            }
            section = section.child(label(
                "Home directory entries (names only)",
                t.text_strong,
                12.,
            ));
            if snapshot.entries.is_empty() {
                section = section.child(label("No entries reported.", t.text_muted, 11.));
            }
            for name in &snapshot.entries {
                section = section.child(
                    div()
                        .text_size(crate::system::fs(11.))
                        .text_color(t.text)
                        .child(name.clone()),
                );
            }
            section = section.child(label("A saved file does not prove valid access. SSH key files may not be registered with GitHub. This inventory does not verify backup or survival after machine replacement.", t.text_muted, 11.));
        }
        if let Some(error) = &state.error {
            section = section.child(label(error.clone(), t.error, 11.));
        }
        let openai = &state.openai;
        let busy = matches!(openai, OpenAiLogin::Starting | OpenAiLogin::Code(_));
        section = section
            .child(label("Original machine: OpenAI sign-in", t.text_strong, 12.))
            .child(outline_button(
                "cloud-openai-login",
                match openai {
                    OpenAiLogin::Starting => "Getting a sign-in code…",
                    OpenAiLogin::Code(_) => "Waiting for approval…",
                    _ => "Sign cloud machine in to OpenAI",
                },
                self.account.is_some() && !busy,
                t,
            ).on_click(cx.listener(|this, _, _, cx| this.start_openai_login(cx))));
        section = match openai {
            OpenAiLogin::Code(code) => section
                .child(div().id("cloud-openai-code").text_size(crate::system::fs(22.)).text_color(t.text_strong).child(code.clone()))
                .child(label("Enter this code on the OpenAI page (it's on your clipboard). This screen updates when you approve.", t.text_muted, 11.)),
            OpenAiLogin::SignedIn => section.child(label("Signed in on your original cloud machine.", t.text_muted, 11.)),
            OpenAiLogin::Failed(reason) => section.child(label(reason.clone(), t.error, 11.)),
            _ => section.child(label("This changes only the original machine. On-demand sessions use provider logins synced from your computer.", t.text_muted, 11.)),
        };
        section
            .child(label("For persistent access, credentials must be saved on the cloud machine, not just your phone or laptop. GitHub CLI can fall back to plaintext storage when no keyring is available. Never paste tokens or private keys into chat.", t.text_muted, 11.))
            .child(outline_button("setup-cloud-github", "Draft GitHub setup request", self.account.is_some() && self.directory_workspace() == Workspace::Persistent, t)
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.offline || this.account.is_none() || this.directory_workspace() != Workspace::Persistent { return; }
                    // Preserve any draft already in progress. This never sends a message.
                    let existing = this.composer.read(cx).text().to_string();
                    let draft = setup_draft(&existing);
                    this.composer.update(cx, |input, cx| input.set_text(&draft, cx));
                    haptics::play(Haptic::Light);
                    this.screen = Screen::Chat;
                    cx.notify();
                })))
            .child(label("Open your original machine first. This creates a draft there for you to review, without installing tools or changing credentials.", t.text_muted, 11.))
            .into_any_element()
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn computer_title(given_name: Option<&str>, full_name: Option<&str>) -> String {
    fn valid(value: &str) -> bool {
        !value.is_empty()
            && value.chars().count() <= 128
            && !value.contains('@')
            && !value.chars().any(char::is_control)
    }
    let name = given_name.map(str::trim).filter(|s| valid(s)).or_else(|| {
        full_name
            .map(str::trim)
            .filter(|s| valid(s))
            .and_then(|s| s.split_whitespace().next())
    });
    name.map(|name| format!("{name}'s Jcode computer"))
        .unwrap_or_else(|| "Your Jcode computer".into())
}

fn capacity(available: u64, total: u64) -> String {
    format!(
        "{:.1} / {}",
        available as f64 / (1024. * 1024. * 1024.),
        gib(total)
    )
}

fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / (1024. * 1024. * 1024.))
}

fn present(value: bool) -> &'static str {
    if value {
        "Present (contents hidden)"
    } else {
        "Not found in standard location"
    }
}

fn setup_draft(existing: &str) -> String {
    if existing.trim().is_empty() {
        SETUP_PROMPT.to_string()
    } else {
        format!("{existing}\n\n{SETUP_PROMPT}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn openai_start_completion_cannot_restore_a_previous_login(cx: &mut gpui::TestAppContext) {
        let (view, cx) = super::super::account_coverage::mount(cx);
        view.update(cx, |app, cx| {
            let expected = super::super::account_coverage::account();
            app.adopt_account(expected.clone(), cx);
            app.cloud_machine.openai = OpenAiLogin::Starting;
            let old_generation = app.auth_generation;
            app.sign_out(cx);
            let (_, feedback) = haptics::capture(|| {
                app.complete_openai_start(&expected, old_generation, Err("old private failure".into()), cx);
            });
            assert!(feedback.is_empty(), "old login failure produced feedback after signout");
            assert_eq!(app.cloud_machine.openai, OpenAiLogin::Idle);
            app.adopt_account(expected.clone(), cx);
            app.cloud_machine.openai = OpenAiLogin::Starting;
            let code = cloud_login::DeviceCode {
                url: "https://auth.openai.com/codex/device".into(),
                user_code: "TEST-1234".into(),
                expires_at_ms: i64::MAX,
            };
            assert!(app.complete_openai_start(&expected, old_generation, Ok(code.clone()), cx).is_none());
            assert_eq!(app.cloud_machine.openai, OpenAiLogin::Starting);
            let mut wrong_origin = expected.clone();
            wrong_origin.api_base = "https://other-origin.invalid".into();
            assert!(app.complete_openai_start(&wrong_origin, app.auth_generation, Ok(code.clone()), cx).is_none());
            assert_eq!(app.cloud_machine.openai, OpenAiLogin::Starting);
            app.complete_openai_start(&expected, app.auth_generation, Err("current start failure".into()), cx);
            assert_eq!(app.cloud_machine.openai, OpenAiLogin::Failed("current start failure".into()));
            app.cloud_machine.openai = OpenAiLogin::Starting;
            assert!(app.complete_openai_start(&expected, app.auth_generation, Ok(code.clone()), cx).is_some());
            assert!(app.complete_openai_start(&expected, app.auth_generation, Err("duplicate error".into()), cx).is_none());
            assert_eq!(app.cloud_machine.openai, OpenAiLogin::Code(code.user_code));
        });
        super::super::account_coverage::draw(cx);
    }

    #[gpui::test]
    fn openai_poll_completion_cannot_finish_a_replacement_accounts_flow(cx: &mut gpui::TestAppContext) {
        let (view, cx) = super::super::account_coverage::mount(cx);
        view.update(cx, |app, cx| {
            let expected = super::super::account_coverage::account();
            app.adopt_account(expected.clone(), cx);
            let old_generation = app.auth_generation;
            app.cloud_machine.openai = OpenAiLogin::Code("OLD-CODE".into());
            app.sign_out(cx);
            let (_, feedback) = haptics::capture(|| {
                app.complete_openai_status(&expected, old_generation, "OLD-CODE", OpenAiLogin::SignedIn, cx);
            });
            assert!(feedback.is_empty(), "stale approval produced feedback after signout");
            assert_eq!(app.cloud_machine.openai, OpenAiLogin::Idle);
            app.adopt_account(expected.clone(), cx);
            app.cloud_machine.openai = OpenAiLogin::Code("NEW-CODE".into());
            assert!(!app.openai_waiting(&expected, old_generation, "NEW-CODE"));
            app.complete_openai_status(&expected, old_generation, "NEW-CODE", OpenAiLogin::SignedIn, cx);
            assert_eq!(app.cloud_machine.openai, OpenAiLogin::Code("NEW-CODE".into()));
            app.complete_openai_status(&expected, app.auth_generation, "OLD-CODE", OpenAiLogin::SignedIn, cx);
            assert_eq!(app.cloud_machine.openai, OpenAiLogin::Code("NEW-CODE".into()));
            let mut wrong_origin = expected.clone();
            wrong_origin.api_base = "https://other-origin.invalid".into();
            assert!(!app.openai_waiting(&wrong_origin, app.auth_generation, "NEW-CODE"));
            app.complete_openai_status(&wrong_origin, app.auth_generation, "NEW-CODE", OpenAiLogin::SignedIn, cx);
            assert_eq!(app.cloud_machine.openai, OpenAiLogin::Code("NEW-CODE".into()));
            assert!(app.openai_waiting(&expected, app.auth_generation, "NEW-CODE"));
            app.complete_openai_status(&expected, app.auth_generation, "NEW-CODE", OpenAiLogin::SignedIn, cx);
            assert_eq!(app.cloud_machine.openai, OpenAiLogin::SignedIn);
            app.complete_openai_status(&expected, app.auth_generation, "NEW-CODE", OpenAiLogin::Failed("duplicate".into()), cx);
            assert_eq!(app.cloud_machine.openai, OpenAiLogin::SignedIn);
        });
        super::super::account_coverage::draw(cx);
    }

    #[test]
    fn computer_name_and_capacity_formatting() {
        assert_eq!(
            computer_title(Some("Jeremy"), Some("Jeremy Huang")),
            "Jeremy's Jcode computer"
        );
        assert_eq!(
            computer_title(None, Some("Jeremy Huang")),
            "Jeremy's Jcode computer"
        );
        assert_eq!(
            computer_title(Some("  Mary Jane  "), None),
            "Mary Jane's Jcode computer"
        );
        assert_eq!(
            computer_title(Some("Élodie"), None),
            "Élodie's Jcode computer"
        );
        assert_eq!(computer_title(Some("李明"), None), "李明's Jcode computer");
        for (given, full) in [
            (None, None),
            (Some("  "), None),
            (Some("jeremy@example.test"), None),
            (None, Some("jeremy@example.test")),
            (Some("bad\nname"), None),
        ] {
            assert_eq!(computer_title(given, full), "Your Jcode computer");
        }
        assert_eq!(
            computer_title(Some("bad\nname"), Some("Jeremy Huang")),
            "Jeremy's Jcode computer"
        );
        assert_eq!(gib(8 * 1024 * 1024 * 1024), "8.0 GiB");
        assert_eq!(
            capacity(4 * 1024 * 1024 * 1024, 8 * 1024 * 1024 * 1024),
            "4.0 / 8.0 GiB"
        );
    }

    #[gpui::test]
    #[ignore = "home stats card is hidden"]
    fn computer_card_renders_without_suggestions_and_offline_fetch_stays_silent(
        cx: &mut gpui::TestAppContext,
    ) {
        let (view, cx) = super::super::navigation_coverage::mount(cx);
        view.update(cx, |app, cx| {
            let (_, feedback) = haptics::capture(|| app.ensure_computer_stats(cx));
            assert!(feedback.is_empty());
            assert!(!app.cloud_machine.loading);
            assert!(!app.cloud_machine.auto_requested);
            assert!(app.session.session_list.is_empty());
        });
        super::super::navigation_coverage::draw(cx);
        assert!(cx.debug_bounds("cloud-computer-stats").is_some());
        assert!(cx.debug_bounds("start-suggestions").is_none());
        view.update(cx, |app, cx| {
            app.cloud_machine.snapshot = Some(MachineSnapshot {
                resources: Some(jcode_mobile_core::cloud_machine::MachineResources {
                    cpu_count: 8,
                    memory_total_bytes: 16 * 1024 * 1024 * 1024,
                    memory_available_bytes: 8 * 1024 * 1024 * 1024,
                    disk_total_bytes: 100 * 1024 * 1024 * 1024,
                    disk_available_bytes: 50 * 1024 * 1024 * 1024,
                }),
                home: "/home/fixture".into(),
                entries: vec![],
                github_cli: false,
                github_authenticated: false,
                github_config_present: false,
                ssh_key_count: 0,
                git_credentials_present: false,
            });
            cx.notify();
        });
        super::super::navigation_coverage::draw(cx);
        let card = cx
            .debug_bounds("cloud-computer-stats")
            .expect("resource card");
        assert!(card.size.width <= px(390.));
        assert!(card.size.height > px(50.));
        view.update(cx, |app, cx| {
            app.account = None;
            cx.notify();
        });
        super::super::navigation_coverage::draw(cx);
        assert!(cx.debug_bounds("cloud-computer-stats").is_none());
    }

    #[test]
    fn setup_requires_approval_and_forbids_secret_disclosure() {
        assert!(SETUP_PROMPT.contains("ask for my approval"));
        assert!(SETUP_PROMPT.contains("Do not copy credentials"));
        assert!(SETUP_PROMPT.contains("whether it survives"));
    }

    #[test]
    fn setup_preserves_existing_composer_draft() {
        assert_eq!(setup_draft(""), SETUP_PROMPT);
        let existing = "My unsent work 👩🏽‍💻\nKeep this.";
        assert_eq!(
            setup_draft(existing),
            format!("{existing}\n\n{SETUP_PROMPT}")
        );
    }

    #[gpui::test]
    fn cloud_settings_render_offline_and_clear_inventory_on_logout(cx: &mut gpui::TestAppContext) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            MobileApp::new_offline(
                SafeArea {
                    top: 20.,
                    bottom: 0.,
                },
                window,
                cx,
            )
        });
        view.update(cx, |app, cx| {
            app.account = Some(Account {
                given_name: None,
                name: None,
                api_key: "fixture-not-a-real-key".into(),
                api_base: "http://127.0.0.1:9".into(),
                email: Some("fixture@example.test".into()),
            });
            app.cloud_machine.snapshot = Some(MachineSnapshot {
                home: "/home/cloud".into(),
                entries: vec![".ssh".into(), "project".into()],
                github_cli: true,
                github_authenticated: false,
                github_config_present: true,
                ssh_key_count: 1,
                git_credentials_present: false,
                resources: None,
            });
            app.screen = Screen::Settings;
            let (_, feedback) = haptics::capture(|| app.inspect_cloud_machine(cx));
            assert!(feedback.is_empty(), "offline inspection must stay silent");
            assert!(
                !app.cloud_machine.loading,
                "offline UI must not reach cloud"
            );
            cx.notify();
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        view.update(cx, |app, cx| {
            app.sign_out(cx);
            assert!(app.cloud_machine.snapshot.is_none());
            assert!(!app.cloud_machine.loading);
        });
    }
}
