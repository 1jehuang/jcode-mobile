//! Exercise mounting and sizing through the real virtualized transcript. The
//! mock records only our native boundary, not a reimplementation of layout.
use super::{TEST_BATCHES, TEST_OPENS, TEST_READER, native};
use crate::app::{
    MobileApp,
    navigation_coverage::{draw, mount, tap},
};
use gpui::{Bounds, Entity, Pixels, TestAppContext, VisualTestContext, px, size};
use jcode_mobile_core::{
    ConnectionPhase, Role, ToolCall, ToolStatus, TranscriptEntry,
    inline_html::{NAME, RECEIPT},
};
use serde_json::{Value, json};

struct Native;
impl Drop for Native {
    fn drop(&mut self) {
        TEST_READER.set(false);
        TEST_BATCHES.take();
    }
}

fn entry(id: u64, html: &str) -> TranscriptEntry {
    TranscriptEntry {
        id,
        role: Role::Assistant,
        text: String::new(),
        reasoning: String::new(),
        is_streaming: false,
        is_queued: false,
        tool_calls: vec![ToolCall {
            id: format!("page-{id}"),
            name: NAME.into(),
            status: ToolStatus::Succeeded,
            input: json!({"title":"Live card", "html":html}).to_string(),
            output: RECEIPT.into(),
        }],
    }
}

fn page(cx: &mut TestAppContext) -> (Native, Entity<MobileApp>, &mut VisualTestContext) {
    let (view, cx) = mount(cx);
    TEST_BATCHES.take();
    TEST_READER.set(true);
    TEST_OPENS.set(0);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        let mut earlier = entry(1, "unused");
        earlier.tool_calls.clear();
        earlier.text = "Past work\n\n".repeat(50);
        app.session.transcript = vec![earlier, entry(2, "<button>Count</button>")];
        app.follow = true;
        cx.notify();
    });
    settle(cx);
    (Native, view, cx)
}
fn settle(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    draw(cx);
    cx.update(|w, cx| w.simulate_next_frame(cx));
    draw(cx);
    cx.run_until_parked();
}
fn latest() -> Value {
    TEST_BATCHES.with_borrow(|b| b.last().expect("a native surface batch").clone())
}
fn body(cx: &mut VisualTestContext) -> Bounds<Pixels> {
    cx.debug_bounds("html-body-page-2")
        .expect("visible card body")
}
fn measure(cx: &mut VisualTestContext, id: u64, height: f32) {
    let width = f32::from(body(cx).size.width);
    native::event(id, 1, width.round(), height);
    settle(cx);
}

#[gpui::test]
fn mounts_without_opening_and_only_the_title_can_expand(cx: &mut TestAppContext) {
    let (_native, _view, cx) = page(cx);
    let id = latest()[0]["id"].as_u64().unwrap();
    let sent = TEST_BATCHES.take();
    let first = &sent[0][0];
    assert_eq!(first["source"]["title"], "Live card");
    let document = first["source"]["document"].as_str().unwrap();
    assert!(
        document.contains("sandbox=\"allow-scripts\"") && document.contains("&lt;button&gt;Count")
    );
    assert_eq!(
        sent.iter()
            .filter(|row| row[0].get("source").is_some())
            .count(),
        1
    );
    tap(cx, "html-body-page-2");
    settle(cx);
    assert_eq!(
        TEST_OPENS.get(),
        0,
        "no activation tap or fullscreen in the body"
    );
    assert!(
        TEST_BATCHES.take().is_empty(),
        "no reloading while stationary"
    );
    measure(cx, id, 116.);
    assert_eq!(body(cx).size.height, px(116.));
    assert_eq!(latest()[0]["id"], id);
    assert!(latest()[0].get("source").is_none(), "geometry only");
    tap(cx, "html-open-page-2");
    assert_eq!(TEST_OPENS.get(), 1);
}

