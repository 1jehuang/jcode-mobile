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
    assert_eq!(face.center(), target.center());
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
            output: String::new(), status: ToolStatus::Running,
        });
        assert_eq!(app.jump_status_text(), "Thinking");
        cx.notify();
    });
    assert_centered(&view, cx, 390.);
}
