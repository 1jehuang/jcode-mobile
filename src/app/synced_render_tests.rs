//! Drawn regression fixtures for synced transcripts, not just reducer assertions.
use super::*;
use gpui::{TestAppContext, point, size};
use jcode_mobile_core::SessionImage;
use jcode_mobile_core::mobile_sync::{SyncedSession, SyncedTranscript};

fn snapshot() -> SyncedTranscript {
    let session: SyncedSession = serde_json::from_value(serde_json::json!({
        "session_id": "render-local", "source": "local", "live": true,
        "busy": false, "title": "Synced rendering regression"
    }))
    .unwrap();
    let messages = (0..90).map(|seq| {
        let (role, text) = match seq % 4 {
            0 => ("user", format!("Question {seq}: {}", "A long prompt with Unicode 界🦀 and a file path /workspace/project/src/session.rs. ".repeat(3))),
            1 => ("assistant", format!("## Reply {seq}\n\nA paragraph with **bold** and `inline_code`.\n\n- A wrapped item with enough words to fill a narrow phone screen\n- Another item\n\n```rust\n{}\n```", "let long_identifier = \"a_very_long_unbroken_string_that_must_not_expand_the_phone_viewport\";")),
            2 => ("tool", format!("Tool output {seq}\n{}\n{}", "output line with spaces\n".repeat(8), "x".repeat(160))),
            _ => ("system", format!("System notification {seq}: {}", "A notification with a few wrapped words. ".repeat(4))),
        };
        serde_json::json!({"seq":seq,"role":role,"text":text})
    }).collect::<Vec<_>>();
    SyncedTranscript {
        session,
        messages: serde_json::from_value(serde_json::Value::Array(messages)).unwrap(),
    }
}

#[gpui::test]
fn synced_code_scroll_does_not_leak_between_tabs_with_matching_entry_ids(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::draw;
    use gpui::{Modifiers, ScrollDelta, ScrollWheelEvent, TouchPhase};
    cx.update(init);
    let (view, cx) = cx.add_window_view(lifecycle_coverage::fixture_app);
    let history = |id: &str| {
        let mut history = snapshot();
        history.session.session_id = id.into();
        history.messages = serde_json::from_value(serde_json::json!([
            {"seq":0,"role":"assistant","text":format!("```\n{}\n```", "long_code_identifier_".repeat(50))}
        ])).unwrap();
        history
    };
    view.update(cx, |app, cx| {
        let history = history("first-code-tab");
        app.open_local_chat(history.session.clone(), None, cx);
        app.apply_local_poll(app.active_tab, Ok(history), None);
        cx.notify();
    });
    cx.simulate_resize(size(px(320.), px(844.)));
    draw(cx);
    let pane = cx.debug_bounds("markdown-code-0").unwrap();
    let start = cx.debug_bounds("markdown-code-content-0").unwrap().left();
    cx.simulate_event(ScrollWheelEvent {
        position: pane.center(),
        delta: ScrollDelta::Pixels(point(px(-200.), px(0.))),
        touch_phase: TouchPhase::Moved,
        modifiers: Modifiers::default(),
    });
    draw(cx);
    view.read_with(cx, |app, _| assert!(!app.swipe.active,
        "horizontal code reading must not also engage session paging"));
    assert!(cx.debug_bounds("markdown-code-content-0").unwrap().left() < start - px(100.),
        "the real code pane must have scrolled before testing tab isolation");
    view.update(cx, |app, cx| {
        let history = history("second-code-tab");
        app.open_local_chat(history.session.clone(), None, cx);
        app.apply_local_poll(app.active_tab, Ok(history), None);
        cx.notify();
    });
    draw(cx);
    let other = cx.debug_bounds("markdown-code-content-0").unwrap().left();
    assert_eq!(other, start, "same-sequence code in a different tab must begin at its own left edge");
}