#[gpui::test]
fn measures_the_document_but_bounds_the_whole_card_to_the_reader(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, false);
    let (_native, view, cx) = page(cx);
    let id = latest()[0]["id"].as_u64().unwrap();
    for (width, height) in [(390., 844.), (320., 568.), (740., 390.), (390., 844.)] {
        cx.simulate_resize(size(px(width), px(height)));
        view.update(cx, |app, cx| {
            app.device = Some((width, height));
            cx.notify();
        });
        settle(cx);
        measure(cx, id, 65000.);
        let viewport = view.read_with(cx, |app, _| app.transcript_scroll.bounds());
        let card = cx.debug_bounds("html-preview-page-2").unwrap();
        let tall = body(cx);
        assert!(
            card.top() >= viewport.top() && card.bottom() <= viewport.bottom(),
            "{card:?} in {viewport:?}"
        );
        assert!(card.size.height <= viewport.size.height * 0.87 + px(1.));
        assert!(
            card.size.height >= viewport.size.height * 0.78,
            "use available space"
        );
        assert!(
            (viewport.size.width - tall.size.width).abs() <= px(38.),
            "{tall:?} in {viewport:?}"
        );
        assert_eq!(latest()[0]["id"], id, "rotate without remount");
        assert_eq!(latest()[0]["clip"], latest()[0]["frame"]);
        for (w, h) in [
            (1., 77.),
            (width, 77.),
            (0., 0.),
            (f32::NAN, 1.),
            (f32::from(tall.size.width), 65536.),
        ] {
            native::event(id, 1, w, h);
        }
        settle(cx);
        assert_eq!(body(cx), tall, "ignore stale width and invalid hints");
        measure(cx, id, 87.);
        assert_eq!(body(cx).size.height, px(87.));
        measure(cx, id, 1.);
        assert_eq!(body(cx).size.height, px(64.));
        measure(cx, id, 157.);
        assert_eq!(body(cx).size.height, px(157.).min(tall.size.height));
    }
}

#[gpui::test]
fn clipped_pans_release_follow_and_hidden_cards_cannot_scroll_the_next_chat(
    cx: &mut TestAppContext,
) {
    let _settings = crate::system::settings_fixture(1., true, false);
    let (_native, view, cx) = page(cx);
    let id = latest()[0]["id"].as_u64().unwrap();
    let initial = view.read_with(cx, |app, _| app.transcript_scroll.offset());
    native::event(id, 3, 0., 86.);
    settle(cx);
    view.read_with(cx, |app, _| {
        assert!(!app.follow);
        assert!(app.transcript_scroll.offset().y > initial.y);
    });
    let batch = latest();
    let card = &batch[0];
    assert_eq!(card["id"], id);
    assert!(card["clip"][3].as_f64().unwrap() < card["frame"][3].as_f64().unwrap());
    let bottom = card["clip"][1].as_f64().unwrap() + card["clip"][3].as_f64().unwrap();
    assert!(bottom <= f32::from(cx.debug_bounds("jump").unwrap().top()) as f64 + 1.);
    native::event(id, 3, 0., -1000.);
    settle(cx);
    view.read_with(cx, |app, _| assert!(app.follow));
    view.update(cx, |app, cx| {
        app.model_picker = true;
        cx.notify();
    });
    settle(cx);
    assert_eq!(latest(), json!([]));
    view.update(cx, |app, cx| {
        app.model_picker = false;
        cx.notify();
    });
    settle(cx);
    let other = latest()[0]["id"].as_u64().unwrap();
    assert_ne!(other, id);
    native::event(id, 3, 0., 60.);
    native::event(id, 2, 0., 0.);
    settle(cx);
    view.read_with(cx, |app, _| assert!(app.follow));
    assert_eq!(latest()[0]["id"], other);
    view.update(cx, |app, cx| app.show_session_map(cx));
    settle(cx);
    assert_eq!(latest(), json!([]), "no projected web input");
    tap(cx, "map-tab-0");
    settle(cx);
    assert_eq!(latest()[0]["source"]["title"], "Live card");
    view.update(cx, |app, cx| app.new_tab(cx));
    settle(cx);
    assert_eq!(latest(), json!([]));
}

