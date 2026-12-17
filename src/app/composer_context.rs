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
            model: pretty_model(session.model_name.as_deref()),
            account: account(
                session.auth_method.as_deref(),
                session.account_masked_email.as_deref(),
            ),
        }
    }
}

pub(super) fn pill_height() -> f32 {
    (f32::from(crate::system::fs(10.5)) * 1.3 + 7.).max(22.)
}

impl MobileApp {
    pub(super) fn render_composer_context(
        &self,
        session: &SessionState,
        computer: Option<&SyncedSession>,
        preview: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let facts = Labels::for_session(session, computer);
        let ink = Ink::new(t, facts.runtime);
        let cloud = computer.is_none();
        let show_route = !self.keyboard_up;
        let wide = self.content_width() >= 650. * crate::system::text_scale();
        let git = if show_route && cloud && !preview {
            self.render_git_summary(t, cx)
        } else {
            None
        };
        let pill = |id: &'static str,
                    kind: &'static str,
                    text: String,
                    min_width: f32,
                    icon: Option<&'static str>| {
            let detail = format!("{kind}: {text}");
            let color = match id {
                "pill-runtime" => ink.runtime,
                "pill-machine" => ink.machine,
                "location" => ink.repo,
                "pill-model" => ink.model,
                _ => t.text_secondary,
            };
            let interactive = cloud && matches!(id, "location" | "pill-model" | "pill-account");
            div()
                .id(id)
                .debug_selector(move || {
                    if preview {
                        format!("preview-{id}")
                    } else {
                        id.into()
                    }
                })
                .flex()
                .items_center()
                .justify_center()
                .gap(px(4.))
                .h(px(pill_height()))
                .px(px(8.))
                .min_w(px(min_width))
                .flex_shrink_1()
                .rounded_full()
                .ink_border(999., t.text_muted)
                .whitespace_nowrap()
                .overflow_hidden()
                .when_some(icon, |d, path| {
                    d.child(crate::ink_border::ink_icon(path, 13., 11., color))
                })
                .child(label(text, color, 10.5).min_w_0().truncate())
                .when(!preview, |d| {
                    d.cursor_pointer()
                        .a11y_button(detail.clone())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if !interactive {
                                // A compact pill can be truncated. Reveal the full safe value,
                                // never the Cloud picker for a computer-owned session.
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
        let group = || {
            div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(4.))
                .min_w_0()
                .overflow_hidden()
        };
        let where_running = group()
            .when_some(facts.runtime, |d, rt| {
                d.child(pill(
                    "pill-runtime",
                    "Runtime",
                    rt.label().into(),
                    66.,
                    None,
                ))
            })
            .child(pill(
                "pill-machine",
                "Execution machine",
                facts.machine,
                64.,
                Some(machine_icon),
            ))
            .child(pill(
                "location",
                "Repository or directory",
                facts.repo,
                96.,
                Some("icons/git-branch.svg"),
            ));
        div()
            .id("chat-metadata")
            .debug_selector(move || {
                if preview {
                    "preview-chat-metadata".into()
                } else {
                    "chat-metadata".into()
                }
            })
            .w_full()
            .min_w_0()
            .flex_none()
            .flex()
            .justify_center()
            .gap(px(4.))
            .px(px(4.))
            .when(!wide, |d| d.flex_col())
            // The repository always gets its own minimum width, even when the
            // keyboard is up. Never let a long account or branch displace it.
            .child(where_running)
            .when(show_route, |d| {
                let effort = session
                    .reasoning_effort
                    .as_deref()
                    .filter(|_| cloud && session.model_name.is_some());
                let route = group()
                    .child(pill("pill-model", "Model", facts.model, 66., None))
                    .when_some(clean(effort), |d, e| {
                        d.child(pill("pill-effort", "Reasoning", e.into(), 38., None))
                    })
                    .child(pill("pill-account", "Account", facts.account, 80., None));
                d.child(route.children(git))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::navigation_coverage::{draw, mount};
    use gpui::TestAppContext;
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
        assert_eq!(facts(&computer).runtime, Some(Runtime::Offline));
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

    #[gpui::test]
    fn narrow_computer_footer_keeps_five_distinct_pills_and_preview_ownership(
        cx: &mut TestAppContext,
    ) {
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
        for width in [320., 390., 430., 1024.] {
            cx.simulate_resize(gpui::size(px(width), px(768.)));
            view.update(cx, |app, cx| {
                app.device = Some((width, 768.));
                cx.notify()
            });
            draw(cx);
            let meta = cx.debug_bounds("chat-metadata").unwrap();
            let mut bounds = Vec::new();
            for id in [
                "pill-runtime",
                "pill-machine",
                "location",
                "pill-model",
                "pill-account",
            ] {
                let b = cx.debug_bounds(id).unwrap();
                assert!(
                    b.left() >= meta.left()
                        && b.right() <= meta.right()
                        && b.top() >= meta.top()
                        && b.bottom() <= meta.bottom(),
                    "{id} clipped at {width} {b:?} {meta:?}"
                );
                assert!(b.size.width >= px(if id == "location" { 96. } else { 60. }));
                assert!(
                    bounds.iter().all(|other| !b.intersects(other)),
                    "overlap at {id}"
                );
                bounds.push(b);
            }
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