#[gpui::test]
fn synced_mermaid_touch_stays_with_the_visible_tab_and_yields_scroll_at_fit(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::{draw, tap, touch_at};
    use gpui::{TouchPhase::{Cancelled, Ended, Moved, Started}, VisualTestContext};
    let _settings = crate::system::settings_fixture(1., true, false);
    cx.update(init);
    let (view, cx) = cx.add_window_view(lifecycle_coverage::fixture_app);
    cx.simulate_resize(size(px(390.), px(844.)));
    cx.update(|window, _| window.set_emulate_touch_from_mouse(true));
    let open = |cx: &mut VisualTestContext, id: &str| {
        let mut history = snapshot();
        history.session.session_id = id.into();
        history.messages = serde_json::from_value(serde_json::json!([
            {"seq":0,"role":"assistant","text":"Earlier line\n".repeat(80)},
            {"seq":1,"role":"assistant","text":"~~~mermaid\ngraph LR; A-->B-->C\n~~~"}
        ])).unwrap();
        view.update(cx, |app, cx| {
            app.open_local_chat(history.session.clone(), None, cx);
            app.apply_local_poll(app.active_tab, Ok(history), None);
            cx.notify();
        });
        draw(cx);
        cx.run_until_parked();
        draw(cx);
    };
    open(cx, "first-graph");
    let fit = cx.debug_bounds("mermaid-0-node-1").expect("native label");
    let frame = cx.debug_bounds("mermaid-figure-0").unwrap();
    let scroll = view.read_with(cx, |app, _| app.transcript_scroll.clone());
    let before = scroll.offset();
    tap(cx, "mermaid-0-node-1");
    tap(cx, "mermaid-0-copy");
    cx.update(|_, cx| assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("B")));
    let at = frame.center();
    let d = point(px(24.), px(0.));
    touch_at(cx, 51, Started, at - d);
    touch_at(cx, 52, Started, at + d);
    touch_at(cx, 51, Moved, at - d * 2.);
    touch_at(cx, 52, Moved, at + d * 2.);
    touch_at(cx, 52, Ended, at + d * 2.);
    touch_at(cx, 51, Ended, at - d * 2.);
    let zoomed = cx.debug_bounds("mermaid-0-node-1").unwrap();
    assert!(zoomed.size.width > fit.size.width * 1.9);
    touch_at(cx, 53, Started, at);
    touch_at(cx, 53, Moved, at + point(px(48.), px(0.)));
    touch_at(cx, 53, Cancelled, at);
    assert!(cx.debug_bounds("mermaid-0-node-1").unwrap().left() > zoomed.left());
    assert_eq!(cx.debug_bounds("mermaid-figure-0"), Some(frame));
    assert_eq!(scroll.offset(), before);
    view.read_with(cx, |app, _| {
        assert!(!app.swipe.active && !app.drawer_open && !app.map.visible());
        assert!(app.attach.pending.is_empty());
    });
    open(cx, "second-graph");
    assert_eq!(cx.debug_bounds("mermaid-0-node-1").unwrap().size, fit.size);
    assert!(cx.debug_bounds("mermaid-0-copy").is_none());
    let scroll = view.read_with(cx, |app, _| app.transcript_scroll.clone());
    let before = scroll.offset();
    let at = cx.debug_bounds("mermaid-figure-0").unwrap().center();
    touch_at(cx, 54, Started, at);
    touch_at(cx, 54, Moved, at + point(px(0.), px(70.)));
    touch_at(cx, 54, Cancelled, at);
    assert!(scroll.offset().y > before.y, "a fitted chart must let the transcript scroll");
}

