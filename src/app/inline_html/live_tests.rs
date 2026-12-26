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
            preview_intent: None,
            input: json!({"title":"Live card", "html":html}).to_string(),
            output: RECEIPT.into(),
        }],
    }
}

fn page(cx: &mut TestAppContext) -> (Native, Entity<MobileApp>, &mut VisualTestContext) {
    let (view, cx) = mount(cx);
    TEST_BATCHES.take();
    TEST_READER.set(true);
    TEST_OPENS.take();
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
fn assert_connected(source: &Value) {
    assert_eq!(source["web"], true);
    let document = source["document"].as_str().unwrap();
    assert!(document.contains("connect-src https: wss:"));
    assert!(document.contains("sandbox=\"allow-scripts\""));
    assert!(document.contains("frame-src 'none'"));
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
fn legacy_snapshots_finish_even_without_a_decodable_frame(cx: &mut TestAppContext) {
    use gpui::AppContext as _;
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(2, 1)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    for (bytes, live_failed, decoded) in [
        (None, false, false),
        (Some(b"bad image".to_vec()), false, false),
        (Some(png.get_ref().clone()), false, true),
        (Some(png.into_inner()), true, true),
    ] {
        let (send, receive) = futures::channel::oneshot::channel();
        let preview = cx.update(|cx| {
            cx.new(|cx| {
                let mut preview = super::Preview {
                    requested: false,
                    image: None,
                    payload: json!({"web":false}),
                    failed: live_failed,
                };
                preview.await_snapshot(receive, cx);
                preview
            })
        });
        match bytes {
            Some(frame) => send.send(frame).unwrap(),
            None => drop(send),
        }
        cx.run_until_parked();
        preview.read_with(cx, |state, _| {
            assert!(state.requested, "never retry in a paint loop");
            assert_eq!(state.image.is_some(), decoded);
            assert_eq!(state.failed, live_failed || !decoded);
        });
    }
}

#[gpui::test]
fn mounts_without_opening_and_only_the_title_can_expand(cx: &mut TestAppContext) {
    let (_native, _view, cx) = page(cx);
    let id = latest()[0]["id"].as_u64().unwrap();
    let sent = TEST_BATCHES.take();
    let first = &sent[0][0];
    assert_eq!(first["source"]["title"], "Live card");
    assert_connected(&first["source"]);
    assert!(
        first["source"]["document"]
            .as_str()
            .unwrap()
            .contains("&lt;button&gt;Count")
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
        TEST_OPENS.with_borrow(Vec::len),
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
    assert_eq!(TEST_OPENS.take(), vec![first["source"].clone()]);
}

#[gpui::test]
fn identical_live_cards_connect_without_reloading_their_neighbor(cx: &mut TestAppContext) {
    let (_native, view, cx) = page(cx);
    let original = latest()[0]["id"].as_u64().unwrap();
    measure(cx, original, 94.);
    view.update(cx, |app, cx| {
        app.session
            .transcript
            .insert(1, entry(3, "<button>Count</button>"));
        cx.notify();
    });
    settle(cx);
    let mounts = latest();
    assert_connected(&mounts[0]["source"]);
    assert_eq!(mounts[1]["id"], original, "neighbor was not reloaded");
    assert!(mounts[1].get("source").is_none());
    assert_ne!(mounts[0]["id"], original);
    measure(cx, mounts[0]["id"].as_u64().unwrap(), 94.);
    tap(cx, "html-open-page-3");
    tap(cx, "html-open-page-2");
    let readers = TEST_OPENS.take();
    assert_eq!(readers, vec![mounts[0]["source"].clone(); 2]);
}

#[gpui::test]
fn full_width_header_opens_the_reader_at_large_type(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1.8, true, true);
    let (_native, view, cx) = page(cx);
    cx.simulate_resize(size(px(320.), px(568.)));
    view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        app.session.transcript[1].tool_calls[0].input = json!({
            "title":"Long preview title ".repeat(30), "html":"<button>Visit</button>"
        })
        .to_string();
        cx.notify();
    });
    settle(cx);
    let open = cx.debug_bounds("html-open-page-2").unwrap();
    let card = cx.debug_bounds("html-preview-page-2").unwrap();
    assert!(open.size.height >= px(44.));
    assert_eq!(open.size.width, body(cx).size.width);
    assert!(open.left() >= card.left() && open.right() <= card.right());
    assert!(open.bottom() <= body(cx).top());
    tap(cx, "html-open-page-2");
    assert_connected(&TEST_OPENS.take()[0]);
}

