use super::*;
use crate::app::navigation_coverage::{draw, mount, tap};
use gpui::{TestAppContext, VisualTestContext};
use jcode_mobile_core::{EnvironmentKind::*, EnvironmentState::*, mobile_sync::SyncedTranscript};
use serde_json::json;

const SESSION: &str = "session_exec-cloud_1";

fn mixed() -> Vec<ExecutionEnvironment> {
    [(Sandbox, "Sandbox 1", Busy), (Sandbox, "Sandbox 2", Idle), (Device, "xps14", Offline)]
        .map(|(kind, name, state)| ExecutionEnvironment { kind, name: name.into(), state })
        .into()
}

fn cloud(session: &mut SessionState, environments: Vec<ExecutionEnvironment>) {
    session.phase = ConnectionPhase::Connected;
    session.session_id = Some(SESSION.into());
    session.model_name = Some("gpt-5.1".into());
    session.serving_route = Some(jcode_mobile_core::ServingRoute {
        selected_auth_method: Some("oauth"),
        ..Default::default()
    });
    session.reasoning_effort = Some("high".into());
    session.apply(ConnectionOutput::ExecutionEnvironments { session_id: SESSION.into(), environments });
}

fn resize(view: &Entity<MobileApp>, cx: &mut VisualTestContext, w: f32, h: f32) {
    cx.simulate_resize(gpui::size(px(w), px(h)));
    view.update(cx, |app, cx| {
        app.safe.bottom = 34.;
        app.device = Some((w, h));
        app.inset_anim = None;
        cx.notify();
    });
    draw(cx);
}

#[test]
fn words_shapes_spoken_labels_and_contrast_work_without_color() {
    let rows = mixed();
    assert_eq!(details(&rows), "Sandbox 1, Busy. Sandbox 2, Idle. Device xps14, Offline");
    assert!(Layout::fit(&rows, 390. - 24., FONT_SIZE).words);
    let compact = Layout::fit(&rows, 320. - 24., FONT_SIZE);
    assert!(!compact.words && compact.pages.len() == 1);
    assert_eq!([Busy, Idle, Offline].map(|s| status(s, false)), ["●", "○", "×"]);
    let luminance = |ink: Hsla| {
        let linear = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        let rgb = ink.to_rgb();
        0.2126 * linear(rgb.r) + 0.7152 * linear(rgb.g) + 0.0722 * linear(rgb.b)
    };
    for theme in [Theme::pure_black(), Theme::light_neutral(), Theme::paper()] {
        let background = luminance(theme.background);
        for state in [Busy, Idle, Offline] {
            let ink = luminance(color(state, &theme));
            let ratio = (ink.max(background) + 0.05) / (ink.min(background) + 0.05);
            assert!(ratio >= 4.5, "{state:?} contrast {ratio}");
        }
    }
}

#[test]
fn a_disconnected_link_does_not_paint_last_turns_idle_targets_as_attached() {
    let mut session = SessionState::default();
    cloud(&mut session, mixed());
    assert!(session.sandbox_active());
    assert_eq!(rows(&session, None).unwrap().len(), 3);
    session.apply(ConnectionOutput::Phase(ConnectionPhase::Disconnected));
    assert!(!session.sandbox_active());
    assert!(rows(&session, None).is_none());
    assert_eq!(session.execution_environments.as_ref().unwrap()[0].state, Idle);
}

#[test]
fn long_names_and_large_text_keep_every_environment_reachable_in_order() {
    let rows: Vec<_> = (1..=32)
        .map(|n| ExecutionEnvironment { kind: Device, name: format!("{:0>48}", n), state: Offline })
        .collect();
    for em in [FONT_SIZE, 2. * FONT_SIZE, 3.1 * FONT_SIZE] {
        let layout = Layout::fit(&rows, 226., em);
        assert_eq!(layout.pages.len(), rows.len());
        assert_eq!(layout.pages.iter().cloned().flatten().collect::<Vec<_>>(), (0..32).collect::<Vec<_>>());
        assert!(layout.available >= layout.icon + 2. * INNER + layout.cell);
        assert!(details(&rows[31..]).contains(&rows[31].name));
    }
    let layout = Layout::fit(&mixed(), 180., 3.1 * FONT_SIZE);
    assert_eq!(layout.name(&mixed()[1]), "#2");
}