#[gpui::test]
fn synced_mermaid_refits_the_reader_when_the_keyboard_opens_and_closes(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::{draw, tap};
    use gpui::VisualTestContext;

    let _settings = crate::system::settings_fixture(1., true, false);
    cx.update(init);
    let (view, cx) = cx.add_window_view(lifecycle_coverage::fixture_app);
    cx.simulate_resize(size(px(390.), px(844.)));
    cx.update(|window, _| window.set_emulate_touch_from_mouse(true));
    let source = include_str!("../markdown/mermaid/release.mmd");
    let mut history = snapshot();
    history.messages = serde_json::from_value(serde_json::json!([
        {"seq":0,"role":"assistant","text":"Earlier line\n".repeat(80)},
        {"seq":1,"role":"assistant","text":format!("~~~mermaid\n{source}~~~")}
    ]))
    .unwrap();
    view.update(cx, |app, cx| {
        app.open_local_chat(history.session.clone(), None, cx);
        app.apply_local_poll(app.active_tab, Ok(history), None);
        cx.notify();
    });

    let fitted = |cx: &mut VisualTestContext| {
        draw(cx);
        cx.run_until_parked();
        draw(cx);
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        draw(cx);
        let reader = view.read_with(cx, |app, _| app.transcript_scroll.bounds());
        let plot = cx.debug_bounds("mermaid-figure-0").expect("native plot");
        // The plot selector omits the toolbar. Zoom spans its full height.
        let zoom = cx.debug_bounds("mermaid-0-zoom").expect("zoom button");
        assert!(!zoom.is_empty());
        let figure = plot.union(&zoom);
        assert!(
            figure.left() >= reader.left()
                && figure.right() <= reader.right()
                && figure.top() >= reader.top()
                && figure.bottom() <= reader.bottom()
                && figure.size.height <= reader.size.height * 0.87 + px(2.),
            "fitted plot and toolbar {figure:?} in reader {reader:?}"
        );
        let nodes = [
            "mermaid-0-node-0", "mermaid-0-node-1", "mermaid-0-node-2", "mermaid-0-node-3",
            "mermaid-0-node-4", "mermaid-0-node-5", "mermaid-0-node-6", "mermaid-0-node-7",
        ]
        .map(|selector| {
            let node = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("missing {selector}"));
            assert!(!node.is_empty(), "empty target {selector}");
            node
        });
        let graph = nodes.into_iter().reduce(|a, b| a.union(&b)).unwrap();
        assert_eq!(graph.intersect(&plot), graph, "nodes clipped by {plot:?}");
        (reader.size, plot.size.height, graph.size.height)
    };

    // Keep the window and synced chat mounted. Only the reader loses height.
    let (reader, plot, graph) = fitted(cx);
    let composer = view.read_with(cx, |app, _| app.composer.clone());
    cx.update(|window, cx| window.focus(&composer.focus_handle(cx), cx));
    let (reduced, short_plot, short_graph) = fitted(cx);
    assert!(cx.debug_bounds("sim-keyboard").is_some());
    assert_eq!(reduced.width, reader.width);
    assert!(reduced.height + px(150.) < reader.height);
    assert!(short_plot < plot, "plot did not shrink: {plot:?} to {short_plot:?}");
    assert!(short_graph < graph, "nodes did not refit: {graph:?} to {short_graph:?}");
    cx.update(|window, cx| window.blur(cx));
    assert_eq!(fitted(cx), (reader, plot, graph), "restore the original fit");

    tap(cx, "mermaid-0-node-3");
    tap(cx, "mermaid-0-copy");
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some("Tests pass?"));
}

#[gpui::test]
fn synced_structured_tool_tap_keeps_follow_and_shows_token_count(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::{draw, tap};
    cx.update(init);
    let (view, cx) = cx.add_window_view(lifecycle_coverage::fixture_app);
    let mut history = snapshot();
    history.messages = serde_json::from_value(serde_json::json!([
        {"seq":0,"role":"user","text":"Inspect output"},
        {"seq":1,"role":"assistant","text":"","display_text":"",
         "tool_calls":[{"id":"reader-tool","name":"Read","input":{"path":"result.txt"}}]},
        {"seq":2,"role":"tool","text":"","display_text":"",
         "tool_results":[{"tool_use_id":"reader-tool","content":"Result line that wraps at narrow widths.\n".repeat(100)}]},
        {"seq":3,"role":"assistant","text":"Finished."}
    ])).unwrap();
    view.update(cx, |app, cx| {
        app.open_local_chat(history.session.clone(), None, cx);
        app.apply_local_poll(app.active_tab, Ok(history), None);
        cx.notify();
    });
    cx.simulate_resize(size(px(320.), px(844.)));
    cx.update(|window, _| window.set_emulate_touch_from_mouse(true));
    draw(cx);
    view.read_with(cx, |app, _| assert!(app.follow));
    tap(cx, "tool-reader-tool");
    draw(cx);
    let card = cx.debug_bounds("tool-reader-tool").unwrap();
    assert_eq!(cx.debug_bounds("tool-tokens-reader-tool").unwrap().right(), card.right());
    view.read_with(cx, |app, _| {
        assert!(app.follow, "a tool tap must not enter reader mode");
        assert!(app.expanded_notices.is_empty());
        assert!(card.size.height <= transcript_layout::tool_header_height() + px(1.));
    });
}

