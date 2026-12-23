//! Offline SDK frames plus drawn application windows, never provider requests.
use super::*;
use crate::app::navigation_coverage::{draw, mount, tap};
use gpui::{TestAppContext, VisualTestContext};
use jcode_mobile_core::mobile_sync::{SyncedSession, SyncedTranscript};
use serde_json::{Value, json};
use std::time::Instant;

const CLOUD_DETAIL: &str = "Context: 42000 of 200000 tokens used. 5h: 78% left. 7d: 17% left";

fn event(value: Value) -> ConnectionOutput {
    ConnectionOutput::Event(serde_json::from_value(value).unwrap())
}

fn cloud(s: &mut SessionState) {
    s.session_id = Some("vm".into());
    s.phase = ConnectionPhase::Connected;
    s.apply(event(
        json!({"ev":"model_info", "session_id":"vm", "model":"model",
        "provider":"OpenAI OAuth", "auth_method":"oauth", "account_label":"work",
        "account_masked_email":"a***z@example.test"}),
    ));
    s.apply(event(
        json!({"ev":"token_usage", "session_id":"vm", "input":42_000,
        "output":501, "cache_read_input":30_000, "effective_budget":200_000}),
    ));
    s.apply(event(json!({"ev":"runtime_command_result", "session_id":"vm", "command":"usage",
        "message":"", "data":{"openai":[
            {"label":"home", "email":"a***z@example.test", "five_hour_ratio":0.01},
            {"label":"work", "email":"a***z@example.test", "five_hour_ratio":0.22, "seven_day_ratio":0.83}
        ]}})));
}

#[test]
fn whole_usage_facts_fit_only_the_spare_pixels() {
    let mut s = SessionState::default();
    cloud(&mut s);
    let windows: Vec<_> = s.account_usage[1].windows.iter().collect();
    for scale in [1., 1.6, 3.1] {
        let _settings = crate::system::settings_fixture(scale, false, false);
        let cell = f32::from(crate::system::fs(FONT_SIZE)) * 0.6;
        let fit = |available| {
            let line = Line::fit(s.context_window, &windows, available).unwrap();
            assert!(line.width <= available);
            line
        };
        let wide = fit(56. * cell);
        assert_eq!(wide.context, "Context 42k/200k (21%)");
        let both = fit(32. * cell);
        assert_eq!(both.context, "Ctx 21%");
        assert_eq!(both.limits, "5h 78% · 7d 17% left");
        assert_eq!(wide.limits, both.limits);
        let tight = fit(25. * cell);
        assert_eq!(tight.context, "Ctx 21%");
        assert_eq!(tight.limits, "7d 17% left");
        let context = fit(12. * cell);
        assert_eq!(context.context, "Ctx 21%");
        assert!(context.limits.is_empty());
        assert_eq!(fit(context.width).width, context.width);
        for available in [context.width - 0.5, 0., -5.] {
            assert!(Line::fit(s.context_window, &windows, available).is_none());
        }
    }
    assert_eq!(spoken(s.context_window, &windows), CLOUD_DETAIL);
    assert!(Line::fit(ContextWindow::default(), &[], 100.).is_none());
    let legacy = ContextWindow {
        used: Some(1234),
        budget: None,
    };
    assert_eq!(
        Line::fit(legacy, &[], 240.).unwrap().context,
        "Context 1.2k tokens"
    );
}