#[gpui::test]
fn computer_activity_never_moves_the_editor_or_creates_a_second_footer(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let mut computer: SyncedSession = serde_json::from_value(json!({
        "session_id":"desk", "source":"local", "host":"xps14", "live":true,
        "context":{"runtime":"serverless", "model":"gpt-6.3-astra", "auth_method":"api_key",
                   "execution_environments":[]}
    })).unwrap();
    let poll = |app: &mut MobileApp, computer: &SyncedSession| {
        app.apply_local_poll(app.active_tab, Ok(SyncedTranscript {
            session: computer.clone(), messages: vec![],
        }), None);
    };
    view.update(cx, |app, cx| {
        app.open_local_chat(computer.clone(), None, cx);
        poll(app, &computer);
    });
    for typing in [false, true] {
        if typing { tap(cx, "composer-input"); }
        resize(&view, cx, 390., 844.);
        let editor = cx.debug_bounds("composer-input").unwrap();
        let footer = cx.debug_bounds("chat-composer").unwrap();
        for state in [Some(Idle), Some(Busy), Some(Offline), None] {
            computer.context.as_mut().unwrap().execution_environments = Some(state.into_iter().map(|state| {
                ExecutionEnvironment { kind: Device, name: "xps14".into(), state }
            }).collect());
            view.update(cx, |app, cx| {
                poll(app, &computer);
                cx.notify();
            });
            draw(cx);
            assert_eq!(cx.debug_bounds("composer-input"), Some(editor), "{state:?}, typing={typing}");
            assert_eq!(cx.debug_bounds("chat-composer"), Some(footer));
            let meta = cx.debug_bounds("chat-metadata").unwrap();
            assert_eq!(meta.top() - cx.debug_bounds("send").unwrap().bottom(), footer.bottom() - meta.bottom());
            assert_eq!(cx.debug_bounds("pill-machine").is_some(), state.is_none());
            assert_eq!(cx.debug_bounds("pill-model").is_some(), !typing);
            assert_eq!(cx.debug_bounds("pill-account").is_some(), !typing);
            if let Some(state) = state {
                let chip = cx.debug_bounds(match state {
                    Idle => "environment-0-Idle",
                    Busy => "environment-0-Busy",
                    Offline => "environment-0-Offline",
                }).unwrap();
                assert_eq!(chip.center().y, meta.center().y);
                assert!(chip.left() >= cx.debug_bounds("pill-runtime").unwrap().right());
                assert!(chip.right() <= cx.debug_bounds("pill-model").map_or(meta.right(), |b| b.left()));
            }
        }
    }
}

#[gpui::test]
fn inline_activity_preserves_all_controls_and_safe_area(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, _| {
        app.session.session_id = Some("legacy-vm".into());
        app.session.phase = ConnectionPhase::Connected;
    });
    resize(&view, cx, 390., 844.);
    assert!(cx.debug_bounds("pill-machine").is_some());
    assert!(cx.debug_bounds("chat-environments").is_none());
    view.update(cx, |app, _| cloud(&mut app.session, vec![]));
    resize(&view, cx, 390., 844.);
    let before = cx.debug_bounds("chat-composer").unwrap();
    assert!(cx.debug_bounds("chat-environments").is_none());
    tap(cx, "pill-machine");
    view.read_with(cx, |app, _| assert_eq!(app.test_toast(), Some("No active execution environment")));
    assert!(cx.debug_bounds("pill-model").is_some());
    view.update(cx, |app, _| cloud(&mut app.session, mixed()));
    resize(&view, cx, 390., 844.);
    let after = cx.debug_bounds("chat-composer").unwrap();
    assert_eq!(after, before);
    for scale in [1., 1.6, 2., 3.1] {
        let _settings = crate::system::settings_fixture(scale, false, false);
        for width in [280., 320., 390., 740.] {
            resize(&view, cx, width, 844.);
            let strip = cx.debug_bounds("chat-environments").unwrap();
            let meta = cx.debug_bounds("chat-metadata").unwrap();
            assert!(strip.top() >= cx.debug_bounds("send").unwrap().bottom());
            assert_eq!(strip.center().y, meta.center().y);
            assert!(meta.bottom() <= px(844. - 34.));
            assert!(cx.debug_bounds("pill-machine").is_none());
            let mut left = meta.left();
            for name in ["pill-runtime", "chat-environments", "pill-model", "pill-effort", "pill-account"] {
                let Some(b) = cx.debug_bounds(name) else {
                    assert!(matches!(name, "pill-effort" | "pill-account") && scale > 2. && width < 390.);
                    continue;
                };
                assert!(b.left() >= left && b.right() <= meta.right() && b.size.width >= px(18.),
                    "{name}: {b:?} in {meta:?} at {width}/{scale}");
                left = b.right();
            }
            let mut left = strip.left();
            for name in
                ["environment-0-Busy", "environment-1-Idle", "environment-2-Offline", "environments-page"]
            {
                let Some(b) = cx.debug_bounds(name) else {
                    assert!(name == "environments-page" || cx.debug_bounds("environments-page").is_some());
                    continue;
                };
                assert!(
                    b.left() >= left
                        && b.right() <= strip.right()
                        && b.top() >= strip.top()
                        && b.bottom() <= strip.bottom(),
                    "{name}: {b:?} in {strip:?}"
                );
                left = b.right();
            }
        }
    }
    resize(&view, cx, 390., 844.);
    tap(cx, "pill-model");
    view.read_with(cx, |app, _| assert!(app.model_picker && !app.dir_picker));
}