#[gpui::test]
fn synced_web_search_shows_the_real_query_or_stated_intent_beside_tokens(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::draw;
    cx.update(init);
    let (view, cx) = cx.add_window_view(lifecycle_coverage::fixture_app);
    let mut history = snapshot();
    history.messages = serde_json::from_value(serde_json::json!([
        {"seq":1,"role":"assistant","text":"", "tool_calls":[
            {"id":"search1","name":"web_search","input":{"query":""}},
            {"id":"search2","name":"websearch","input":{"query":"rust","intent":"Check release dates"}}
        ]},
        {"seq":2,"role":"tool","text":"", "tool_results":[
            {"tool_use_id":"search1","content":"Searched: rust 1.99\n\nSome result"},
            {"tool_use_id":"search2","content":"Searched: rust"}
        ]}
    ])).unwrap();
    view.update(cx, |app, cx| {
        app.device = Some((320., 740.));
        app.open_local_chat(history.session.clone(), None, cx);
        app.apply_local_poll(app.active_tab, Ok(history), None);
        let calls = &app.session.transcript[0].tool_calls;
        assert_eq!(crate::tool_summary::call_headline(&calls[0]).as_deref(), Some("rust 1.99"));
        assert_eq!(crate::tool_summary::call_headline(&calls[1]).as_deref(), Some("Check release dates"));
        cx.notify();
    });
    cx.simulate_resize(size(px(320.), px(740.)));
    draw(cx);
    for (detail, tokens) in [("tool-headline-search1", "tool-tokens-search1"), ("tool-headline-search2", "tool-tokens-search2")] {
        let headline = cx.debug_bounds(detail).unwrap();
        let badge = cx.debug_bounds(tokens).unwrap();
        assert!(headline.size.width > px(80.) && headline.right() < badge.left());
    }
}

#[gpui::test]
fn synced_late_failure_updates_badge_without_changing_tool_geometry(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::{draw, tap};
    cx.update(init);
    let (view, cx) = cx.add_window_view(lifecycle_coverage::fixture_app);
    let history = |failed: bool| {
        let mut history = snapshot();
        let mut messages = vec![serde_json::json!({
            "seq":7,"role":"assistant","text":"legacy summary","display_text":"Inspecting",
            "tool_calls":[{"id":"poll-card","name":"Read","input":{"path":"src/main.rs"}}]
        })];
        if failed {
            messages.push(serde_json::json!({
                "seq":9,"role":"tool","text":"legacy failure","display_text":"",
                "tool_results":[{"tool_use_id":"poll-card","content":"permission denied\n".repeat(12),"is_error":true}]
            }));
        }
        history.messages = serde_json::from_value(serde_json::Value::Array(messages)).unwrap();
        history
    };
    view.update(cx, |app, cx| {
        let initial = history(false);
        app.open_local_chat(initial.session.clone(), None, cx);
        app.apply_local_poll(app.active_tab, Ok(initial), None);
        cx.notify();
    });
    cx.simulate_resize(size(px(320.), px(844.)));
    cx.update(|window, _| window.set_emulate_touch_from_mouse(true));
    draw(cx);
    tap(cx, "tool-poll-card");
    draw(cx);
    let before = cx.debug_bounds("tool-poll-card").unwrap();
    assert!(cx.debug_bounds("tool-tokens-poll-card").is_none());
    let (id, key) = view.read_with(cx, |app, _| {
        let entry = &app.session.transcript[1];
        (entry.id, transcript_layout::key(app.active_tab, entry, 1, &app.expanded_notices, app.content_width()))
    });
    view.update(cx, |app, cx| {
        app.apply_local_poll(app.active_tab, Ok(history(true)), None);
        let entry = &app.session.transcript[1];
        assert_eq!(entry.id, id, "late results must keep the mixed-message tool phase identity");
        assert!(app.expanded_notices.is_empty());
        assert_eq!(key, transcript_layout::key(app.active_tab, entry, 1, &app.expanded_notices, app.content_width()));
        assert_eq!(entry.tool_calls[0].status, ToolStatus::Failed("permission denied\n".repeat(12)));
        assert_eq!(app.session.transcript.len(), 2, "result must update its card, not append legacy prose");
        cx.notify();
    });
    draw(cx);
    let after = cx.debug_bounds("tool-poll-card").unwrap();
    assert_eq!(after.size, before.size);
    assert_eq!(cx.debug_bounds("tool-tokens-poll-card").unwrap().right(), after.right());
    let viewport = view.read_with(cx, |app, _| app.transcript_scroll.bounds());
    assert!(after.left() >= viewport.left() && after.right() <= viewport.right());
    tap(cx, "tool-poll-card");
    draw(cx);
    assert_eq!(cx.debug_bounds("tool-poll-card").unwrap().size, before.size);
}