#[test]
fn a_single_limit_keeps_the_tightest_window_even_when_reported_last() {
    let mut s = SessionState::default();
    cloud(&mut s);
    s.account_usage[1].windows.push(UsageWindow {
        label: "Opus".into(),
        left_pct: 0,
        resets_at_ms: None,
    });
    let windows: Vec<_> = s.account_usage[1].windows.iter().collect();
    let tight = Line::fit(ContextWindow::default(), &windows, 90.).unwrap();
    assert_eq!(tight.limits, "Opus 0% left");
    assert_eq!(tight.least_left, Some(0));
    assert!(tight.context.is_empty());
    assert!(Line::fit(ContextWindow::default(), &windows, tight.width - 0.5).is_none());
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

#[gpui::test]
fn usage_fits_beside_the_route_without_moving_the_editor(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, _| {
        app.session.session_id = Some("vm".into());
        app.session.phase = ConnectionPhase::Connected;
    });
    resize(&view, cx, 390., 844.);
    let before = cx.debug_bounds("chat-composer").unwrap();
    assert!(cx.debug_bounds("chat-usage").is_none());
    view.update(cx, |app, cx| {
        cloud(&mut app.session);
        cx.notify();
    });
    draw(cx);
    let after = cx.debug_bounds("chat-composer").unwrap();
    assert_eq!(after, before);
    tap(cx, "chat-usage");
    view.read_with(cx, |app, _| {
        assert!(!app.model_picker && !app.dir_picker && !app.keyboard_up)
    });
    for scale in [1., 1.6, 2., 3.1] {
        let _settings = crate::system::settings_fixture(scale, false, false);
        for width in [280., 320., 390., 740.] {
            resize(&view, cx, width, 844.);
            let meta = cx.debug_bounds("chat-metadata").unwrap();
            assert!(meta.top() >= cx.debug_bounds("composer-input").unwrap().bottom());
            assert!(meta.bottom() <= px(844. - 34.));
            let Some(row) = cx.debug_bounds("chat-usage") else {
                assert!(
                    scale > 1. || width < 320.,
                    "usage missing on a {width}pt phone"
                );
                tap(cx, "pill-runtime");
                view.read_with(cx, |app, _| {
                    let detail = app.test_toast().unwrap();
                    assert!(detail.contains(CLOUD_DETAIL));
                    assert!(!detail.contains('@') && !detail.contains("home"));
                });
                continue;
            };
            assert_eq!(row.center().y, meta.center().y);
            assert_eq!(row.size.height, meta.size.height);
            assert!(row.left() >= cx.debug_bounds("pill-machine").unwrap().right());
            assert!(row.right() <= cx.debug_bounds("pill-model").unwrap().left());
            let context = cx.debug_bounds("usage-context").unwrap();
            let limits = cx.debug_bounds("usage-limits");
            if scale == 1. && width >= 390. {
                assert!(limits.is_some());
            }
            for part in [Some(context), limits].into_iter().flatten() {
                assert!(
                    part.left() >= row.left()
                        && part.right() <= row.right()
                        && part.top() >= row.top()
                        && part.bottom() <= row.bottom(),
                    "{width} at {scale}: {part:?} outside {row:?}"
                );
            }
            assert!(limits.is_none_or(|b| context.right() < b.left()));
        }
    }
}

#[gpui::test]
fn usage_yields_to_the_keyboard_and_keeps_the_long_draft(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1.6, false, false);
    let (view, cx) = mount(cx);
    let draft = "a long unsent editable message ".repeat(50);
    let composer = view.update(cx, |app, cx| {
        cloud(&mut app.session);
        app.composer
            .update(cx, |input, cx| input.set_text(draft.clone(), cx));
        app.composer.clone()
    });
    cx.update(|w, cx| w.focus(&composer.focus_handle(cx), cx));
    for (width, h) in [(390., 844.), (320., 568.), (568., 320.)] {
        resize(&view, cx, width, h);
        let keyboard = cx.debug_bounds("sim-keyboard").unwrap();
        let row = cx.debug_bounds("chat-usage").unwrap();
        assert_eq!(
            row.center().y,
            cx.debug_bounds("chat-metadata").unwrap().center().y
        );
        for id in ["composer-input", "send", "chat-metadata", "chat-usage"] {
            let b = cx.debug_bounds(id).unwrap();
            assert!(
                b.top() >= px(68.) && b.bottom() <= keyboard.top(),
                "{id} at {width}x{h}: {b:?} keyboard {keyboard:?}"
            );
        }
        composer.read_with(cx, |input, _| {
            assert_eq!(input.text(), draft);
            if h >= 844. {
                assert_eq!(input.visible_lines, Some(6));
            }
        });
    }
}

#[gpui::test]
fn limits_follow_only_a_fresh_unambiguous_workspace_route(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        cloud(&mut app.session);
        let now = sidebar::now_ms();
        let limits = |app: &MobileApp| {
            app.composer_limits(&app.session, app.active_tab, now)
                .map(|report| {
                    report
                        .windows
                        .iter()
                        .map(|w| w.left_pct)
                        .collect::<Vec<_>>()
                })
        };
        assert_eq!(limits(app), Some(vec![78, 17]));
        app.session.account_label = None;
        assert_eq!(limits(app), None, "colliding masks");
        app.session.account_label = Some("work".into());
        app.session.auth_method = Some("api_key".into());
        assert_eq!(limits(app), None);
        app.session.auth_method = Some("oauth".into());
        app.session.account_masked_email = Some("b***y@example.test".into());
        assert_eq!(limits(app), None, "the label now belongs to another mask");
        app.session.account_masked_email = Some("a***z@example.test".into());
        app.session.account_usage[1].windows[0].resets_at_ms = Some(now);
        assert_eq!(limits(app), Some(vec![17]));
        app.session.account_usage_received = Some(Instant::now() - Duration::from_secs(300));
        assert_eq!(limits(app), None);
        app.session.account_usage_received = Some(Instant::now());
        app.new_tab(cx);
        app.session.phase = ConnectionPhase::Connected;
        app.session.provider_name = Some("openai".into());
        app.session.account_label = Some("work".into());
        app.session.session_id = Some("session_exec-sandbox".into());
        assert_eq!(limits(app), None, "no VM quota on sandbox");
        app.session.session_id = Some("another-vm-chat".into());
        assert_eq!(limits(app), Some(vec![17]));
        app.session.account_usage_received = Some(Instant::now());
        assert_eq!(
            limits(app),
            None,
            "a new empty inventory revokes the old one"
        );
    });
}