#[gpui::test]
fn activity_usage_and_cost_share_the_route_even_at_maximum_text(cx: &mut TestAppContext) {
    use jcode_mobile_core::{ServingRoute, SessionApiCost, session::ContextWindow};
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        cloud(&mut app.session, mixed());
        app.session.apply(ConnectionOutput::ServingRoute {
            session_id: SESSION.into(),
            route: ServingRoute {
                provider: Some("anthropic"), model: Some("claude-opus-5-5".into()),
                auth_method: Some("api_key"), selected_auth_method: None, reasoning_effort: Some("medium".into()),
                selected_account_masked_email: None,
                session_api_cost: Some(SessionApiCost { nanos: 1_578_000_000, partial: true }),
            },
        });
        app.session.context_window = ContextWindow { used: Some(42_000), budget: Some(200_000) };
        app.composer.update(cx, |input, cx| input.set_text("Unsent", cx));
    });
    // At 740pt the docked sidebar leaves only 440pt for the conversation.
    for (width, scale) in [(1024., 1.), (740., 1.), (390., 1.), (320., 1.8), (320., 3.1), (280., 3.1)] {
        let _settings = crate::system::settings_fixture(scale, true, false);
        resize(&view, cx, width, 844.);
        let meta = cx.debug_bounds("chat-metadata").unwrap();
        let mut left = meta.left();
        for name in ["pill-runtime", "chat-environments", "chat-usage", "pill-model", "pill-effort",
            "pill-provider", "pill-account", "pill-cost"] {
            let Some(b) = cx.debug_bounds(name) else {
                assert!(width < 1024. && matches!(name, "chat-usage" | "pill-effort" | "pill-provider" | "pill-account"),
                    "missing {name} at {width}/{scale}");
                continue;
            };
            assert!(b.left() >= left && b.right() <= meta.right() && b.size.width >= px(18.),
                "{name} {b:?} outside {meta:?} at {width}/{scale}");
            assert_eq!(b.center().y, meta.center().y);
            left = b.right();
        }
        assert_eq!(left, meta.right());
        let editor_bottom = cx.debug_bounds("composer-input").unwrap().bottom()
            .max(cx.debug_bounds("send").unwrap().bottom());
        assert!((meta.top() - editor_bottom).abs() <= px(3.), "{width}/{scale}: {meta:?}, {editor_bottom:?}");
        assert!(cx.debug_bounds("chat-composer").unwrap().bottom() - meta.bottom() <= px(3.));
        if scale > 2. {
            let mark = cx.debug_bounds("environment-0-Busy").unwrap();
            let next = cx.debug_bounds("environments-page").unwrap();
            assert!(mark.size.width >= px(scale * FONT_SIZE * 0.6) && mark.right() <= next.left());
            assert!(next.right() <= cx.debug_bounds("chat-environments").unwrap().right());
        }
    }
    let _settings = crate::system::settings_fixture(3.1, true, false);
    tap(cx, "environments-page");
    draw(cx);
    assert!(cx.debug_bounds("environment-1-Idle").is_some());
    view.read_with(cx, |app, cx| {
        assert_eq!(app.test_toast(), Some("Sandbox 2, Idle"));
        assert_eq!(app.composer.read(cx).text(), "Unsent");
        assert!(!app.model_picker && !app.keyboard_up);
    });
    tap(cx, "pill-model");
    view.read_with(cx, |app, _| assert!(app.model_picker));
}

#[gpui::test]
fn compact_shapes_explain_activity_without_dismissing_the_keyboard(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        cloud(&mut app.session, mixed());
        app.composer.update(cx, |input, cx| input.set_text("Keep writing", cx));
    });
    resize(&view, cx, 320., 568.);
    tap(cx, "composer-input");
    resize(&view, cx, 320., 568.);
    assert!(cx.debug_bounds("environments-page").is_none());
    tap(cx, "chat-environments");
    draw(cx);
    view.read_with(cx, |app, cx| {
        assert_eq!(app.test_toast(), Some(details(&mixed()).as_str()));
        assert_eq!(app.composer.read(cx).text(), "Keep writing");
        assert!(app.keyboard_up && !app.model_picker && !app.dir_picker && app.session.transcript.is_empty());
    });
}