#[gpui::test]
fn synced_tool_result_image_renders_on_grouped_card_and_survives_identical_poll(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::draw;
    cx.update(init);
    let (view, cx) = cx.add_window_view(lifecycle_coverage::fixture_app);
    let pixels = image::RgbaImage::from_pixel(16, 8, image::Rgba([255, 0, 0, 255]));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(pixels).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    let photo = SessionImage::new("image/png", bytes.into_inner());
    let (media_type, data) = photo.wire();
    let mut history = snapshot();
    history.messages = serde_json::from_value(serde_json::json!([
        {"seq":4,"role":"assistant","text":"legacy","display_text":"Drawing",
         "tool_calls":[{"id":"image-card","name":"image","input":null}]},
        {"seq":8,"role":"tool","text":"legacy result","display_text":"",
         "tool_results":[{"tool_use_id":"image-card","content":"generated"}],
         "images":[{"media_type":media_type,"data":data}]}
    ])).unwrap();
    let selector = Box::leak(format!("assistant-image-{}", photo.id).into_boxed_str());
    for poll in 0..2 {
        view.update(cx, |app, cx| {
            if poll == 0 { app.open_local_chat(history.session.clone(), None, cx); }
            app.apply_local_poll(app.active_tab, Ok(history.clone()), None);
            assert_eq!(app.session.transcript.len(), 2);
            let card = &app.session.transcript[1];
            assert_eq!(card.tool_calls[0].status, ToolStatus::Succeeded);
            assert_eq!(app.session.images_for(card.id), &[photo.clone()]);
            assert!(app.session.images_for(8).is_empty(), "result sequence is not a standalone image row");
            cx.notify();
        });
        cx.simulate_resize(size(px(390.), px(844.)));
        draw(cx);
        assert!(cx.debug_bounds("tool-image-card").is_some());
        cx.run_until_parked();
        draw(cx);
        let bounds = cx.debug_bounds(selector).expect("grouped result must render inline media");
        let viewport = view.read_with(cx, |app, _| app.transcript_scroll.bounds());
        assert!(bounds.size.width >= viewport.size.width - px(44.));
        assert!((bounds.size.height - bounds.size.width / 2.).abs() <= px(1.), "{bounds:?}");
        assert!(bounds.left() >= viewport.left() && bounds.right() <= viewport.right());
        assert!(cx.debug_bounds("synced-output-8").is_none());
    }
}