fn local(id: &str, host: &str, context: Value) -> SyncedSession {
    serde_json::from_value(json!({"session_id":id, "source":"local", "host":host,
        "live":true, "context":context}))
    .unwrap()
}

#[gpui::test]
fn direct_computer_report_expires_and_never_follows_an_archived_route(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let mut session = local("chat", "", json!({
            "auth_method":"oauth", "account_masked_email":"a***z@example.test",
            "account_usage":[{"provider":"openai", "auth_method":"oauth", "email":"a***z@example.test",
                "windows":[{"label":"5h", "left_pct":0}]}]
        }));
        app.open_local_chat(session.clone(), None, cx);
        let poll = |app: &mut MobileApp, s: &SyncedSession| {
            app.apply_local_poll(app.active_tab, Ok(SyncedTranscript { session:s.clone(), messages:vec![] }), None);
        };
        let left = |app: &MobileApp, now| app.composer_limits(&app.session, app.active_tab, now)
            .map(|report| report.windows[0].left_pct);
        let now = sidebar::now_ms();
        assert_eq!(left(app, now), None, "not yet observed live");
        poll(app, &session);
        assert_eq!(left(app, now), Some(0), "zero is a valid reported limit");
        assert_eq!(left(app, now + 46_000), None);
        session.context.as_mut().unwrap().auth_method = Some("api_key".into());
        poll(app, &session);
        assert_eq!(left(app, now), None);
        session.context.as_mut().unwrap().auth_method = Some("oauth".into());
        session.live = false;
        poll(app, &session);
        assert_eq!(left(app, now), None);
        assert!(app.local_chat_cloud_failover(&app.session));
    });
}

#[gpui::test]
fn live_limits_use_the_same_host_and_never_borrow_cloud_context_in_a_swipe(
    cx: &mut TestAppContext,
) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        cloud(&mut app.session);
        app.session.account_usage.clear();
        let chat = local(
            "chat",
            "laptop",
            json!({"auth_method":"oauth", "account_masked_email":"b***y@example.test"}),
        );
        let carrier = |host: &str, left: u8| {
            local(
                host,
                host,
                json!({"account_usage":[{
            "provider":"openai", "auth_method":"oauth", "email":"b***y@example.test",
            "windows":[{"label":"5h", "left_pct":left}]}]}),
            )
        };
        app.open_local_chat(chat.clone(), None, cx);
        app.session.phase = ConnectionPhase::Connected;
        let left = |app: &MobileApp, now| {
            app.composer_limits(&app.session, app.active_tab, now)
                .map(|report| report.windows[0].left_pct)
        };
        let now = sidebar::now_ms();
        app.synced
            .replace_sessions(vec![chat.clone(), carrier("other", 99)]);
        assert_eq!(left(app, now), None);
        let mut collision = carrier("laptop", 30);
        let rows = &mut collision.context.as_mut().unwrap().account_usage;
        rows.push(rows[0].clone());
        app.synced.replace_sessions(vec![chat.clone(), collision]);
        assert_eq!(left(app, now), None);
        app.synced
            .replace_sessions(vec![chat, carrier("laptop", 30), carrier("other", 99)]);
        assert_eq!(left(app, now), Some(30));
        assert_eq!(left(app, now + 46_000), None);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("usage-context").is_none());
    assert!(cx.debug_bounds("usage-limits").is_some());
    view.update(cx, |app, cx| {
        app.focus_tab(0, cx);
        assert!(app.swipe.feed(-105., 0., Instant::now()));
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("usage-context").is_some());
    assert!(cx.debug_bounds("usage-limits").is_none());
    assert!(cx.debug_bounds("preview-usage-context").is_none());
    assert!(cx.debug_bounds("preview-usage-limits").is_some());
}
