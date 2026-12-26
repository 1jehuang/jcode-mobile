use super::*;
use crate::app::{
    init, lifecycle_coverage::fixture_app, navigation_coverage::draw, transcript_layout,
};
use gpui::{TestAppContext, VisualTestContext, size};
use jcode_mobile_core::{ApiEvent, ConnectionOutput, mobile_sync::SyncedTranscript};
use serde_json::json;

fn result(name: &str, output: &str) -> ToolCall {
    ToolCall {
        id: "stats".into(),
        name: name.into(),
        preview_intent: None,
        input: String::new(),
        output: output.into(),
        status: ToolStatus::Succeeded,
    }
}

#[test]
fn authoritative_diff_beats_preview_and_ignores_headers_and_context() {
    let output = "✓ first: modified (2 hunks)\n1- old\n1+ new\n... (diff truncated)\n\n\
                  File diff:\n```diff\n--- a/first\n+++ b/first\n\
                  @@ -1,3 +1,4 @@\n -context\n--- deleted source\n+++ added source\n+\n +context\n\
                  @@ -20 +21 @@\n-🦀\n+界\n\\ No newline at end of file\n\
                  --- /dev/null\n+++ b/second\n@@ -0,0 +1,2 @@\n+one\n+two\n```\n";
    assert_eq!(
        counts(&result("functions.apply_patch", output)),
        Some((5, 2))
    );
    let noop =
        "Edited f: applied 2 edits\n1- old\n1+ new\n\nFile diff:\n```diff\n--- a/f\n+++ b/f\n```";
    assert_eq!(counts(&result("Edit", noop)), None);
    let raw = "--- a/old\n+++ /dev/null\n@@ -1 +0,0 @@\n-last";
    assert_eq!(counts(&result("patch", raw)), Some((0, 1)));
    let error = format!("Error: could not edit\n\nFile diff:\n```diff\n{raw}\n```");
    assert_eq!(counts(&result("edit", &error)), None);
}

#[test]
fn numbered_receipts_ignore_failed_sections_context_and_incomplete_previews() {
    for (name, output, expected) in [
        (
            "edit",
            "Edited f: replaced 1 occurrence(s)\n42- old\n42+ new\n43+ more\n\nContext after edit (lines 40-50):\n99+ context",
            Some((2, 1)),
        ),
        (
            "MultiEdit",
            "Edited f: applied 2 edits\n  ✓ Edit 1: replaced 1 occurrence at line 2\n\nDiff:\n2- old\n3- second",
            Some((0, 2)),
        ),
        (
            "patch",
            "✓ a: created\n1+ yes\n✗ b: failed\n2- no\n✓ c: deleted\n1- yes",
            Some((1, 1)),
        ),
        (
            "edit",
            "Edited f: replaced 2 occurrence(s)\n1- old\n1+ new",
            None,
        ),
        ("edit", "Edited f\n1+ one\n… (truncated)", None),
        ("Write", "Created f (50 lines):\n1+ one\n...", Some((50, 0))),
        ("write", "Updated f (1 lines):\n1+ one", None),
        ("write", "Updated f (50 lines):\n1+ one\n...", None),
        (
            "apply_patch",
            "✓ f: created\n1+ one\n... (diff truncated)",
            None,
        ),
        ("apply_patch", "✗ f: missing\n1+ not applied", None),
        (
            "edit",
            "Edited f\n1+ old\n\nFile diff:\n```diff\n@@ -1 +1 @@\n-old\n+new\n… (truncated)",
            None,
        ),
        (
            "edit",
            "File diff:\n```diff\n@@ -1 +1,2 @@\n-old\n+new\n```",
            None,
        ),
        ("bash", "Edited f\n1+ source", None),
    ] {
        assert_eq!(counts(&result(name, output)), expected, "{name}: {output}");
    }
}

#[test]
fn proposed_or_unconfirmed_changes_never_count() {
    let mut tool = result("apply_patch", "No changes applied");
    tool.input =
        json!({"patch_text":"*** Begin Patch\n*** Add File: a\n+one\n*** End Patch"}).to_string();
    assert_eq!(counts(&tool), None);
    tool.output = "✓ a: created\n1+ one".into();
    assert_eq!(counts(&tool), Some((1, 0)));
    for status in [
        ToolStatus::StreamingInput,
        ToolStatus::Running,
        ToolStatus::Unknown,
        ToolStatus::Failed("failed".into()),
    ] {
        tool.status = status;
        assert_eq!(counts(&tool), None);
    }
}

