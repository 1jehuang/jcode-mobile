//! Session facts around the editor. The runtime doing inference and the machine
//! executing tools are independent. Never use the phone's sign-in as a route.
use super::session_facts::{Ink, Location, Machine, Runtime, clean};
use super::*;
use crate::ink_border::Icon;
use crate::labels::pretty_model;
use jcode_mobile_core::mobile_sync::SyncedSession;

#[derive(Debug, PartialEq)]
struct Labels<'a> {
    runtime: Option<Runtime>,
    machine: Machine<'a>,
    repo: String,
    model: String,
    method: &'static str,
}

fn method_label(method: Option<&str>) -> &'static str {
    match method {
        Some("api_key") => "API key",
        Some("oauth") => "OAuth",
        _ => "Account",
    }
}

impl<'a> Labels<'a> {
    fn for_session(session: &SessionState, computer: Option<&'a SyncedSession>) -> Self {
        if let Some(row) = computer {
            let live = row.context.as_ref().filter(|_| row.can_message());
            let place = Location::computer(row);
            let model = clean(live.and_then(|c| c.model.as_deref()))
                .or_else(|| clean(row.model.as_deref()));
            return Self {
                runtime: place.runtime,
                machine: place.machine,
                repo: place.repo.unwrap_or_else(|| "No folder".into()),
                model: model.map_or_else(|| "Model".into(), |name| pretty_model(Some(name))),
                method: method_label(live.and_then(|c| c.auth_method.as_deref())),
            };
        }
        let place = Location::cloud(
            session.cloud_workspace(),
            session
                .repo_root
                .as_deref()
                .or(session.working_dir.as_deref()),
            session.sandbox_active(),
        );
        Self {
            runtime: place.runtime,
            machine: place.machine,
            repo: place.repo.unwrap_or_else(|| "Choose folder".into()),
            model: pretty_model(clean(session.model_name.as_deref())),
            method: method_label(session.auth_method.as_deref()),
        }
    }
}

pub(super) const FONT_SIZE: f32 = 10.5;
const SENDS_TO_CLOUD: &str = "Sends to Cloud";
const CLOUD_DETAIL: &str = "Synced history. This session isn’t accepting messages on the computer. Sending continues in Cloud.";

pub(super) fn line_height() -> f32 {
    (f32::from(crate::system::fs(FONT_SIZE)) * 1.3 + 7.).max(22.)
}

