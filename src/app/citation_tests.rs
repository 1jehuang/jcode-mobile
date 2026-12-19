//! Exercise actual transcript rows and the long-press selection/clipboard path.
use super::navigation_coverage::{draw, mount, tap};
use super::*;
use gpui::{LongPressEvent, TestAppContext, TouchPhase, VisualTestContext};
use jcode_mobile_core::{ApiEvent, mobile_sync::SyncedTranscript};
use serde_json::json;

const VIEW: &str = "\u{e200}cite\u{e202}turn0view0\u{e201}";
const REPLY: &str = "**Complete** 🍵.";

fn check_copy(cx: &mut VisualTestContext, row: &'static str, expected: &str) {
    let position = cx.debug_bounds(row).unwrap().center();
    cx.simulate_event(LongPressEvent {
        phase: TouchPhase::Started,
        start_position: position,
        position,
    });
    tap(cx, "msg-select");
    tap(cx, "selection-copy");
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some(expected)
        );
    });
}

#[gpui::test]
fn split_stream_preserves_raw_bytes_until_a_delayed_link_replacement(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let delta = |text: &str| ApiEvent::TextDelta {
        session_id: "stream".into(),
        text: text.into(),
        message_id: None,
    };
    let mut received = String::new();
    let mut height = None;
    // Enough adjacent markers to wrap onto several lines if rendered literally.
    for part in [
        REPLY,
        " \u{e200}",
        "ci",
        "te\u{e202}tu",
        "rn0view",
        "0\u{e201}",
        &VIEW.repeat(12),
    ] {
        received.push_str(part);
        view.update(cx, |app, cx| {
            app.session.phase = ConnectionPhase::Connected;
            app.session.apply(ConnectionOutput::Event(delta(part)));
            assert_eq!(app.session.transcript[0].text, received);
            cx.notify();
        });
        draw(cx);
        let current = cx.debug_bounds("entry-1").unwrap().size.height;
        assert_eq!(current, *height.get_or_insert(current));
    }
    let linked = format!("{REPLY} [Article](https://example.test/source)");
    for event in [
        ApiEvent::TextReplace {
            session_id: "stream".into(),
            message_id: None,
            text: linked.clone(),
        },
        delta(" ✅"),
        ApiEvent::TextDone {
            session_id: "stream".into(),
            message_id: None,
        },
    ] {
        view.update(cx, |app, cx| {
            app.session.apply(ConnectionOutput::Event(event));
            cx.notify();
        });
        draw(cx);
    }
    let final_text = format!("{linked} ✅");
    view.read_with(cx, |app, _| {
        assert_eq!(app.session.transcript.len(), 1);
        assert_eq!(app.session.transcript[0].text, final_text);
    });
    check_copy(cx, "entry-1", &final_text);
}

#[gpui::test]
fn live_selection_hides_complete_and_partial_tokens(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session
            .apply(ConnectionOutput::Event(ApiEvent::TextDelta {
                session_id: "stream".into(),
                message_id: None,
                text: format!("{REPLY} {VIEW} \u{e200}cite\u{e202}turn1sea"),
            }));
        cx.notify();
    });
    draw(cx);
    check_copy(cx, "entry-1", REPLY);
}

#[gpui::test]
fn cloud_history_renders_clean_prose_and_copies_user_markers_literally(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let raw = format!("{REPLY} {}", VIEW.repeat(12));
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session
            .apply(ConnectionOutput::Event(ApiEvent::History {
                session_id: "cloud".into(),
                images: vec![],
                messages: serde_json::from_value(json!([
                    {"role":"user", "content":VIEW},
                    {"role":"assistant", "content":raw},
                    {"role":"assistant", "content":REPLY},
                ]))
                .unwrap(),
            }));
        assert_eq!(app.session.transcript[1].text, raw);
        cx.notify();
    });
    draw(cx);
    assert_eq!(
        cx.debug_bounds("entry-2").unwrap().size,
        cx.debug_bounds("entry-3").unwrap().size
    );
    check_copy(cx, "entry-1", VIEW);
}

#[gpui::test]
fn synced_legacy_and_structured_replies_share_clean_layout_and_copy(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let clean = format!("{REPLY} `{VIEW}`");
    // A poll can capture a partial native marker with is_streaming == false.
    let raw = format!("{clean} {} \u{e200}cite\u{e202}turn0vi", VIEW.repeat(12));
    let history = SyncedTranscript {
        session: serde_json::from_value(json!({
            "session_id": "old-laptop", "source": "local", "live": false, "busy": false,
        }))
        .unwrap(),
        messages: serde_json::from_value(json!([
            {"seq": 7, "role":"assistant", "text": raw},
            {"seq": 8, "role":"assistant", "text": "summary", "display_text": raw},
            {"seq": 9, "role":"assistant", "text": clean},
        ]))
        .unwrap(),
    };
    view.update(cx, |app, cx| {
        app.open_local_chat(history.session.clone(), None, cx);
        app.apply_local_poll(app.active_tab, Ok(history), None);
        for entry in &app.session.transcript[..2] {
            assert_eq!(entry.text, raw);
        }
        cx.notify();
    });
    draw(cx);
    let reference = cx.debug_bounds("entry-9").unwrap().size;
    for selector in ["entry-7", "entry-8"] {
        assert_eq!(cx.debug_bounds(selector).unwrap().size, reference);
    }
    check_copy(cx, "entry-7", &clean);
}
