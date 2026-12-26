//! Local connection presentation branches and bounded phone layout.
//! Service results are fixtures, not actual socket/provisioning acceptance.
use super::navigation_coverage::{draw, mount};
use super::*;
use gpui::TestAppContext;

#[gpui::test]
fn every_connection_phase_has_explicit_status_and_bounded_phone_presentation(
    cx: &mut TestAppContext,
) {
    let (view, cx) = mount(cx);
    for (width, height) in [(320., 568.), (390., 844.), (844., 390.)] {
        cx.simulate_resize(gpui::size(px(width), px(height)));
        for (phase, expected) in [
            (
                ConnectionPhase::Disconnected,
                Some("Cloud disconnected".to_string()),
            ),
            (
                ConnectionPhase::Connecting,
                Some("Connecting to Jcode Cloud…".to_string()),
            ),
            (
                ConnectionPhase::Provisioning {
                    message: "Preparing fixture machine 世界".into(),
                },
                Some("Preparing fixture machine 世界".into()),
            ),
            (
                ConnectionPhase::Provisioning {
                    message: "Long provisioning status 世界 ".repeat(20),
                },
                Some("Long provisioning status 世界 ".repeat(20)),
            ),
            (
                ConnectionPhase::Reconnecting { attempt: 123 },
                Some("Reconnecting to Cloud (123)".into()),
            ),
            (ConnectionPhase::Connected, None),
            (
                ConnectionPhase::Failed {
                    reason: "Synthetic failure".into(),
                },
                None,
            ),
        ] {
            view.update(cx, |app, cx| {
                app.device = Some((width, height));
                app.session.phase = phase;
                app.session.transcript.clear();
                app.session.is_processing = false;
                app.session.error_banner = None;
                assert_eq!(app.connection_status_text(), expected);
                cx.notify();
            });
            draw(cx);
            let bounds = cx.debug_bounds("connection-status");
            if expected.is_some() {
                let bounds = bounds.expect("connecting/provisioning status must be rendered");
                assert!(
                    bounds.origin.x >= px(0.) && bounds.right() <= px(width),
                    "status exceeds phone width {width}: {bounds:?}"
                );
                assert!(
                    bounds.size.height > px(0.) && bounds.size.height < px(height),
                    "status consumes whole phone {width}x{height}: {bounds:?}"
                );
            } else {
                assert!(
                    bounds.is_none(),
                    "ready/error state must not retain stale connecting row"
                );
            }
        }
    }
}

#[gpui::test]
fn local_settings_clear_cannot_erase_a_computer_transcript(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let local = serde_json::from_value(serde_json::json!({
            "session_id":"settings-local", "source":"local", "live":true,
            "host":"test-laptop", "title":"Computer transcript"
        }))
        .unwrap();
        app.open_local_chat(local, None, cx);
        app.session.transcript.push(TranscriptEntry {
            id: 1,
            role: Role::User,
            text: "Keep computer history".into(),
            reasoning: String::new(),
            tool_calls: vec![],
            is_streaming: false,
            is_queued: false,
        });
        app.screen = Screen::Settings;
        cx.notify();
    });
    super::account_coverage::settle_settings_fixture(&view, cx);
    assert!(cx.debug_bounds("clear").is_none());
    view.update(cx, |app, cx| {
        app.screen = Screen::Chat;
        app.session.phase = ConnectionPhase::Connected;
        app.tab_menu = Some(app.active_tab);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("tm-map").is_some());
    assert!(cx.debug_bounds("tm-clear").is_none());
    view.read_with(cx, |app, _| {
        assert_eq!(app.local_chat_host(), Some("test-laptop"));
        assert_eq!(
            app.session.transcript.len(),
            1,
            "unsupported local clear must never erase the transcript optimistically"
        );
        assert_eq!(app.session.transcript[0].text, "Keep computer history");
        assert!(app.is_local_chat());
    });
}

#[gpui::test]
fn settings_actions_stay_inside_narrow_phone_width(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    for width in [320., 390.] {
        cx.simulate_resize(gpui::size(px(width), px(844.)));
        view.update(cx, |app, cx| {
            app.device = Some((width, 844.));
            app.screen = Screen::Settings;
            app.settings_section = None;
            app.account.as_mut().unwrap().email = None;
            app.feel.g.edge_x = 0.;
            cx.notify();
        });
        draw(cx);
        // The first draw observes the screen change and starts the push.
        // Settle that seeded presentation only after recognition, as other
        // Settings fixtures do, before making static containment assertions.
        view.update(cx, |app, cx| {
            app.feel.g.edge_x = 0.;
            cx.notify();
        });
        draw(cx);
        for selector in ["settings-account", "settings-devices", "settings-cloud", "gesture-guide"] {
            let bounds = cx.debug_bounds(selector).unwrap();
            assert!(bounds.left() >= px(0.) && bounds.right() <= px(width));
            assert!(bounds.size.height >= px(44.) && bounds.bottom() <= px(568.));
        }
        super::account_coverage::tap(cx, "settings-account");
        for selector in ["link-account", "sign-out", "delete-account"] {
            let bounds = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("missing {selector}"));
            assert!(
                bounds.left() >= px(0.) && bounds.right() <= px(width),
                "{selector} overflows phone {width}: {bounds:?}"
            );
        }
    }
}

#[gpui::test]
fn rate_limit_renders_account_router_only_for_the_failed_turn(cx: &mut TestAppContext) {
    use serde_json::json;
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let s = &mut app.session;
        s.session_id = Some("router".into());
        let event = |value| ConnectionOutput::Event(serde_json::from_value(value).unwrap());
        s.apply(event(json!({"ev":"error","code":"internal","message":"429 Too Many Requests"})));
        assert!(s.account_usage_wanted);
        s.apply(event(json!({"ev":"runtime_command_result","command":"usage","session_id":"router","message":"", "data":{"anthropic":[{"label":"solo","email":"private@example.test","seven_day_ratio":1.0}]}})));
        assert_eq!(s.account_usage[0].name, "p***@example.test");
        assert_eq!(s.account_usage[0].windows[0].left_pct, 0);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("account-router").is_some());
    view.update(cx, |app, cx| {
        app.session.apply_intent(LocalIntent::DismissError);
        app.session.error_banner = Some("Connection reset".into());
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("account-router").is_none());
}