#[gpui::test]
fn archived_structured_sync_uses_cloud_tool_cards_at_phone_widths(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::tap;
    cx.update(init);
    let (view, cx) = cx.add_window_view(lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        let mut history = snapshot();
        history.messages = serde_json::from_value(serde_json::json!([
            {"seq":0,"role":"user","text":"Inspect the file"},
            {"seq":1,"role":"assistant","text":"Checking\n\n🔧 Read: path",
             "display_text":"Checking", "tool_calls":[
                 {"id":"synced-card","name":"Read_with_an_extremely_long_tool_name",
                  "input":{"file_path":"/workspace/long/".to_owned() + &"界🦀path".repeat(90)}}]},
            {"seq":2,"role":"tool","text":"legacy output", "display_text":"",
             "tool_results":[{"tool_use_id":"synced-card","content":"output line\n".repeat(15)}]},
            {"seq":3,"role":"assistant","text":"**Done**"}
        ])).unwrap();
        history.session.live = false;
        app.open_local_chat(history.session.clone(), None, cx);
        app.apply_local_poll(app.active_tab, Ok(history), None);
        assert!(app.local_chat_cloud_failover(&app.session), "archived structured history can fail over to cloud");
        assert_eq!(app.session.transcript.len(), 4);
        assert_eq!(app.session.transcript[2].tool_calls[0].name, "Read_with_an_extremely_long_tool_name");
        assert!(app.session.transcript.iter().all(|e| e.role != Role::System));
        cx.notify();
    });
    for width in [320., 390., 430.] {
        view.update(cx, |app, cx| { app.device = Some((width, 844.)); cx.notify(); });
        cx.simulate_resize(size(px(width), px(844.)));
        cx.update(|window, cx| { window.set_emulate_touch_from_mouse(true); window.draw(cx).clear(cx); });
        let collapsed = cx.debug_bounds("tool-synced-card").expect("shared cloud tool control");
        let viewport = view.read_with(cx, |app, _| app.transcript_scroll.bounds());
        assert!(collapsed.left() >= viewport.left() && collapsed.right() <= viewport.right(),
            "tool card overflows {width}px phone: {collapsed:?} in {viewport:?}");
        assert!(cx.debug_bounds("tool-legacy-result-2").is_none(), "structured result must not render legacy System prose");
        tap(cx, "tool-synced-card");
        cx.update(|window, cx| { window.draw(cx).clear(cx); });
        assert_eq!(cx.debug_bounds("tool-tokens-synced-card").unwrap().right(), collapsed.right());
        assert_eq!(cx.debug_bounds("tool-synced-card"), Some(collapsed));
        tap(cx, "tool-synced-card");
        cx.update(|window, cx| { window.draw(cx).clear(cx); });
        assert_eq!(cx.debug_bounds("tool-synced-card").unwrap().size.height, collapsed.size.height);
    }
}

#[gpui::test]
fn newly_opened_synced_chat_follows_tail_without_changing_previous_reader(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        let previous = app.active_tab;
        app.follow = false;
        let history = snapshot();
        app.open_local_chat(history.session.clone(), None, cx);
        let local = app.active_tab;
        assert!(
            app.follow,
            "new synced chat must follow its latest messages, not inherit reader mode"
        );
        assert!(
            !app.parked
                .iter()
                .find(|tab| tab.id == previous)
                .unwrap()
                .follow
        );
        app.apply_local_poll(local, Ok(history), None);
        app.focus_tab(previous, cx);
        assert!(
            !app.follow,
            "previous tab keeps its reading position policy"
        );
        app.focus_tab(local, cx);
        assert!(app.follow);
        cx.notify();
    });
    cx.simulate_resize(size(px(390.), px(844.)));
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    view.read_with(cx, |app, _| {
        assert_eq!(
            -app.transcript_scroll.offset().y,
            app.transcript_scroll.max_offset().y
        )
    });
    assert!(cx.debug_bounds("entry-89").is_some());
}