#[gpui::test]
fn preview_prompt_is_a_bounded_unsent_draft_not_a_url(cx: &mut TestAppContext) {
    use crate::ios_ext::preview_draft;
    let (_native, view, cx) = page(cx);
    let text = "jcode://ask?text=Never+send+this\nA & B 🔭";
    for invalid in ["", " \n", "A\0B", "a\rb", "x\u{202e}y", &"λ".repeat(2049)] {
        assert!(preview_draft(invalid).is_none());
    }
    assert!(preview_draft(&"λ".repeat(2048)).is_some());
    view.update(cx, |app, cx| {
        let tab = app.active_tab;
        app.composer
            .update(cx, |input, cx| input.set_text("Existing draft", cx));
        app.on_deep_link(preview_draft(&text.replace('\n', "\r\n")).unwrap(), cx);
        assert_ne!(tab, app.active_tab);
        assert_eq!(app.composer.read(cx).text(), text);
        assert!(app.auto_send.is_none());
        app.session.phase = ConnectionPhase::Connected;
        app.flush_pending_send(cx);
        assert!(app.session.transcript.is_empty());
        app.focus_tab(tab, cx);
        assert_eq!(app.composer.read(cx).text(), "Existing draft");
    });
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
    assert_connected(&latest()[0]["source"]);
    view.update(cx, |app, cx| app.new_tab(cx));
    settle(cx);
    assert_eq!(latest(), json!([]));
}

#[gpui::test]
fn scrolling_past_jump_threshold_only_clips_a_live_preview(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, false);
    let (_native, view, cx) = page(cx);
    let id = latest()[0]["id"].as_u64().unwrap();
    view.update(cx, |app, cx| {
        let mut prompt = entry(0, "unused");
        prompt.role = Role::User;
        prompt.tool_calls.clear();
        prompt.text = "Compare the options\nand show me the result".into();
        app.session.transcript.insert(0, prompt);
        cx.notify();
    });
    settle(cx);
    measure(cx, id, 2000.);
    let initial = body(cx);
    let max = view.read_with(cx, |app, _| app.transcript_scroll.max_offset().y);
    assert!(cx.debug_bounds("pinned-prompt-0-1").is_some());
    assert!(cx.debug_bounds("jump").is_none());
    TEST_BATCHES.take();
    native::event(id, 3, 0., 58.);
    for _ in 0..6 {
        settle(cx);
        let current = body(cx);
        assert_eq!(
            current.size, initial.size,
            "showing Jump must not resize the page"
        );
        assert_eq!(current.top(), initial.top() + px(58.));
        let jump = cx.debug_bounds("jump").expect("Jump stays visible");
        let card = &latest()[0];
        assert_eq!(card["id"], id);
        assert!(card["source"].is_null());
        let bottom = card["clip"][1].as_f64().unwrap() + card["clip"][3].as_f64().unwrap();
        assert!(bottom <= f32::from(jump.top()) as f64 + 1.);
        view.read_with(cx, |app, _| {
            assert!(!app.follow);
            assert_eq!(app.transcript_scroll.max_offset().y, max);
            assert_eq!(app.transcript_scroll.offset().y, px(58.) - max);
        });
    }
    assert_eq!(TEST_BATCHES.take().len(), 1, "no idle web view updates");
}

#[gpui::test]
fn late_measurements_above_the_reader_keep_the_next_message_in_place(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, false);
    let (_native, view, cx) = page(cx);
    cx.simulate_resize(size(px(390.), px(1194.)));
    view.update(cx, |app, cx| {
        app.device = Some((390., 1194.));
        cx.notify();
    });
    settle(cx);
    let id = latest()[0]["id"].as_u64().unwrap();
    let preview = body(cx);
    view.update(cx, |app, cx| {
        let mut later = entry(3, "unused");
        later.tool_calls.clear();
        later.text = "Later messages\n\n".repeat(100);
        app.session.transcript.push(later);
        app.follow = false;
        // Reading back into an older card with just its bottom edge on screen.
        let scroll = &app.transcript_scroll;
        let mut offset = scroll.offset();
        offset.y += scroll.bounds().top() + px(40.) - preview.bottom();
        scroll.set_offset(offset);
        cx.notify();
    });
    settle(cx);
    let next = cx.debug_bounds("entry-3").unwrap();
    let bottom = body(cx).bottom();
    assert_eq!(latest()[0]["id"], id);
    for height in [116., 196., 72., 2400., 110.] {
        // Several reports can land before paint. Growing back to the cap can
        // exceed the transcript's overscan. Keep the same live mount either way.
        let width = f32::from(preview.size.width).round();
        native::event(id, 1, width, 242.);
        native::event(id, 1, width, 242.);
        measure(cx, id, height);
        assert_eq!(
            cx.debug_bounds("entry-3"),
            Some(next),
            "text below a loading card moved"
        );
        assert_eq!(body(cx).bottom(), bottom);
        assert_eq!(body(cx).size.height, px(height).min(preview.size.height));
        assert_eq!(latest()[0]["id"], id);
        view.read_with(cx, |app, _| assert!(!app.follow));
    }
}

