//! Hit-tested jump-to-latest status and phone geometry, entirely offline.
use super::navigation_coverage::{draw, mount, tap};
use super::*;
use gpui::{point, Entity, TestAppContext, VisualTestContext};

fn scrolled_up(cx: &mut TestAppContext) -> (Entity<MobileApp>, &mut VisualTestContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.transcript = (1..=40).map(|id| TranscriptEntry {
            id,
            role: Role::Assistant,
            text: format!("History {id}\nA line to make this transcript scroll.\nMore history."),
            reasoning: String::new(),
            tool_calls: vec![],
            is_streaming: false,
            is_queued: false,
        }).collect();
        app.follow = false;
        cx.notify();
    });
    draw(cx);
    view.update(cx, |app, cx| {
        app.transcript_scroll.set_offset(point(px(0.), px(0.)));
        app.follow = false;
        cx.notify();
    });
    draw(cx);
    (view, cx)
}

fn assert_centered(view: &Entity<MobileApp>, cx: &mut VisualTestContext, width: f32) {
    draw(cx);
    let bounds = cx.debug_bounds("jump").expect("scrolled-up status pill");
    let transcript = view.read_with(cx, |app, _| app.transcript_scroll.bounds());
    assert!((f32::from(bounds.center().x - transcript.center().x)).abs() <= 1., "{bounds:?}, transcript {transcript:?}");
    assert!(bounds.size.height >= px(44.), "44pt minimum touch target: {bounds:?}");
    assert!(bounds.origin.x >= px(13.) && bounds.right() <= px(width - 13.), "inset pill: {bounds:?}");
    let face = cx.debug_bounds("jump-face").unwrap();
    assert_eq!(bounds.bottom(), transcript.bottom());
    assert_eq!(face.bottom(), transcript.bottom() - px(4.));
    assert!(bounds.bottom() <= cx.debug_bounds("chat-composer").unwrap().top());
}

#[gpui::test]
fn jump_status_idle_centered_and_tap_repins(cx: &mut TestAppContext) {
    let (view, cx) = scrolled_up(cx);
    view.read_with(cx, |app, _| assert_eq!(app.jump_status_text(), "Latest"));
    assert_centered(&view, cx, 390.);
    let settled = cx.debug_bounds("jump").unwrap();
    draw(cx);
    assert_eq!(cx.debug_bounds("jump"), Some(settled));
    tap(cx, "jump");
    draw(cx);
    draw(cx);
    view.read_with(cx, |app, _| {
        assert!(app.follow);
        assert!((app.transcript_scroll.max_offset().y + app.transcript_scroll.offset().y).abs() <= px(1.));
    });
    assert!(cx.debug_bounds("jump").is_none());
}

#[test]
fn latest_age_refreshes_only_at_label_changes_and_never_replaces_activity() {
    let mut session = SessionState::default();
    let end = 1_735_689_600_123;
    session.turn_finished_at_ms = Some(end);
    for (elapsed, label, next) in [
        (59_999, "59s", 60_000),
        (60_000, "1m", 120_000),
        (3_600_002, "1h", 7_200_000),
        (86_400_000, "1d", 172_800_000),
        (29 * 86_400_000, "4w", 30 * 86_400_000),
        (30 * 86_400_000, "1mo", 60 * 86_400_000),
    ] {
        assert_eq!(MobileApp::jump_status_at(&session, end + elapsed),
            (format!("Latest · {label} ago"), Some(end + next)));
    }
    assert_eq!(MobileApp::jump_status_at(&session, end - 1), ("Latest".into(), None));
    session.is_processing = true;
    assert_eq!(MobileApp::jump_status_at(&session, end), ("Working".into(), None));
    session.is_reasoning = true;
    assert_eq!(MobileApp::jump_status_at(&session, end), ("Thinking".into(), None));
}