#[gpui::test]
fn synced_history_tail_and_reader_geometry_stay_stable_across_polls(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        let snapshot = snapshot();
        app.open_local_chat(snapshot.session.clone(), None, cx);
        app.apply_local_poll(app.active_tab, Ok(snapshot), None);
        cx.notify();
    });
    for width in [320., 390., 430.] {
        view.update(cx, |app, cx| {
            app.device = Some((width, 844.));
            app.follow = true;
            cx.notify();
        });
        cx.simulate_resize(size(px(width), px(844.)));
        for _ in 0..3 {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
        }
        view.read_with(cx, |app, _| {
            assert_eq!(
                -app.transcript_scroll.offset().y,
                app.transcript_scroll.max_offset().y
            );
            assert!(app.transcript_scroll.max_offset().y > px(844.));
        });
        let tail = cx
            .debug_bounds("entry-89")
            .expect("synced tail must be materialized");
        let viewport = view.read_with(cx, |app, _| app.transcript_scroll.bounds());
        assert!(tail.bottom() <= viewport.bottom() + px(1.));
        assert!(
            tail.left() >= viewport.left() && tail.right() <= viewport.right(),
            "row overflow at {width}: {tail:?} in {viewport:?}"
        );
        view.update(cx, |app, cx| {
            app.stream_motion.release(&app.transcript_scroll);
            app.follow = false;
            app.transcript_scroll.set_offset(point(px(0.), px(-400.)));
            cx.notify();
        });
        for _ in 0..2 {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
        }
        let before = view.read_with(cx, |app, _| app.transcript_scroll.offset());
        view.update(cx, |app, cx| {
            app.apply_local_poll(app.active_tab, Ok(snapshot()), None);
            cx.notify();
        });
        for _ in 0..2 {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
        }
        view.read_with(cx, |app, _| {
            assert_eq!(
                app.transcript_scroll.offset(),
                before,
                "an unchanged sync poll must not jump the reader at {width}"
            )
        });
        let rows = [
            "entry-0", "entry-1", "entry-2", "entry-3", "entry-4", "entry-5", "entry-6", "entry-7",
        ]
        .into_iter()
        .filter_map(|selector| cx.debug_bounds(selector))
        .collect::<Vec<_>>();
        assert!(!rows.is_empty());
        for pair in rows.windows(2) {
            assert!(
                pair[0].bottom() <= pair[1].top(),
                "synced rows overlap at {width}: {pair:?}"
            );
        }
    }
}

#[gpui::test]
fn synced_legacy_output_uses_the_shared_tool_card_and_height_cache(
    cx: &mut TestAppContext,
) {
    use crate::app::navigation_coverage::tap;
    cx.update(init);
    let (view, cx) = cx.add_window_view(lifecycle_coverage::fixture_app);
    view.update(cx, |app, cx| {
        let mut history = snapshot();
        history.messages = serde_json::from_value(serde_json::json!([
            {"seq":0,"role":"user","text":"Inspect this file"},
            {"seq":2,"role":"tool","text":"result line with Unicode 界🦀\n".repeat(300)},
            {"seq":3,"role":"assistant","text":"The useful final answer remains visible."}
        ]))
        .unwrap();
        app.open_local_chat(history.session.clone(), None, cx);
        app.apply_local_poll(app.active_tab, Ok(history), None);
        cx.notify();
    });
    cx.simulate_resize(size(px(390.), px(844.)));
    cx.update(|window, cx| {
        window.set_emulate_touch_from_mouse(true);
        window.draw(cx).clear(cx);
    });
    let collapsed = cx
        .debug_bounds("tool-legacy-result-2")
        .expect("legacy result row");
    assert!(collapsed.size.height > px(0.));
    assert!(cx.debug_bounds("synced-output-body-2").is_none());
    let (original_key, raw) = view.read_with(cx, |app, _| {
        let entry = &app.session.transcript[1];
        (
            transcript_layout::key(
                app.active_tab,
                entry,
                1,
                &app.expanded_notices,
                app.content_width(),
            ),
            entry.text.clone(),
        )
    });
    tap(cx, "tool-tokens-legacy-result-2");
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    assert!(cx.debug_bounds("synced-output-body-2").is_none(), "there is no synced-specific output renderer");
    assert_eq!(cx.debug_bounds("tool-legacy-result-2"), Some(collapsed));
    view.read_with(cx, |app, _| {
        assert!(app.follow, "legacy tool taps must not change follow");
        let entry = &app.session.transcript[1];
        assert_eq!(entry.tool_calls[0].status, ToolStatus::Unknown);
        assert_eq!(entry.tool_calls[0].output, "result line with Unicode 界🦀\n".repeat(300));
        assert_eq!(
            entry.text, raw,
            "display bounding must not mutate synced content"
        );
        let after_tap = transcript_layout::key(
            app.active_tab,
            entry,
            1,
            &app.expanded_notices,
            app.content_width(),
        );
        assert_eq!(original_key, after_tap, "badge taps must preserve geometry");
    });
    view.update(cx, |app, cx| {
        app.follow = false;
        app.stream_motion.release(&app.transcript_scroll);
        app.transcript_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    });
    tap(cx, "tool-tokens-legacy-result-2");
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    assert!(cx.debug_bounds("synced-output-body-2").is_none());
    assert_eq!(
        cx.debug_bounds("tool-legacy-result-2").unwrap().size.height,
        collapsed.size.height
    );
    view.read_with(cx, |app, _| assert_eq!(app.session.transcript[1].text, raw));
}