#[gpui::test]
fn viewport_sized_document_recovers_after_keyboard_resizes_without_remount(
    cx: &mut TestAppContext,
) {
    let _settings = crate::system::settings_fixture(1., true, false);
    let (_native, view, cx) = page(cx);
    let id = latest()[0]["id"].as_u64().unwrap();
    let initial = body(cx).size.height;
    assert!(initial > px(380.));
    TEST_BATCHES.take();
    for h in [544., 844.] {
        view.update(cx, |app, cx| {
            app.device = Some((390., h));
            cx.notify();
        });
        cx.simulate_resize(size(px(390.), px(h)));
        settle(cx);
        let current = body(cx).size.height;
        if h == 544. {
            assert!(current + px(200.) < initial);
        } else {
            assert_eq!(
                current, initial,
                "a 100vh echo should not lock in a short keyboard height"
            );
        }
        measure(cx, id, f32::from(current).round());
        assert!(body(cx).bottom() <= cx.debug_bounds("chat-composer").unwrap().top());
    }
    assert!(
        TEST_BATCHES
            .take()
            .iter()
            .all(|batch| batch[0]["id"] == id && batch[0].get("source").is_none())
    );
}

#[gpui::test]
fn neighboring_cards_reflow_independently_and_never_cover_the_pin(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, false);
    let (_native, view, cx) = page(cx);
    let last = latest()[0]["id"].as_u64().unwrap();
    measure(cx, last, 94.);
    view.update(cx, |app, cx| {
        let mut prompt = entry(0, "unused");
        prompt.role = Role::User;
        prompt.tool_calls.clear();
        prompt.text = "Which design?".into();
        app.session.transcript.insert(0, prompt);
        app.session
            .transcript
            .insert(2, entry(3, "<input type=range>"));
        cx.notify();
    });
    settle(cx);
    let batch = latest();
    assert_eq!(batch.as_array().unwrap().len(), 2);
    let added = batch[0]["id"].as_u64().unwrap();
    assert_ne!(last, added);
    assert!(batch[0].get("source").is_some());
    assert_eq!(batch[1]["id"], last);
    assert!(batch[1].get("source").is_none());
    let pin = cx.debug_bounds("pinned-prompt-0-1").expect("pinned prompt");
    assert!(batch[0]["clip"][1].as_f64().unwrap() >= f32::from(pin.bottom()) as f64 - 1.);
    measure(cx, added, 138.);
    let first = cx.debug_bounds("html-body-page-3").unwrap();
    assert_eq!(first.size.height, px(138.));
    assert_eq!(body(cx).size.height, px(94.));
    assert!(first.bottom() < body(cx).top());
    view.update(cx, |app, cx| {
        app.session.transcript.remove(2);
        cx.notify();
    });
    settle(cx);
    assert_eq!(latest().as_array().unwrap().len(), 1);
    assert_eq!(latest()[0]["id"], last);
    assert!(latest()[0].get("source").is_none());
}

#[gpui::test]
fn replacement_and_render_failure_keep_the_full_screen_escape(cx: &mut TestAppContext) {
    let (_native, view, cx) = page(cx);
    let original = latest()[0]["id"].as_u64().unwrap();
    view.update(cx, |app, cx| {
        app.session.transcript[1] = entry(2, "<input type=range>");
        cx.notify();
    });
    settle(cx);
    let id = latest()[0]["id"].as_u64().unwrap();
    assert_ne!(id, original);
    native::event(id, 2, 0., 0.);
    settle(cx);
    assert_eq!(latest(), json!([]));
    tap(cx, "html-open-page-2");
    assert_eq!(TEST_OPENS.get(), 1);
}
