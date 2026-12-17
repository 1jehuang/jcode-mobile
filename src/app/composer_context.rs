//! Session facts below the editor. The runtime doing inference and the machine
//! executing tools are independent. Never use the phone's sign-in as a route.
use super::session_facts::{Ink, Location, Runtime, clean};
use super::*;
use crate::labels::pretty_model;
use jcode_mobile_core::mobile_sync::SyncedSession;

#[derive(Debug, PartialEq)]
struct Labels {
    runtime: Option<Runtime>,
    machine: String,
    repo: String,
    model: String,
    account: String,
}

fn account(method: Option<&str>, email: Option<&str>) -> String {
    match method {
        Some("api_key") => "API key".into(),
        _ => {
            let name = crate::labels::routed_account_label(email);
            if name == "Account" && method == Some("oauth") {
                "OAuth".into()
            } else {
                name
            }
        }
    }
}

impl Labels {
    fn for_session(session: &SessionState, computer: Option<&SyncedSession>) -> Self {
        if let Some(row) = computer {
            let live = row.context.as_ref().filter(|_| row.can_message());
            let place = Location::computer(row);
            let model = clean(live.and_then(|c| c.model.as_deref()))
                .or_else(|| clean(row.model.as_deref()));
            return Self {
                runtime: place.runtime,
                machine: place.machine.into(),
                repo: place.repo.unwrap_or_else(|| "No folder".into()),
                model: model.map_or_else(|| "Model".into(), |name| pretty_model(Some(name))),
                account: account(
                    live.and_then(|c| c.auth_method.as_deref()),
                    live.and_then(|c| c.account_masked_email.as_deref()),
                ),
            };
        }
        let place = Location::cloud(
            session.cloud_workspace(),
            session
                .repo_root
                .as_deref()
                .or(session.working_dir.as_deref()),
        );
        Self {
            runtime: place.runtime,
            machine: place.machine.into(),
            repo: place.repo.unwrap_or_else(|| "Choose folder".into()),
            model: pretty_model(clean(session.model_name.as_deref())),
            account: account(
                session.auth_method.as_deref(),
                session.account_masked_email.as_deref(),
            ),
        }
    }
}

pub(super) const FONT_SIZE: f32 = 10.5;
const SENDS_TO_CLOUD: &str = "Sends to Cloud";
const CLOUD_DETAIL: &str = "Synced history. This session isn’t accepting messages on the computer. Sending continues in Cloud.";

pub(super) fn line_height() -> f32 {
    (f32::from(crate::system::fs(FONT_SIZE)) * 1.3 + 7.).max(22.)
}

/// Only shorten the painted text. VoiceOver and taps still get the original,
/// already-redacted value, even for an icon-only execution machine.
struct Line<'a> {
    runtime: Option<&'static str>,
    machine: &'a str,
    repo: &'a str,
    model: &'a str,
    account: &'a str,
    effort: Option<&'a str>,
}

impl<'a> Line<'a> {
    fn fit(
        facts: &'a Labels,
        failover: bool,
        show_route: bool,
        effort: Option<&'a str>,
        git: bool,
        cells: usize,
    ) -> Self {
        let mut line = Self {
            runtime: if failover {
                Some(SENDS_TO_CLOUD)
            } else {
                facts.runtime.map(Runtime::label)
            },
            machine: &facts.machine,
            repo: &facts.repo,
            model: if show_route { &facts.model } else { "" },
            // Saved history has no current serving account. Don't display a
            // generic account control in place of the actual destination.
            account: if show_route && facts.runtime != Some(Runtime::Synced) {
                &facts.account
            } else {
                ""
            },
            effort,
        };
        // As in the TUI, step down one fact at a time. Reserve useful prefixes
        // for unbounded fields, not the entire width of a custom model or path.
        let len = |s: &str| s.chars().take(14).count();
        // Allow two extra cells for rounding and minimum hit widths so a
        // long email compacts before it squeezes both the host and model.
        let fixed = 3 + 2 + if git { 10 } else { 0 };
        let crowded = |l: &Self| {
            fixed
                + len(l.repo)
                + len(l.model)
                + len(l.machine)
                + l.runtime.map_or(0, len)
                + l.account.chars().count()
                + l.effort.map_or(0, len)
                > cells
        };
        if crowded(&line) {
            if line.repo == "Choose folder" {
                line.repo = "Folder";
            }
            if line.model == "Choose model" {
                line.model = "Model";
            }
        }
        if crowded(&line) {
            line.account = match line.account {
                "Account" => "Acct",
                "API key" => "API",
                email => email.split_once('@').map_or(email, |(mask, _)| mask),
            };
        }
        if crowded(&line) {
            line.effort = effort.map(|e| match e {
                "medium" => "med",
                "minimal" => "min",
                "xhigh" => "xh",
                other => other,
            });
        }
        if crowded(&line) && !failover && facts.runtime == Some(Runtime::Serverless) {
            line.runtime = Some("SLS");
        }
        if crowded(&line) {
            line.machine = "";
        }
        if crowded(&line) {
            line.effort = line.effort.map(|e| match e {
                "low" => "L",
                "med" => "M",
                "high" => "H",
                other => other,
            });
            if line.account == "Acct" {
                line.account = "@";
            }
        }
        line
    }
}