fn assert_compact(cx: &mut VisualTestContext) {
    let row = cx.debug_bounds("tool-stats").unwrap();
    let added = cx.debug_bounds("tool-added-stats").unwrap();
    let removed = cx.debug_bounds("tool-removed-stats").unwrap();
    let tokens = cx.debug_bounds("tool-tokens-stats").unwrap();
    assert_eq!(
        tokens.right(),
        row.right(),
        "{row:?} {added:?} {removed:?} {tokens:?}"
    );
    assert!(
        row.left() < added.left()
            && added.right() < removed.left()
            && removed.right() < tokens.left()
    );
    assert!(row.size.height <= transcript_layout::tool_header_height() + px(1.));
    for badge in [added, removed, tokens] {
        assert!(
            badge.size.width > px(0.) && badge.top() >= row.top() && badge.bottom() <= row.bottom()
        );
    }
}

#[gpui::test]
fn cloud_completion_adds_counts_without_growing_or_overflowing_the_tool_row(
    cx: &mut TestAppContext,
) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(fixture_app);
    view.update(cx, |app, cx| {
        app.session
            .apply(ConnectionOutput::Event(ApiEvent::ToolCall {
                session_id: "cloud".into(),
                call_id: "stats".into(),
                name: "functions.apply_patch".into(),
                input: json!({"intent":"Long Unicode patch headline 界🦀 ".repeat(80)}),
            }));
        cx.notify();
    });
    draw(cx);
    let before = cx.debug_bounds("tool-stats").unwrap();
    assert!(cx.debug_bounds("tool-added-stats").is_none());
    view.update(cx, |app, cx| {
        let output = format!(
            "✓ f: modified (1 hunks)\n\nFile diff:\n```diff\n--- a/f\n+++ b/f\n@@ -1,1234 +1,4321 @@\n{}{}```",
            "-old\n".repeat(1234),
            "+new\n".repeat(4321),
        );
        app.session.apply(ConnectionOutput::Event(ApiEvent::ToolDone {
            session_id: "cloud".into(), call_id: "stats".into(), name: "apply_patch".into(), output, error: None,
        }));
        assert_eq!(counts(&app.session.transcript[0].tool_calls[0]), Some((4321, 1234)));
        cx.notify();
    });
    draw(cx);
    assert_eq!(cx.debug_bounds("tool-stats").unwrap().size, before.size);
    for (width, scale) in [(390., 1.), (320., 1.6), (320., 3.1)] {
        let _settings = crate::system::settings_fixture(scale, false, false);
        cx.simulate_resize(size(px(width), px(844.)));
        view.update(cx, |app, cx| {
            app.device = Some((width, 844.));
            cx.notify();
        });
        draw(cx);
        assert_compact(cx);
    }
}

#[gpui::test]
fn synced_receipts_show_only_confirmed_edits_in_the_shared_row(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(fixture_app);
    let output = "Edited f: replaced 1 occurrence(s)\n1- first\n1+ second\n2+ third";
    let history = SyncedTranscript {
        session: serde_json::from_value(json!({"session_id":"stats-sync", "source":"local", "live":true, "busy":false})).unwrap(),
        messages: serde_json::from_value(json!([
            {"seq":1,"role":"assistant","text":"","tool_calls":[{"id":"stats","name":"Edit"},{"id":"failed","name":"edit"}]},
            {"seq":2,"role":"tool","text":"","tool_results":[
                {"tool_use_id":"stats","content":output},
                {"tool_use_id":"failed","content":output,"is_error":true}]},
            {"seq":3,"role":"tool","text":output}
        ])).unwrap(),
    };
    view.update(cx, |app, cx| {
        app.open_local_chat(history.session.clone(), None, cx);
        app.apply_local_poll(app.active_tab, Ok(history), None);
        assert_eq!(
            counts(&app.session.transcript[0].tool_calls[0]),
            Some((2, 1))
        );
        app.device = Some((320., 844.));
        cx.notify();
    });
    cx.simulate_resize(size(px(320.), px(844.)));
    draw(cx);
    assert_compact(cx);
    for (tokens, added, removed) in [
        (
            "tool-tokens-failed",
            "tool-added-failed",
            "tool-removed-failed",
        ),
        (
            "tool-tokens-legacy-result-3",
            "tool-added-legacy-result-3",
            "tool-removed-legacy-result-3",
        ),
    ] {
        assert!(cx.debug_bounds(tokens).is_some());
        assert!(cx.debug_bounds(added).is_none());
        assert!(cx.debug_bounds(removed).is_none());
    }
}