#[gpui::test]
fn visible_latest_age_wakes_once_and_jump_cancels_the_next_wakeup(cx: &mut TestAppContext) {
    use std::{cell::Cell, rc::Rc};
    let (view, cx) = scrolled_up(cx);
    let show_age = |cx: &mut VisualTestContext, elapsed| {
        view.update(cx, |app, cx| {
            app.session.turn_finished_at_ms = Some(sidebar::now_ms() - elapsed);
            assert_eq!(app.jump_status_text(), "Latest · 2m ago");
            cx.notify();
        });
        assert_centered(&view, cx, 390.);
        draw(cx);
        cx.dispatcher.run_until_parked();
    };
    show_age(cx, 150_000);
    let wakes = Rc::new(Cell::new(0));
    let _observe = cx.update(|_, cx| {
        let wakes = wakes.clone();
        cx.observe(&view, move |_, _| wakes.set(wakes.get() + 1))
    });
    cx.executor().advance_clock(Duration::from_secs(15));
    assert_eq!(wakes.get(), 0);
    cx.executor().advance_clock(Duration::from_secs(16));
    assert_eq!(wakes.get(), 1, "one timer shared across draws");
    show_age(cx, 160_000);
    tap(cx, "jump");
    draw(cx);
    draw(cx);
    assert!(cx.debug_bounds("jump").is_none());
    wakes.set(0);
    cx.executor().advance_clock(Duration::from_secs(30));
    assert_eq!(wakes.get(), 0, "no refresh after repinning");
}

#[gpui::test]
fn working_pill_has_a_compact_face_and_full_tap_area(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., false, false);
    let (view, cx) = scrolled_up(cx);
    view.update(cx, |app, cx| {
        app.session.is_processing = true;
        app.session.transcript.last_mut().unwrap().text.clear();
        assert_eq!(app.jump_status_text(), "Working");
        cx.notify();
    });
    assert_centered(&view, cx, 390.);
    let target = cx.debug_bounds("jump").unwrap();
    let face = cx.debug_bounds("jump-face").unwrap();
    assert_eq!(face.size.height, px(26.));
    assert!(face.size.width <= px(90.));
    assert_eq!(face.center().x, target.center().x);
    cx.simulate_click(point(target.center().x, target.top() + px(3.)), gpui::Modifiers::default());
    draw(cx);
    view.read_with(cx, |app, _| assert!(app.follow));
}

#[gpui::test]
fn jump_status_running_tool_name_and_description(cx: &mut TestAppContext) {
    let (view, cx) = scrolled_up(cx);
    for (input, expected) in [
        (r#"{"command":"cargo test --lib"}"#.to_string(), "bash · cargo test --lib".to_string()),
        (r#"{"file_path":"src/app.rs"}"#.to_string(), "bash · src/app.rs".to_string()),
        (r#"{"command":"cargo test","intent":"Check the library"}"#.to_string(), "bash · Check the library".to_string()),
        (serde_json::json!({"command": "long path 世界 ".repeat(100)}).to_string(), String::new()),
    ] {
        view.update(cx, |app, cx| {
            app.session.is_processing = true;
            app.session.transcript.last_mut().unwrap().tool_calls = vec![jcode_mobile_core::ToolCall {
                id: "jump-fixture".into(), name: "bash".into(), input,
                preview_intent: None,
                output: String::new(), status: ToolStatus::Running,
            }];
            if !expected.is_empty() { assert_eq!(app.jump_status_text(), expected); }
            cx.notify();
        });
        for width in [320., 390., 844.] {
            cx.simulate_resize(gpui::size(px(width), px(844.)));
            view.update(cx, |app, cx| { app.device = Some((width, 844.)); cx.notify(); });
            assert_centered(&view, cx, width);
        }
    }
    // Completing a tool must remove its stale name on the next render.
    view.update(cx, |app, cx| {
        app.session.transcript.last_mut().unwrap().tool_calls[0].status = ToolStatus::Succeeded;
        assert_eq!(app.jump_status_text(), "Responding");
        app.session.is_processing = false;
        assert_eq!(app.jump_status_text(), "Latest");
        cx.notify();
    });
    draw(cx);
}

#[gpui::test]
fn jump_status_reasoning_takes_precedence(cx: &mut TestAppContext) {
    let (view, cx) = scrolled_up(cx);
    view.update(cx, |app, cx| {
        app.session.is_processing = true;
        app.session.is_reasoning = true;
        app.session.transcript.last_mut().unwrap().tool_calls.push(jcode_mobile_core::ToolCall {
            id: "reasoning-tool".into(), name: "read".into(), input: r#"{"path":"src/app.rs"}"#.into(),
            preview_intent: None,
            output: String::new(), status: ToolStatus::Running,
        });
        assert_eq!(app.jump_status_text(), "Thinking");
        cx.notify();
    });
    assert_centered(&view, cx, 390.);
}