#[gpui::test]
fn wide_table_gestures_and_link_taps_stay_in_their_own_transcript(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount};
    use gpui::{Modifiers, ScrollDelta, ScrollWheelEvent, TouchPhase};
    let (view, cx) = mount(cx);
    let text = "[**Read the trail guide**](https://example.org/trail)\n\n\
        | Trail name | Distance | Elevation | Directions | Further information |\n\
        | --- | ---: | ---: | --- | --- |\n\
        | North shore | 14.6 km | 860 m | Hike along the ridge | [Map](https://example.org/map) |";
    view.update(cx, |app, cx| {
        app.session.apply_synced_messages(serde_json::from_value(serde_json::json!([
            {"seq": 1, "role":"assistant", "text":text}
        ])).unwrap());
        cx.notify();
    });
    draw(cx);
    let first = cx.debug_bounds("entry-1").unwrap();
    let tap_at = |cx: &mut gpui::VisualTestContext, x: f32| {
        let pos = point(first.left() + px(x), first.top() + px(15.));
        for phase in [TouchPhase::Started, TouchPhase::Ended] {
            navigation_coverage::touch_at(cx, 40, phase, pos);
        }
    };
    tap_at(cx, 274.);
    assert!(cx.cx.opened_url().is_none(), "tapping outside a label is inert");
    tap_at(cx, 26.);
    assert_eq!(cx.cx.opened_url().as_deref(), Some("https://example.org/trail"));
    for (width, scale) in [(320., 1.), (390., 1.6), (430., 2.), (320., 3.1)] {
        let _settings = crate::system::settings_fixture(scale, false, false);
        view.update(cx, |app, cx| {
            app.device = Some((width, 1000.));
            cx.notify();
        });
        cx.simulate_resize(size(px(width), px(1000.)));
        draw(cx);
        let pane = cx.debug_bounds("markdown-table-1").expect("table");
        let grid = cx.debug_bounds("markdown-table-content-1").unwrap();
        assert!(grid.size.width > pane.size.width);
        assert!(pane.size.height >= crate::system::fs(18.) * 2.);
        view.read_with(cx, |app, _| {
            assert_eq!(app.transcript_scroll.max_offset().x, px(0.));
            let viewport = app.transcript_scroll.bounds();
            assert!(pane.left() >= viewport.left() && pane.right() <= viewport.right());
        });
        for delta in [-1., 1.] {
            cx.simulate_event(ScrollWheelEvent {
                position: pane.center(),
                delta: ScrollDelta::Pixels(point(grid.size.width * delta, px(0.))),
                touch_phase: TouchPhase::Moved,
                modifiers: Modifiers::default(),
            });
            draw(cx);
            view.read_with(cx, |app, _| assert!(!app.swipe.active));
            assert_eq!(cx.debug_bounds("markdown-table-1"), Some(pane));
            let shifted = cx.debug_bounds("markdown-table-content-1").unwrap();
            if delta < 0. {
                assert!((shifted.right() - pane.right()).abs() < px(1.), "{shifted:?} {pane:?}");
            } else {
                assert_eq!(shifted.left(), grid.left());
            }
        }
    }
}