#[gpui::test]
fn sizing_a_preview_below_the_reader_preserves_the_drag_and_visible_top(cx: &mut TestAppContext) {
    let (_native, view, cx) = page(cx);
    let id = latest()[0]["id"].as_u64().unwrap();
    let top = body(cx).top();
    let initial = view.read_with(cx, |app, _| app.transcript_scroll.offset().y);
    native::event(id, 3, 0., 90.);
    settle(cx);
    view.update(cx, |app, cx| {
        let mut later = entry(3, "unused");
        later.tool_calls.clear();
        later.text = "More text arriving\n\n".repeat(24);
        app.session.transcript.push(later);
        cx.notify();
    });
    for height in [92., 222., 600.] {
        measure(cx, id, height);
        assert_eq!(body(cx).top(), top + px(90.));
        assert_eq!(latest()[0]["id"], id);
        view.read_with(cx, |app, _| {
            assert!(!app.follow);
            assert_eq!(app.transcript_scroll.offset().y, initial + px(90.));
        });
    }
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
        app.session.transcript[1].tool_calls[0].input = json!({
            "title":"Live card", "html":"<input type=range>", "web":false
        })
        .to_string();
        cx.notify();
    });
    settle(cx);
    let id = latest()[0]["id"].as_u64().unwrap();
    assert_ne!(id, original);
    let source = latest()[0]["source"].clone();
    assert_connected(&source);
    native::event(original, 2, 0., 0.);
    settle(cx);
    assert_eq!(
        latest()[0]["id"],
        id,
        "ignore callbacks from a replaced mount"
    );
    native::event(id, 2, 0., 0.);
    settle(cx);
    assert_eq!(latest(), json!([]));
    tap(cx, "html-open-page-2");
    assert_eq!(TEST_OPENS.take(), vec![source]);
}

#[gpui::test]
fn fractional_transcript_scroll_keeps_clipped_html_in_step(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, false);
    let (_native, view, cx) = page(cx);
    let id = latest()[0]["id"].as_u64().unwrap();
    measure(cx, id, 284.);
    native::event(id, 3, 0., 104.);
    settle(cx);

    let scroll = view.read_with(cx, |app, _| app.transcript_scroll.clone());
    let start = body(cx);
    let sibling = cx.debug_bounds("entry-1").unwrap().bottom();
    let mut card = latest()[0].clone();
    let y = |v: &Value| v[1].as_f64().unwrap() as f32;
    let h = |v: &Value| v[3].as_f64().unwrap() as f32;
    let edge = y(&card["clip"]) + h(&card["clip"]);
    assert!(edge <= f32::from(cx.debug_bounds("jump").unwrap().top()) + 1.);
    let mut loads = TEST_BATCHES
        .take()
        .iter()
        .filter(|b| b[0].get("source").is_some())
        .count();
    let mut batches = 0;
    let mut drift = 0_f32;
    let mut reversals = 0;
    let mut travel = 0.;
    for dy in [
        0.25, 0.5, 1.75, 2.25, 0.375, -0.625, -1.5, -2.75, -0.25, 0.75, 1.875,
    ] {
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: scroll.bounds().center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(dy))),
            touch_phase: gpui::TouchPhase::Moved,
            modifiers: Default::default(),
        });
        travel += dy;
        // Inspect the input paint and its frame callback separately. A stale
        // surface is still on screen when a paint emits no batch.
        for callback in [false, true] {
            if callback {
                cx.update(|w, cx| w.simulate_next_frame(cx));
            }
            draw(cx);
            let current = body(cx);
            let shift = f32::from(cx.debug_bounds("entry-1").unwrap().bottom() - sibling);
            assert_eq!(current.size, start.size);
            assert!((shift - travel).abs() <= 1., "{shift} vs {travel}");
            let expected = f32::from(start.top()) + shift;
            drift = drift.max((f32::from(current.top()) - expected).abs());
            let emitted = TEST_BATCHES.take();
            batches += emitted.len();
            for batch in &emitted {
                assert_eq!(batch.as_array().unwrap().len(), 1);
                let next = &batch[0];
                assert_eq!(next["id"], id);
                loads += usize::from(next.get("source").is_some());
                reversals += usize::from((y(&next["frame"]) - y(&card["frame"])) * dy < 0.);
                card = next.clone();
                drift = drift.max((y(&card["frame"]) - expected).abs());
                let clip = &card["clip"];
                assert!((y(clip) - y(&card["frame"])).abs() <= 1.);
                assert!((y(clip) + h(clip) - edge).abs() <= 1.);
                assert!(h(clip) > 0. && h(clip) < h(&card["frame"]));
            }
            drift = drift.max((y(&card["frame"]) - f32::from(current.top())).abs());
        }
    }
    eprintln!("{batches} batches, {drift}px max drift, {reversals} reversals, {loads} loads");
    assert!(drift <= 1.);
    assert_eq!((reversals, loads), (0, 1));
}