impl MobileApp {
    pub(super) fn render_composer_context(
        &self,
        session: &SessionState,
        computer: Option<&SyncedSession>,
        preview: bool,
        failover: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let facts = Labels::for_session(session, computer);
        let ink = Ink::new(t, facts.runtime);
        let cloud = computer.is_none();
        // JetBrains Mono advances by 0.6em. Use the chat column, not the
        // whole iPad, and exclude the editor's 12pt insets on either side.
        let em = f32::from(crate::system::fs(FONT_SIZE));
        let cell = em * 0.6;
        let gap = cell.clamp(4., 6.);
        let available = (self.content_width() - 24.).max(0.);
        let saved = facts.runtime == Some(Runtime::Synced);
        let room = available / cell
            - if failover {
                SENDS_TO_CLOUD.len() as f32
            } else {
                0.
            };
        // The last-used model is optional on a saved chat. At accessibility
        // sizes prefer the destination and repository to several ellipses.
        let show_route = !self.keyboard_up && (!saved || (room >= 20. && facts.model != "Model"));
        let show_place = !failover || room >= 8.;
        let effort = clean(session.reasoning_effort.as_deref())
            .filter(|_| show_route && cloud && session.model_name.is_some());
        let git = if show_route && cloud && !preview {
            self.render_git_summary(available / cell, t, cx)
        } else {
            None
        };
        let fields = 1 // repository, then the optional route and Git
            + usize::from(show_route)
            + usize::from(show_route && !saved)
            + usize::from(effort.is_some())
            + usize::from(git.is_some());
        let gaps = fields + usize::from(facts.runtime.is_some() || failover);
        let width = (available - gap * gaps as f32).max(0.);
        let line = Line::fit(
            &facts,
            failover,
            show_route,
            effort,
            git.is_some(),
            (width / cell) as usize,
        );
        // Leave the destination intact. In extreme widths even minimum tap
        // widths must yield, rather than pushing a neighbor off the screen.
        let remaining = width
            - line
                .runtime
                .map_or(0., |rt| (rt.len() as f32 * cell).ceil() + 2.);
        // Reserve the machine icon first. While typing, the repository can
        // use everything else, even beside a full-length Cloud destination.
        let share = ((remaining - 24.) / fields as f32).max(0.);
        // Width floors protect long names from truncation. Don't turn them
        // into uneven gutters around short names like /app or @.
        let text_width = |s: &str| (s.chars().take(24).count() as f32 * cell).ceil();
        let repo_last = show_place && !show_route;
        let repo_min: f32 = if repo_last { 96. } else { 56. };
        let balance = (repo_min - text_width(line.repo)).min(share - repo_min) - gap;
        let selector = |id: &str| {
            if preview {
                format!("preview-{id}")
            } else {
                id.to_owned()
            }
        };
        let pill = |id: &'static str,
                    kind: &'static str,
                    full: &str,
                    text: &str,
                    min_width: f32,
                    icon: Option<&'static str>| {
            let destination = id == "pill-runtime" && failover;
            let detail = if destination {
                CLOUD_DETAIL.to_owned()
            } else {
                format!("{kind}: {full}")
            };
            let color = match id {
                "pill-runtime" if destination => t.warning,
                "pill-runtime" => ink.runtime,
                "pill-machine" => ink.machine,
                "location" => ink.repo,
                "pill-model" => ink.model,
                _ => t.text_secondary,
            };
            let interactive = cloud && matches!(id, "location" | "pill-model" | "pill-account");
            let trailing = repo_last && id == "location";
            let min_width = if trailing {
                min_width
            } else {
                min_width.min(text_width(text).max(24.))
            };
            div()
                .id(id)
                .debug_selector(|| selector(id))
                .flex()
                .items_center()
                .justify_center()
                .when(trailing, |d| d.justify_start())
                .gap(px(3.))
                .h(px(line_height()))
                .min_w(px(min_width.min(share)))
                .when(id == "pill-runtime", |d| d.flex_none())
                .whitespace_nowrap()
                .overflow_hidden()
                .when_some(icon, |d, path| {
                    d.child(crate::ink_border::ink_icon(path, em * 1.3, em, color))
                })
                .when(!text.is_empty(), |d| {
                    d.child(
                        label(text.to_owned(), color, FONT_SIZE)
                            .min_w_0()
                            .truncate()
                            .when(destination || id == "pill-model", |d| {
                                d.font_weight(gpui::FontWeight::BOLD)
                            })
                            .when(destination, |d| {
                                d.debug_selector(|| selector("composer-sends-to-cloud"))
                            }),
                    )
                })
                .when(!preview, |d| {
                    d.cursor_pointer()
                        .a11y_button(detail.clone())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if !interactive {
                                this.toast(&detail);
                            } else if id == "location" {
                                this.open_dir_picker(window, cx);
                            } else {
                                window.blur(cx);
                                if !this.model_picker {
                                    haptics::play(Haptic::Light);
                                }
                                this.model_picker = true;
                            }
                            cx.notify();
                        }))
                })
        };
        let machine_icon = if cloud || facts.machine == "Jcode Cloud" {
            "icons/cloud.svg"
        } else {
            "icons/laptop.svg"
        };
        div()
            .id("chat-metadata")
            .debug_selector(|| selector("chat-metadata"))
            .w_full()
            .min_w_0()
            .h(px(line_height()))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(gap))
            .overflow_hidden()
            // Mirror unused hit space at the leading edge. This spacer can
            // shrink before the destination or the repository tap target.
            .when(repo_last && balance > 0., |d| d.child(div().w(px(balance))))
            .when_some(line.runtime, |d, rt| {
                let full = facts.runtime.map_or(rt, Runtime::label);
                d.child(pill("pill-runtime", "Runtime", full, rt, 0., None))
            })
            .when(show_place, |d| {
                d.child(pill(
                    "pill-machine",
                    if saved {
                        "Source computer"
                    } else {
                        "Execution machine"
                    },
                    &facts.machine,
                    line.machine,
                    24.,
                    Some(machine_icon),
                ))
                .child(pill(
                    "location",
                    "Repository or directory",
                    &facts.repo,
                    line.repo,
                    repo_min,
                    None,
                ))
            })
            .children(git)
            .when(!line.account.is_empty(), |d| {
                d.child(pill(
                    "pill-account",
                    "Account",
                    &facts.account,
                    line.account,
                    (5. * cell).ceil().max(32.),
                    None,
                ))
            })
            .when(show_route, |d| {
                d.child(pill(
                    "pill-model",
                    if saved { "Last model" } else { "Model" },
                    &facts.model,
                    line.model,
                    50.,
                    None,
                ))
                .when_some(line.effort, |d, e| {
                    d.child(pill(
                        "pill-effort",
                        "Reasoning",
                        effort.unwrap_or(e),
                        e,
                        20.,
                        None,
                    ))
                })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::navigation_coverage::{draw, mount, tap};
    use gpui::{TestAppContext, VisualTestContext};
    use serde_json::json;

    fn row() -> SyncedSession {
        serde_json::from_value(json!({
            "session_id":"desk", "source":"local", "host":"XPS14", "live":true,
            "cwd":"/projects/widgets/crates/core", "model":"old-model",
            "context":{"runtime":"serverless", "execution_machine":"buildbox",
                       "repo":"widgets", "model":"claude-opus-5-5", "auth_method":"oauth",
                       "account_masked_email":"w***k@example.com"}
        }))
        .unwrap()
    }

    #[test]
    fn computer_route_and_executor_are_independent_and_never_use_the_phone_account() {
        let mut session = SessionState::default();
        session.account_label = Some("unrelated".into());
        session.account_masked_email = Some("x***y@other.example".into());
        let mut computer = row();
        let facts = |r: &SyncedSession| Labels::for_session(&session, Some(r));
        assert_eq!(
            facts(&computer),
            Labels {
                runtime: Some(Runtime::Serverless),
                machine: "buildbox".into(),
                repo: "/widgets".into(),
                model: "Opus 5.5".into(),
                account: "w***k@example.com".into()
            }
        );
        let context = computer.context.as_mut().unwrap();
        context.runtime = Some("local".into());
        context.execution_machine = None;
        context.auth_method = Some("api_key".into());
        assert_eq!(facts(&computer).machine, "XPS14");
        assert_eq!(facts(&computer).runtime, Some(Runtime::Local));
        assert_eq!(facts(&computer).account, "API key");
        computer.live = false;
        assert_eq!(facts(&computer).runtime, Some(Runtime::Synced));
        assert_eq!(facts(&computer).account, "Account");
        let old: SyncedSession =
            serde_json::from_value(json!({"session_id":"old", "source":"local", "live":true,
            "model":"gpt-5.1", "cwd":"/src/other/", "context":{"runtime":5}}))
            .unwrap();
        assert_eq!(facts(&old).runtime, None);
        assert_eq!(facts(&old).repo, "/other");
        assert_eq!(facts(&old).model, "GPT-5.1");
        assert_eq!(facts(&old).account, "Account");
    }

    #[test]
    fn cloud_repo_is_scoped_to_its_inspected_directory() {
        let mut s = SessionState::default();
        s.working_dir = Some("/home/ec2-user/project/src".into());
        s.repo_root = Some("/home/ec2-user/project".into());
        s.auth_method = Some("oauth".into());
        s.account_masked_email = Some("unmasked@example.com".into());
        assert_eq!(Labels::for_session(&s, None).repo, "/project");
        assert_eq!(Labels::for_session(&s, None).account, "OAuth");
        s.repo_root = None;
        s.working_dir = Some("/home/ec2-user/next/".into());
        assert_eq!(Labels::for_session(&s, None).repo, "/next");
    }

    #[test]
    fn compaction_preserves_the_mask_and_never_abbreviates_the_destination() {
        let facts = Labels::for_session(&SessionState::default(), Some(&row()));
        let full = Line::fit(&facts, false, true, None, false, 90);
        assert_eq!(full.account, "w***k@example.com");
        assert_eq!(full.machine, "buildbox");
        assert_eq!(full.runtime, Some("Serverless"));
        let tight = Line::fit(&facts, false, true, None, false, 25);
        assert_eq!(tight.account, "w***k");
        assert_eq!(tight.machine, ""); // retain only the laptop icon
        assert_eq!(tight.runtime, Some("SLS"));
        for cells in [18, 32, 90] {
            let sending = Line::fit(&facts, true, false, None, false, cells);
            assert_eq!(sending.runtime, Some("Sends to Cloud"));
        }
    }

    fn resize(view: &Entity<MobileApp>, cx: &mut VisualTestContext, width: f32) {
        cx.simulate_resize(gpui::size(px(width), px(768.)));
        view.update(cx, |app, cx| {
            app.device = Some((width, 768.));
            cx.notify();
        });
        draw(cx);
    }

    fn assert_line(cx: &mut VisualTestContext, ids: &[&'static str]) {
        let meta = cx.debug_bounds("chat-metadata").unwrap();
        assert!(
            (f32::from(meta.size.height) - line_height()).abs() <= 1.,
            "{meta:?}"
        );
        assert!(meta.top() >= cx.debug_bounds("composer-input").unwrap().bottom());
        let mut bounds = Vec::new();
        for &id in ids {
            let b = cx
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("missing {id}"));
            assert!(
                b.left() >= meta.left()
                    && b.right() <= meta.right()
                    && b.top() >= meta.top()
                    && b.bottom() <= meta.bottom(),
                "{id} clipped: {b:?} in {meta:?}"
            );
            assert!(b.size.width >= px(18.), "{id} too narrow: {b:?}");
            assert!(
                (b.center().y - meta.center().y).abs() <= px(1.),
                "{id} not centered"
            );
            assert!(
                bounds.iter().all(|other| !b.intersects(other)),
                "overlap at {id}"
            );
            bounds.push(b);
        }
    }

    const COMPUTER: &[&str] = &[
        "pill-runtime",
        "pill-machine",
        "location",
        "pill-model",
        "pill-account",
    ];

    #[gpui::test]
    fn short_repo_has_even_gutters_and_a_compact_footer(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1., false, false);
        let (view, cx) = mount(cx);
        for typing in [false, true] {
            if typing {
                tap(cx, "composer-input");
            }
            for width in [320., 390., 430.] {
                resize(&view, cx, width);
                let footer = cx.debug_bounds("chat-composer").unwrap();
                let meta = cx.debug_bounds("chat-metadata").unwrap();
                let editor_bottom = cx.debug_bounds("send").unwrap().center().y + px(26.);
                assert_eq!(meta.top() - editor_bottom, footer.bottom() - meta.bottom());
                assert!(footer.bottom() - editor_bottom <= px(26.));
                assert!(meta.size.height >= px(22.));

                let machine = cx.debug_bounds("pill-machine").unwrap();
                let repo = cx.debug_bounds("location").unwrap();
                assert_eq!(repo.left() - machine.right(), px(6.));
                if typing {
                    assert!(repo.size.width >= px(96.), "keep the trailing tap area");
                    if width >= 390. {
                        let first = cx.debug_bounds("pill-runtime").unwrap().left();
                        let last = repo.left() + px(32.); // /repo at the default size
                        assert!(((first + last) * 0.5 - meta.center().x).abs() <= px(2.));
                    }
                } else {
                    // /repo is five monospace cells, not a fixed-width column.
                    assert!(repo.size.width <= px(33.), "{repo:?}");
                    let account = cx.debug_bounds("pill-account").unwrap();
                    assert_eq!(account.left() - repo.right(), px(6.));
                }
            }
        }
    }

    #[gpui::test]
    fn cloud_line_keeps_git_and_picker_controls_distinct_at_large_text(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.session.model_name = Some("custom-model".repeat(10));
            app.session.reasoning_effort = Some("medium".into());
            app.session.account_masked_email = Some("w***k@example.com".into());
            app.session.working_dir = Some("/projects/日本語-long-repository".repeat(8));
            app.seed_git_demo("git");
            app.git_info.open = false;
            cx.notify();
        });
        for scale in [1., 1.6, 2.] {
            let _settings = crate::system::settings_fixture(scale, false, false);
            for width in [320., 390., 700.] {
                resize(&view, cx, width);
                assert_line(
                    cx,
                    &[
                        "pill-runtime",
                        "pill-machine",
                        "location",
                        "composer-git-status",
                        "pill-account",
                        "pill-model",
                        "pill-effort",
                    ],
                );
                let badge = cx.debug_bounds("composer-git-status").unwrap();
                assert!(badge.size.width >= px(36.), "{badge:?}");
                assert_eq!(
                    badge.size.height,
                    cx.debug_bounds("chat-metadata").unwrap().size.height
                );
            }
        }
        let _settings = crate::system::settings_fixture(1.6, false, false);
        view.update(cx, |app, cx| {
            app.seed_git_demo("git-clean");
            app.git_info.open = false;
            cx.notify();
        });
        resize(&view, cx, 320.);
        assert!(cx.debug_bounds("composer-git-status").unwrap().size.width >= px(36.));
        tap(cx, "composer-git-status");
        view.read_with(cx, |app, _| {
            assert!(app.git_info.open && !app.dir_picker && !app.model_picker)
        });
    }

    #[gpui::test]
    fn sends_to_cloud_is_inline_only_when_ready_and_survives_typing(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1.6, false, false);
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            let mut archive = row();
            archive.live = false;
            app.open_local_chat(archive, None, cx);
            app.session.phase = ConnectionPhase::Disconnected;
            assert!(!app.local_chat_cloud_failover(&app.session));
            cx.notify();
        });
        resize(&view, cx, 320.);
        assert!(cx.debug_bounds("composer-sends-to-cloud").is_none());
        view.update(cx, |app, cx| {
            app.session.phase = ConnectionPhase::Connected;
            cx.notify();
        });
        {
            let _large = crate::system::settings_fixture(3.1, false, false);
            resize(&view, cx, 320.);
            assert_line(cx, &["pill-runtime"]);
            assert!(cx.debug_bounds("composer-sends-to-cloud").is_some());
            assert!(cx.debug_bounds("pill-machine").is_none());
            assert!(cx.debug_bounds("location").is_none());
        }
        resize(&view, cx, 320.);
        assert_line(cx, &["pill-runtime", "pill-machine", "location"]);
        assert!(cx.debug_bounds("pill-account").is_none());
        assert!(cx.debug_bounds("pill-model").is_none());
        let warning = cx.debug_bounds("composer-sends-to-cloud").unwrap();
        assert_eq!(
            warning.size.width,
            cx.debug_bounds("pill-runtime").unwrap().size.width
        );
        tap(cx, "pill-runtime");
        view.read_with(cx, |app, _| assert!(!app.dir_picker && !app.model_picker));
        tap(cx, "composer-input");
        draw(cx);
        assert_line(cx, &["pill-runtime", "pill-machine", "location"]);
        assert!(cx.debug_bounds("location").unwrap().size.width >= px(96.));
        assert_eq!(
            warning.size,
            cx.debug_bounds("composer-sends-to-cloud").unwrap().size
        );
        assert!(cx.debug_bounds("pill-account").is_none());
        assert!(cx.debug_bounds("pill-model").is_none());

        cx.update(|window, cx| window.blur(cx));
        view.update(cx, |app, cx| {
            app.focus_tab(0, cx);
            assert!(app.swipe.feed(-105., 0., std::time::Instant::now()));
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("composer-sends-to-cloud").is_none());
        assert!(cx.debug_bounds("preview-composer-sends-to-cloud").is_some());
    }

    #[gpui::test]
    fn computer_line_preserves_distinct_controls_and_preview_ownership(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            let mut computer = row();
            let context = computer.context.as_mut().unwrap();
            context.execution_machine = Some("workstation".repeat(12));
            context.model = Some("custom-model".repeat(14));
            context.repo = Some("wide-project".repeat(12));
            app.open_local_chat(computer, None, cx);
            cx.notify();
        });
        for scale in [1., 1.6, 2.] {
            let _settings = crate::system::settings_fixture(scale, false, false);
            for width in [280., 320., 390., 430., 1024.] {
                resize(&view, cx, width);
                assert_line(cx, COMPUTER);
            }
        }
        resize(&view, cx, 320.);
        for &id in COMPUTER {
            tap(cx, id);
            view.read_with(cx, |app, _| assert!(!app.dir_picker && !app.model_picker));
        }
        view.update(cx, |app, cx| {
            app.focus_tab(0, cx);
            assert!(app.swipe.feed(-105., 0., std::time::Instant::now()));
            cx.notify();
        });
        draw(cx);
        for id in [
            "preview-pill-runtime",
            "preview-pill-machine",
            "preview-location",
            "preview-pill-model",
            "preview-pill-account",
        ] {
            assert!(cx.debug_bounds(id).is_some(), "missing {id}");
        }
        view.read_with(cx, |app, _| {
            assert_eq!(
                Labels::for_session(&app.session, app.computer_session(app.active_tab)).repo,
                "/repo"
            );
            let p = &app.parked[0];
            assert_eq!(
                Labels::for_session(&p.session, app.computer_session(p.id)).account,
                "w***k@example.com"
            );
        });
    }
}