#[gpui::test]
fn typing_shares_one_route_line_and_keeps_the_draft_and_status_pages(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1.8, false, false);
    let (view, cx) = mount(cx);
    let draft = "a long unsent message ".repeat(42);
    let composer = view.update(cx, |app, cx| {
        cloud(&mut app.session, mixed());
        app.composer.update(cx, |input, cx| input.set_text(draft.clone(), cx));
        app.composer.clone()
    });
    cx.update(|window, cx| window.focus(&composer.focus_handle(cx), cx));
    for (w, h) in [(568., 320.), (390., 844.), (320., 568.)] {
        resize(&view, cx, w, h);
        let keyboard = cx.debug_bounds("sim-keyboard").unwrap();
        let strip = cx.debug_bounds("chat-environments").unwrap();
        assert!(strip.top() >= cx.debug_bounds("send").unwrap().bottom());
        assert!(strip.left() >= cx.debug_bounds("pill-runtime").unwrap().right());
        assert!(strip.bottom() <= keyboard.top());
        assert_eq!(strip.center().y, cx.debug_bounds("chat-metadata").unwrap().center().y);
        assert!(cx.debug_bounds("pill-model").is_none());
        assert!(cx.debug_bounds("composer-input").unwrap().top() >= px(68.));
    }
    for name in ["environment-0-Busy", "environment-1-Idle", "environment-2-Offline", "environment-0-Busy"] {
        draw(cx);
        assert!(cx.debug_bounds(name).is_some(), "missing {name}");
        tap(cx, "environments-page");
    }
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), draft);
        assert!(app.keyboard_up && !app.model_picker && !app.dir_picker);
    });
}

#[gpui::test]
fn live_computer_context_is_not_the_active_cloud_tab_or_a_legacy_machine(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let mut computer: SyncedSession = serde_json::from_value(json!({
        "session_id":"desk", "source":"local", "host":"legacy", "live":true,
        "context":{"runtime":"serverless", "execution_machine":"legacy"}
    }))
    .unwrap();
    view.update(cx, |app, cx| {
        cloud(&mut app.session, mixed());
        app.open_local_chat(computer.clone(), None, cx);
    });
    resize(&view, cx, 390., 844.);
    assert!(cx.debug_bounds("chat-environments").is_none());
    assert!(cx.debug_bounds("pill-machine").is_some());
    let poll = |app: &mut MobileApp, session: &SyncedSession| {
        app.apply_local_poll(
            app.active_tab,
            Ok(SyncedTranscript { session: session.clone(), messages: vec![] }),
            None,
        );
    };
    computer.context.as_mut().unwrap().execution_environments = Some(vec![mixed()[2].clone()]);
    view.update(cx, |app, _| poll(app, &computer));
    resize(&view, cx, 390., 844.);
    assert!(cx.debug_bounds("environment-0-Offline").is_some());
    assert!(cx.debug_bounds("pill-machine").is_none());
    let mut legacy = computer.clone();
    legacy.context.as_mut().unwrap().execution_environments = None;
    view.update(cx, |app, _| poll(app, &legacy));
    resize(&view, cx, 390., 844.);
    assert!(cx.debug_bounds("environment-0-Offline").is_some());
    let mut empty = legacy.clone();
    empty.context.as_mut().unwrap().execution_environments = Some(vec![]);
    view.update(cx, |app, _| poll(app, &empty));
    resize(&view, cx, 390., 844.);
    assert!(cx.debug_bounds("chat-environments").is_none());
    tap(cx, "pill-machine");
    view.read_with(cx, |app, _| assert_eq!(app.test_toast(), Some("No active execution environment")));
    view.update(cx, |app, _| {
        poll(app, &computer);
        app.apply_local_poll(app.active_tab, Err("offline".into()), None);
    });
    resize(&view, cx, 390., 844.);
    assert!(cx.debug_bounds("chat-environments").is_none());
    view.update(cx, |app, _| poll(app, &legacy));
    resize(&view, cx, 390., 844.);
    assert!(cx.debug_bounds("chat-environments").is_none() && cx.debug_bounds("pill-machine").is_some());
    view.update(cx, |app, cx| {
        poll(app, &computer);
        let mut other = computer.clone();
        other.session_id = "other".into();
        assert!(rows(&app.session, Some(&other)).is_none());
        other = computer.clone();
        other.live = false;
        assert!(rows(&app.session, Some(&other)).is_none());
        other.live = true;
        other.context.as_mut().unwrap().runtime = Some("local".into());
        assert!(rows(&app.session, Some(&other)).is_none());
        app.focus_tab(0, cx);
        assert!(app.swipe.feed(-105., 0., std::time::Instant::now()));
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("environment-0-Busy").is_some());
    assert!(cx.debug_bounds("preview-environment-0-Offline").is_some());
    assert!(cx.debug_bounds("preview-environment-0-Busy").is_none());
}