// Drop expired metadata even on an idle screen. Coalesce sub-frame clock
// differences. This never requests a refresh or wakes a parked workspace.
pub(super) fn expire_at(
    key: &'static str,
    now: u64,
    deadline: u64,
    window: &mut Window,
    cx: &mut Context<MobileApp>,
) {
    let next = deadline.div_ceil(100) * 100;
    window.use_keyed_state((key, next), cx, |_, cx| {
        cx.spawn(async move |clock, cx| {
            cx.background_executor().timer(Duration::from_millis(next - now)).await;
            let _ = clock.update(cx, |_, cx| cx.notify());
        })
    });
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum RuntimeMark {
    Cloud,
    Text(&'static str),
}

/// Only shorten the painted text. VoiceOver and taps still identify the
/// runtime, execution machine and authentication method, never an email.
struct Line<'a> {
    runtime: Option<RuntimeMark>,
    machine: &'a str,
    model: &'a str,
    method: &'static str,
    effort: Option<&'a str>,
}

impl<'a> Line<'a> {
    fn fit(
        facts: &'a Labels<'_>,
        failover: bool,
        show_route: bool,
        effort: Option<&'a str>,
        cells: usize,
    ) -> Self {
        let mut line = Self {
            runtime: if failover {
                Some(RuntimeMark::Text(SENDS_TO_CLOUD))
            } else {
                facts.runtime.map(|rt| match rt {
                    Runtime::Serverless => RuntimeMark::Cloud,
                    _ => RuntimeMark::Text(rt.label()),
                })
            },
            machine: match facts.machine {
                Machine::Empty | Machine::Sandbox => "",
                machine => machine.label(),
            },
            model: if show_route { &facts.model } else { "" },
            // Saved history has no current serving account. Don't display a
            // generic account control in place of the actual destination.
            method: if show_route && facts.runtime != Some(Runtime::Synced) {
                facts.method
            } else {
                ""
            },
            effort,
        };
        // As in the TUI, step down one fact at a time. Reserve useful prefixes
        // for unbounded fields, not the entire width of a custom model or host.
        let len = |s: &str| s.chars().take(14).count();
        // Allow two extra cells for rounding and minimum hit widths so
        // the method compacts before it squeezes both the host and model.
        let fixed = 3 + 2;
        let crowded = |l: &Self| {
            fixed + len(l.model)
                + len(l.machine)
                + l.runtime.map_or(0, |rt| match rt {
                    RuntimeMark::Cloud => 3,
                    RuntimeMark::Text(name) => len(name),
                })
                + len(l.method)
                + l.effort.map_or(0, len)
                > cells
        };
        if crowded(&line) && line.model == "Choose model" {
            line.model = "Model";
        }
        if crowded(&line) {
            line.method = match line.method {
                "Account" => "Acct",
                "API key" => "API",
                other => other,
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
        if crowded(&line) {
            line.machine = match facts.machine {
                Machine::CloudVm => "VM",
                Machine::Named("Jcode Cloud") => "Cloud",
                _ => "",
            };
        }
        if crowded(&line) {
            line.effort = line.effort.map(|e| match e {
                "low" => "L",
                "med" => "M",
                "high" => "H",
                other => other,
            });
        }
        line
    }
}

impl MobileApp {
    /// Build both rows from the same session, including when previewing a parked tab.
    pub(super) fn render_composer_context(
        &self,
        session: &SessionState,
        computer: Option<&SyncedSession>,
        preview: bool,
        failover: bool,
        environments: Option<&[jcode_mobile_core::ExecutionEnvironment]>,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> (gpui::Div, gpui::Stateful<gpui::Div>) {
        let mut facts = Labels::for_session(session, computer);
        // Even an explicit [] supersedes both the old executor and publisher
        // name. Only a nonempty activity strip takes the frame's place.
        if environments.is_some() {
            facts.machine = Machine::Empty;
        }
        let has_environments = environments.is_some_and(|rows| !rows.is_empty());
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
        // sizes prefer the destination to several ellipses.
        let show_route = !self.keyboard_up && (!saved || (room >= 20. && facts.model != "Model"));
        let show_machine = !has_environments && (!failover || room >= 8.);
        let runtime_caption = if has_environments && show_route && room >= 40. {
            Runtime::Serverless.label()
        } else { "" };
        let effort = clean(session.reasoning_effort.as_deref())
            .filter(|_| show_route && cloud && session.model_name.is_some());
        let fields = usize::from(show_machine)
            + usize::from(show_route)
            + usize::from(show_route && !saved)
            + usize::from(effort.is_some());
        let gaps = (fields + usize::from(facts.runtime.is_some() || failover)).saturating_sub(1);
        let caption_width = if runtime_caption.is_empty() { 0. } else { (runtime_caption.len() as f32 * cell).ceil() + 4. };
        let width = (available - gap * gaps as f32 - caption_width).max(0.);
        let line = Line::fit(
            &facts,
            failover,
            show_route,
            effort,
            (width / cell) as usize,
        );
        // Leave the destination intact. In extreme widths even minimum tap
        // widths must yield, rather than pushing a neighbor off the screen.
        let cloud_width = (em * 1.6).max(20.);
        let remaining = width - line.runtime.map_or(0., |rt| match rt {
            RuntimeMark::Cloud => cloud_width,
            RuntimeMark::Text(text) => (text.len() as f32 * cell).ceil() + 2.,
        });
        let share = (remaining / fields.max(1) as f32).max(0.);
        // Width floors protect long names from truncation. Don't turn them
        // into uneven gutters around short methods like API.
        let text_width = |s: &str| (s.chars().take(24).count() as f32 * cell).ceil();
        // Git owns only the space after the path. Leave it most of the row
        // even for long paths, and give the folder the whole row without Git.
        // The metadata row below the input still gets the full width.
        let repo_room = if !preview && self.attach.menu {
            (available - attachments::ACTIONS_WIDTH - attachments::ACTION_GAP).max(0.)
        } else {
            available
        };
        let repo_width = (text_width(&facts.repo) + 18.)
            .max(64.)
            .min((repo_room * 0.4).floor());
        let git = if preview {
            None
        } else {
            self.render_git_summary(repo_room - repo_width - gap, t, cx)
        };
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
                    icon: Option<Icon>| {
            let destination = id == "pill-runtime" && failover;
            let detail = if destination {
                CLOUD_DETAIL.to_owned()
            } else if id == "pill-machine" && facts.machine == Machine::Empty {
                full.to_owned()
            } else {
                format!("{kind}: {full}")
            };
            let color = match id {
                "pill-runtime" if destination => t.warning,
                "pill-runtime" => ink.runtime,
                "pill-machine" if facts.machine == Machine::Empty => t.text_secondary,
                "pill-machine" => ink.machine,
                "location" => ink.repo,
                "pill-model" => ink.model,
                _ => t.text_secondary,
            };
            let interactive = cloud && matches!(id, "location" | "pill-model" | "pill-account");
            let min_width = min_width.min(text_width(text).max(24.));
            div()
                .id(id)
                .debug_selector(|| selector(id))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(3.))
                .h(px(line_height()))
                .min_w(px(min_width.min(share)))
                .when(id == "pill-runtime", |d| d.flex_none())
                .whitespace_nowrap()
                .overflow_hidden()
                .when_some(icon, |d, icon| {
                    if let Icon::Kernel { .. } = icon {
                        let side = cloud_width.min(line_height() - 2.).min(share);
                        return d.child(crate::ink_border::ink_icon(icon, side, side, color));
                    }
                    let w = if id == "pill-runtime" { cloud_width } else { em * 1.3 };
                    d.child(crate::ink_border::ink_icon(icon, w, w / 1.5, color))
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
        let repository = div()
            .w_full()
            .min_w_0()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(gap))
            .child(
                pill(
                    "location",
                    "Repository or directory",
                    &facts.repo,
                    &facts.repo,
                    0.,
                    None,
                )
                .h(px(git_info::summary_height()))
                .px(px(8.))
                .justify_start()
                .when(git.is_some(), |d| d.w(px(repo_width)).flex_none())
                .when(git.is_none(), |d| d.flex_1()),
            )
            .children(git);
        let machine_icon = facts.machine.icon();
        let metadata = div()
            .id("chat-metadata")
            .debug_selector(|| selector("chat-metadata"))
            .w_full()
            .min_w_0()
            .h(px(line_height()))
            .flex_none()
            .flex()
            .items_center()
            .justify_start()
            .gap(px(gap))
            .overflow_hidden()
            .when_some(line.runtime, |d, mark| {
                let (full, text, icon) = match mark {
                    RuntimeMark::Cloud => (Runtime::Serverless.label(), runtime_caption, Some(Icon::Svg("icons/cloud.svg"))),
                    RuntimeMark::Text(name) => (name, name, None),
                };
                d.child(pill("pill-runtime", "Runtime", full, text, 0., icon))
            })
            .when(show_machine, |d| {
                d.child(pill(
                    "pill-machine",
                    if saved {
                        "Source computer"
                    } else {
                        "Execution machine"
                    },
                    facts.machine.label(),
                    line.machine,
                    24.,
                    // Don't paint two clouds next to one another when the
                    // execution machine's name is already visible.
                    (machine_icon != Icon::Svg("icons/cloud.svg") || line.machine.is_empty()
                        || line.runtime != Some(RuntimeMark::Cloud)).then_some(machine_icon),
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
                ).ml_auto())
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
                .when(!line.method.is_empty(), |d| {
                    d.child(pill(
                        "pill-account",
                        "Authentication",
                        facts.method,
                        line.method,
                        (5. * cell).ceil().max(32.),
                        None,
                    ))
                })
            });
        (repository, metadata)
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
        assert_eq!(
            Labels::for_session(&session, Some(&computer)),
            Labels {
                runtime: Some(Runtime::Serverless),
                machine: Machine::Named("buildbox"),
                repo: "/widgets".into(),
                model: "Opus 5.5".into(),
                method: "OAuth"
            }
        );
        let context = computer.context.as_mut().unwrap();
        context.runtime = Some("local".into());
        context.execution_machine = None;
        context.auth_method = Some("api_key".into());
        let facts = Labels::for_session(&session, Some(&computer));
        assert_eq!(facts.machine, Machine::Named("XPS14"));
        assert_eq!(facts.runtime, Some(Runtime::Local));
        assert_eq!(facts.method, "API key");
        computer.live = false;
        let facts = Labels::for_session(&session, Some(&computer));
        assert_eq!(facts.runtime, Some(Runtime::Synced));
        assert_eq!(facts.method, "Account");
        let old: SyncedSession =
            serde_json::from_value(json!({"session_id":"old", "source":"local", "live":true,
            "model":"gpt-5.1", "cwd":"/src/other/", "context":{"runtime":5}}))
            .unwrap();
        let facts = Labels::for_session(&session, Some(&old));
        assert_eq!(facts.runtime, None);
        assert_eq!(facts.repo, "/other");
        assert_eq!(facts.model, "GPT-5.1");
        assert_eq!(facts.method, "Account");
    }

    #[test]
    fn cloud_repo_is_scoped_to_its_inspected_directory() {
        let mut s = SessionState::default();
        s.working_dir = Some("/home/ec2-user/project/src".into());
        s.repo_root = Some("/home/ec2-user/project".into());
        s.auth_method = Some("oauth".into());
        s.account_masked_email = Some("unmasked@example.com".into());
        assert_eq!(Labels::for_session(&s, None).repo, "/project");
        assert_eq!(Labels::for_session(&s, None).method, "OAuth");
        s.repo_root = None;
        s.working_dir = Some("/home/ec2-user/next/".into());
        assert_eq!(Labels::for_session(&s, None).repo, "/next");
    }

    #[test]
    fn footer_keeps_auth_method_without_an_address_or_abbreviating_the_destination() {
        let computer = row();
        let facts = Labels::for_session(&SessionState::default(), Some(&computer));
        let full = Line::fit(&facts, false, true, None, 90);
        assert_eq!(full.method, "OAuth");
        assert_eq!(full.machine, "buildbox");
        assert_eq!(full.runtime, Some(RuntimeMark::Cloud));
        let tight = Line::fit(&facts, false, true, None, 25);
        assert_eq!(tight.method, "OAuth");
        assert_eq!(tight.machine, ""); // retain only the laptop icon
        assert_eq!(tight.runtime, Some(RuntimeMark::Cloud));
        for cells in [18, 32, 90] {
            let sending = Line::fit(&facts, true, false, None, cells);
            assert_eq!(sending.runtime, Some(RuntimeMark::Text("Sends to Cloud")));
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

    fn assert_repository(cx: &mut VisualTestContext, has_git: bool) {
        let repo = cx.debug_bounds("location").unwrap();
        let meta = cx.debug_bounds("chat-metadata").unwrap();
        assert_eq!(repo.left(), meta.left());
        assert!(repo.bottom() <= cx.debug_bounds("attach-photo").unwrap().top());
        assert!(repo.bottom() <= cx.debug_bounds("composer-input").unwrap().top());
        assert!((f32::from(repo.size.height) - git_info::summary_height()).abs() <= 1.);
        let git = cx.debug_bounds("composer-git-status");
        assert_eq!(git.is_some(), has_git);
        if let Some(git) = git {
            assert_eq!(git.top(), repo.top());
            assert_eq!(git.bottom(), repo.bottom());
            assert_eq!(git.right(), meta.right());
            assert!(repo.right() < git.left());
            assert!(repo.size.width >= px(64.) && git.size.width > repo.size.width);
        } else {
            assert_eq!(repo.right(), meta.right());
        }
    }

    const COMPUTER: &[&str] = &["pill-runtime", "pill-machine", "pill-model", "pill-account"];

    #[gpui::test]
    fn sandbox_changes_only_the_machine_mark_and_tap_description(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1., true, false);
        let (view, cx) = mount(cx);
        resize(&view, cx, 320.);
        let target = cx.debug_bounds("pill-machine").unwrap();
        for active in [false, true, false] {
            if active {
                view.update(cx, |app, cx| {
                    app.session = session_facts::sandbox_session("session_exec-chat");
                    cx.notify();
                });
            }
            draw(cx);
            assert_line(cx, COMPUTER);
            assert_eq!(cx.debug_bounds("pill-machine").unwrap().size, target.size);
            tap(cx, "pill-machine");
            view.read_with(cx, |app, _| {
                let facts = Labels::for_session(&app.session, None);
                let line = Line::fit(&facts, false, true, None, 100);
                assert_eq!(line.runtime, Some(RuntimeMark::Cloud));
                assert_eq!(line.machine, "");
                assert_eq!(facts.machine.icon(), Icon::Kernel { active });
                let detail = if active { "Execution machine: Sandbox" } else { "No active execution environment" };
                assert_eq!(app.test_toast(), Some(detail));
                assert!(!app.dir_picker && !app.model_picker);
            });
            if active {
                view.update(cx, |app, cx| {
                    app.session.apply(ConnectionOutput::Phase(ConnectionPhase::Disconnected));
                    cx.notify();
                });
            }
        }
    }

    #[gpui::test]
    fn standalone_repo_stays_above_editor_and_footer_stays_compact(cx: &mut TestAppContext) {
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
                let send = cx.debug_bounds("send").unwrap();
                let editor_bottom = send.bottom();
                assert_eq!(send.size.height, px(44.));
                assert_eq!(meta.top() - editor_bottom, footer.bottom() - meta.bottom());
                assert!(footer.bottom() - editor_bottom <= px(26.));
                assert!(meta.size.height >= px(22.));

                assert_repository(cx, false);
                let machine = cx.debug_bounds("pill-machine").unwrap();
                let runtime = cx.debug_bounds("pill-runtime").unwrap();
                assert_eq!(runtime.left(), meta.left());
                assert_eq!(runtime.size.width, px(20.));
                assert_eq!(machine.left() - runtime.right(), px(6.));
                if !typing {
                    let model = cx.debug_bounds("pill-model").unwrap();
                    let method = cx.debug_bounds("pill-account").unwrap();
                    assert!(model.left() > machine.right());
                    assert!(method.left() > model.right());
                    assert_eq!(method.right(), meta.right());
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
        for scale in [1., 1.6, 2., 3.1] {
            let _settings = crate::system::settings_fixture(scale, false, false);
            for width in [320., 390., 700.] {
                resize(&view, cx, width);
                assert_line(
                    cx,
                    &[
                        "pill-runtime",
                        "pill-machine",
                        "pill-account",
                        "pill-model",
                        "pill-effort",
                    ],
                );
                assert_repository(cx, true);
            }
        }
        let _settings = crate::system::settings_fixture(1.6, false, false);
        resize(&view, cx, 320.);
        tap(cx, "location");
        view.read_with(cx, |app, _| {
            assert!(app.dir_picker && !app.git_info.open && !app.model_picker)
        });
        tap(cx, "dir-dismiss");
        tap(cx, "composer-input");
        cx.simulate_resize(gpui::size(px(320.), px(568.)));
        view.update(cx, |app, cx| {
            app.seed_git_demo("git-clean");
            app.git_info.open = false;
            app.device = Some((320., 568.));
            app.inset_anim = None;
            cx.notify();
        });
        draw(cx);
        assert_repository(cx, true);
        let keyboard = cx.debug_bounds("sim-keyboard").unwrap();
        assert!(cx.debug_bounds("chat-metadata").unwrap().bottom() <= keyboard.top());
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
            assert_repository(cx, false);
        }
        resize(&view, cx, 320.);
        assert_line(cx, &["pill-runtime", "pill-machine"]);
        assert_repository(cx, false);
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
        assert_line(cx, &["pill-runtime", "pill-machine"]);
        assert_repository(cx, false);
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
                assert_repository(cx, false);
            }
        }
        resize(&view, cx, 320.);
        for id in COMPUTER.iter().copied().chain(["location"]) {
            tap(cx, id);
            view.read_with(cx, |app, _| {
                assert!(!app.dir_picker && !app.model_picker && !app.git_info.open)
            });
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
        let repo = cx.debug_bounds("preview-location").unwrap();
        assert!(repo.bottom() <= cx.debug_bounds("preview-composer-input").unwrap().top());
        assert_eq!(
            repo.size.width,
            cx.debug_bounds("preview-chat-metadata").unwrap().size.width
        );
        view.read_with(cx, |app, _| {
            assert_eq!(
                Labels::for_session(&app.session, app.computer_session(app.active_tab)).repo,
                "/repo"
            );
            let p = &app.parked[0];
            assert_eq!(
                Labels::for_session(&p.session, app.computer_session(p.id)).method,
                "OAuth"
            );
        });
    }
}
