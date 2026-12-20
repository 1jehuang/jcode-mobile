//! Hit-tested prompt navigation against the measured, windowed chat transcript.
use super::navigation_coverage::{draw, mount, tap};
use super::*;
use gpui::{
    Modifiers, ScrollDelta, ScrollWheelEvent, TestAppContext, TouchPhase, VisualTestContext, point,
};

fn entry(id: u64, role: Role, text: impl Into<String>) -> TranscriptEntry {
    TranscriptEntry {
        id,
        role,
        text: text.into(),
        reasoning: String::new(),
        tool_calls: vec![],
        is_streaming: false,
        is_queued: false,
    }
}

fn long_answer(id: u64) -> TranscriptEntry {
    entry(id, Role::Assistant, "A measured paragraph.\n\n".repeat(110))
}

fn draw_measured(view: &Entity<MobileApp>, cx: &mut VisualTestContext) {
    draw(cx);
    // The first layout measures unknown rows. The next can replace them with spacers.
    view.update(cx, |_, cx| cx.notify());
    draw(cx);
}

#[gpui::test]
fn pinned_prompt_tap_restores_windowed_entry_and_jump_returns_to_tail(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.transcript = vec![
            entry(1, Role::User, "Review this change"),
            entry(2, Role::Assistant, "It changes rendering."),
            entry(3, Role::User, "Explain the layout details"),
            long_answer(4),
        ];
        app.composer
            .update(cx, |input, cx| input.set_text("Keep my draft", cx));
        cx.notify();
    });
    draw_measured(&view, cx);
    view.read_with(cx, |app, _| assert_eq!(app.rendered_transcript_rows, 1));
    assert!(cx.debug_bounds("entry-3").is_none(), "expected a spacer");
    tap(cx, "pinned-prompt-3-2");
    draw(cx);
    let inline = cx.debug_bounds("entry-3").unwrap();
    assert!(cx.debug_bounds("pinned-prompt-3-2").is_none());
    view.read_with(cx, |app, cx| {
        assert!(!app.follow);
        assert_eq!(app.composer.read(cx).text(), "Keep my draft");
        let top = app.transcript_scroll.bounds().top();
        assert!((inline.top() - top - px(12.)).abs() <= px(1.));
    });
    tap(cx, "jump");
    draw(cx);
    assert!(cx.debug_bounds("pinned-prompt-3-2").is_some());
    assert!(cx.debug_bounds("jump").is_none());
    view.read_with(cx, |app, _| {
        assert!(app.follow);
        let scroll = &app.transcript_scroll;
        assert_eq!(-scroll.offset().y, scroll.max_offset().y);
    });
}

#[gpui::test]
fn pinned_prompt_glass_meets_the_paper_not_the_hit_target(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.seed_todo_demo(false);
        app.session.hidden_user_prompts = None;
        app.session.transcript.push(long_answer(20));
        app.follow = false;
        cx.notify();
    });
    draw_measured(&view, cx);
    let handle = view.read_with(cx, |app, _| app.transcript_scroll.clone());
    for text in ["First line\nSecond line", "One line"] {
        view.update(cx, |app, cx| {
            app.session.transcript[0].text = text.into();
            handle.set_offset(point(px(0.), px(-160.)));
            cx.notify();
        });
        draw_measured(&view, cx);
        let paper = cx.debug_bounds("prompt-preview-unknown").unwrap();
        let hit = cx.debug_bounds("pinned-prompt-1-unknown").unwrap();
        let viewport = handle.bounds();
        assert!(cx.debug_bounds("pinned-todos").unwrap().bottom() <= hit.top());
        assert!(cx.debug_bounds("jump-face").is_some());
        assert!(hit.size.height >= px(44.) && hit.bottom() > paper.bottom());
        assert_eq!(handle.offset().y, px(-160.));
        cx.update(|window, cx| {
            let scale = window.scale_factor();
            let quads = window.painted_quads();
            let bg = Theme::get(cx).background;
            let mut strip = viewport;
            for (y, height, wash) in [
                (
                    viewport.top(),
                    paper.bottom() - viewport.top() + px(32.),
                    glass::wash(bg, 0.56, 0.),
                ),
                (
                    viewport.bottom() - px(32.),
                    px(32.),
                    glass::wash(bg, 0., 0.68),
                ),
            ] {
                strip.origin.y = y;
                strip.size.height = height;
                let mut matches = quads.iter().filter(|q| q.bounds == strip.scale(scale));
                assert_eq!(matches.next().expect("continuous wash").background, wash);
                assert!(matches.next().is_none());
            }
            assert!(
                !quads.iter().any(|q| {
                    q.bounds.size.width == viewport.size.width.scale(scale)
                        && q.bounds.top() == paper.bottom().scale(scale)
                }),
                "a second full-width tint at the prompt edge creates a stripe"
            );
            assert!(!quads.iter().any(|q| q.bounds == hit.scale(scale)));
        });
    }
    tap(cx, "pinned-prompt-1-unknown");
    draw(cx);
    assert!(cx.debug_bounds("pinned-prompt-1-unknown").is_none());
    assert_eq!(
        cx.debug_bounds("entry-1").unwrap().top(),
        handle.bounds().top() + px(12.)
    );
}

#[gpui::test]
fn pinned_prompt_tracks_scroll_and_latest_turn(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.transcript = vec![entry(1, Role::User, "First question"), long_answer(2)];
        cx.notify();
    });
    draw_measured(&view, cx);
    assert!(cx.debug_bounds("pinned-prompt-1-1").is_some());
    view.update(cx, |app, cx| {
        app.session
            .transcript
            .push(entry(3, Role::User, "Second question"));
        cx.notify();
    });
    draw_measured(&view, cx);
    let viewport = view.read_with(cx, |app, _| app.transcript_scroll.bounds());
    let latest = cx.debug_bounds("entry-3").unwrap();
    assert!(latest.top() > viewport.top() && latest.bottom() <= viewport.bottom());
    let first_pin = cx.debug_bounds("pinned-prompt-1-1").unwrap();
    assert!(first_pin.bottom() <= latest.top());
    assert!(cx.debug_bounds("pinned-prompt-3-2").is_none());
    view.update(cx, |app, cx| {
        app.session.transcript.push(long_answer(4));
        cx.notify();
    });
    draw_measured(&view, cx);
    let pin = cx.debug_bounds("pinned-prompt-3-2").unwrap();

    // A swipe originating on the card must still scroll the conversation.
    let scroll = |cx: &mut VisualTestContext, delta| {
        cx.simulate_event(ScrollWheelEvent {
            position: pin.center(),
            delta: ScrollDelta::Pixels(point(px(0.), delta)),
            touch_phase: TouchPhase::Moved,
            modifiers: Modifiers::default(),
        });
        draw(cx);
    };
    scroll(cx, px(100_000.));
    let first = cx.debug_bounds("entry-1").unwrap();
    assert!(cx.debug_bounds("pinned-prompt-1-1").is_none());
    scroll(cx, viewport.top() - first.bottom() + px(8.));
    let partial = cx.debug_bounds("entry-1").unwrap();
    assert!(partial.top() < viewport.top() && partial.bottom() > viewport.top());
    assert!(cx.debug_bounds("pinned-prompt-1-1").is_some());
    scroll(cx, px(-16.));
    assert!(cx.debug_bounds("pinned-prompt-1-1").is_some());
    assert!(cx.debug_bounds("pinned-prompt-3-2").is_none());
}

#[gpui::test]
fn pinned_prompt_hands_off_without_covering_the_incoming_turn(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.transcript = vec![
            entry(
                1,
                Role::User,
                "A longer prompt for a two-line pin. ".repeat(8),
            ),
            long_answer(2),
            entry(
                3,
                Role::User,
                "Keep this multiline question readable. ".repeat(5),
            ),
            long_answer(4),
        ];
        cx.notify();
    });
    draw_measured(&view, cx);
    tap(cx, "pinned-prompt-3-2");
    draw(cx);
    let viewport = view.read_with(cx, |app, _| app.transcript_scroll.bounds());
    let place_next = |cx: &mut VisualTestContext, y| {
        let delta = viewport.top() + y - cx.debug_bounds("entry-3").unwrap().top();
        view.update(cx, |app, cx| {
            let scroll = &app.transcript_scroll;
            scroll.set_offset(point(px(0.), scroll.offset().y + delta));
            cx.notify();
        });
        draw(cx);
        let next = cx.debug_bounds("entry-3").unwrap();
        assert!((next.top() - viewport.top() - y).abs() <= px(1.));
        next
    };
    place_next(cx, px(100.));
    let full = cx.debug_bounds("pinned-prompt-1-1").unwrap();
    let face = cx.debug_bounds("prompt-preview-1").unwrap();
    for y in [px(55.), px(44.), px(43.), px(12.), px(6.)] {
        let next = place_next(cx, y);
        let clip = cx.debug_bounds("pinned-prompt-1-1").unwrap();
        let outgoing = cx.debug_bounds("prompt-preview-1").unwrap();
        assert_eq!(clip.bottom(), next.top());
        assert_eq!(outgoing.size, face.size, "push, don't rewrap");
        assert_eq!(outgoing.top() - face.top(), clip.size.height - full.size.height);
        assert!(cx.debug_bounds("pinned-prompt-3-2").is_none());
    }
    let incoming = place_next(cx, px(0.));
    assert!(cx.debug_bounds("pinned-prompt-1-1").is_none());
    assert_eq!(cx.debug_bounds("prompt-preview-2").unwrap().bottom(), incoming.bottom());
    place_next(cx, px(6.) - incoming.size.height);
    assert!(cx.debug_bounds("pinned-prompt-1-1").is_none());
    tap(cx, "pinned-prompt-3-2");
    draw(cx);
    assert_eq!(
        cx.debug_bounds("entry-3").unwrap().top(),
        viewport.top() + px(12.)
    );
}

#[gpui::test]
fn pinned_prompt_unfolds_to_the_inline_bubble_in_both_directions(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.seed_todo_demo(false);
        app.session.transcript[0].text = "First line\n  Indented second\nThird line\nLast line".into();
        app.session.transcript.push(long_answer(20));
        cx.notify();
    });
    draw_measured(&view, cx);
    let compact = cx.debug_bounds("prompt-preview-1").unwrap();
    assert_eq!(compact.size.height, px(2. * 21. + 8.));
    let badge = cx.debug_bounds("pinned-badge-1").unwrap();
    let text = cx.debug_bounds("pinned-body-1").unwrap();
    assert_eq!(badge.right() + px(6.), compact.left());
    assert_eq!(text.left(), compact.left() + px(8.));
    assert_eq!(badge.top(), text.top());
    tap(cx, "pinned-prompt-1-1");
    draw_measured(&view, cx);
    let handle = view.read_with(cx, |app, _| app.transcript_scroll.clone());
    let max = handle.max_offset().y;
    let original = cx.debug_bounds("entry-1").unwrap();
    let inline = cx.debug_bounds("prompt-body-1").unwrap();
    assert_eq!(inline.size.height, px(4. * 21.));
    assert_eq!(inline.left(), text.left());
    assert_eq!(inline.size.width, text.size.width);
    let contact = original.top() - compact.top();
    let excess = original.size.height - compact.size.height;
    let offsets = [px(-1.), px(0.), px(1.), px(12.), excess - px(1.), excess,
        excess + px(1.), original.size.height];
    for past in offsets.into_iter().chain(offsets.into_iter().rev()) {
        view.update(cx, |_, cx| {
            handle.set_offset(point(px(0.), -contact - past));
            cx.notify();
        });
        draw(cx);
        let row = cx.debug_bounds("entry-1").unwrap();
        assert_eq!(row.top(), compact.top() - past);
        assert_eq!(row.size, original.size);
        assert_eq!(handle.max_offset().y, max);
        if past <= px(0.) {
            assert!(cx.debug_bounds("pinned-prompt-1-1").is_none());
            let number = cx.debug_bounds("prompt-badge-1").unwrap();
            assert_eq!(number.left(), badge.left());
            assert_eq!(number.top() + past, badge.top());
            assert_eq!(cx.debug_bounds("prompt-body-1").unwrap().top() + past, text.top());
        } else {
            let face = cx.debug_bounds("prompt-preview-1").unwrap();
            assert_eq!(face.origin, compact.origin);
            assert_eq!(face.size.width, compact.size.width);
            assert_eq!(face.bottom(), row.bottom().max(compact.bottom()));
            assert_eq!(cx.debug_bounds("pinned-badge-1").unwrap(), badge);
            let body = cx.debug_bounds("pinned-body-1").unwrap();
            assert_eq!(body.origin, text.origin);
            assert_eq!(body.bottom(), face.bottom() - px(4.));
        }
    }
}

#[gpui::test]
fn pinned_prompt_large_type_keeps_the_width_of_a_late_paste_line(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1.6, true, false);
    let (view, cx) = mount(cx);
    cx.simulate_resize(gpui::size(px(320.), px(568.)));
    view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        app.session.phase = ConnectionPhase::Connected;
        app.session.hidden_user_prompts = Some(999);
        let paste = "Narrow\n".repeat(40) + "A line wider than the entire screen, after the preview";
        app.session.transcript = vec![entry(1, Role::User, paste), long_answer(2)];
        cx.notify();
    });
    draw_measured(&view, cx);
    let compact = cx.debug_bounds("prompt-preview-1000").unwrap();
    let badge = cx.debug_bounds("pinned-badge-1000").unwrap();
    let text = cx.debug_bounds("pinned-body-1000").unwrap();
    let viewport = view.read_with(cx, |app, _| app.transcript_scroll.bounds());
    assert_eq!(badge.left(), viewport.left() + px(6.));
    assert_eq!(badge.size.width, px(36.));
    assert_eq!(compact.left(), badge.right() + px(6.));
    assert_eq!(compact.right(), viewport.right() - px(6.));
    tap(cx, "pinned-prompt-1-1000");
    draw_measured(&view, cx);
    let handle = view.read_with(cx, |app, _| app.transcript_scroll.clone());
    let contact = cx.debug_bounds("entry-1").unwrap().top() - compact.top();
    for past in [0., 1., 30., 1., 0.] {
        view.update(cx, |_, cx| {
            handle.set_offset(point(px(0.), -contact - px(past)));
            cx.notify();
        });
        draw(cx);
        if past == 0. {
            assert!(cx.debug_bounds("pinned-prompt-1-1000").is_none());
            assert_eq!(cx.debug_bounds("prompt-badge-1000").unwrap(), badge);
            assert_eq!(cx.debug_bounds("prompt-body-1000").unwrap().origin, text.origin);
        } else {
            let face = cx.debug_bounds("prompt-preview-1000").unwrap();
            assert_eq!(face.origin, compact.origin);
            assert_eq!(face.size.width, compact.size.width);
            assert_eq!(cx.debug_bounds("pinned-badge-1000").unwrap(), badge);
            assert_eq!(cx.debug_bounds("pinned-body-1000").unwrap(), text);
            let hit = cx.debug_bounds("pinned-prompt-1-1000").unwrap();
            assert!(hit.size.height >= px(44.) && hit.size.height < handle.bounds().size.height * 0.5);
            if past == 30. {
                assert!((face.bottom() - hit.bottom()).abs() <= px(1.),
                    "the joined paper must end at its feather, not at the bottom of the paste");
            }
        }
    }
}

#[gpui::test]
fn pinned_prompt_keeps_one_line_until_the_viewport_is_too_short(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.transcript = vec![
            entry(1, Role::User, "A long question. ".repeat(12)),
            long_answer(2),
        ];
        cx.notify();
    });
    draw_measured(&view, cx);
    let chrome = view.read_with(cx, |app, _| {
        px(844.) - app.transcript_scroll.bounds().size.height
    });
    for available in [px(100.), px(60.)] {
        let height = chrome + available;
        cx.simulate_resize(gpui::size(px(390.), height));
        view.update(cx, |app, cx| {
            app.device = Some((390., f32::from(height)));
            cx.notify();
        });
        draw_measured(&view, cx);
        let viewport = view.read_with(cx, |app, _| app.transcript_scroll.bounds());
        assert_eq!(viewport.size.height, available);
        let pin = cx.debug_bounds("pinned-prompt-1-1");
        if available == px(100.) {
            let pin = pin.unwrap();
            assert!(pin.size.height >= px(44.) && pin.size.height <= available * 0.5);
        } else {
            assert!(pin.is_none());
        }
    }
}

#[gpui::test]
fn cloud_history_offset_numbers_active_and_parked_pins(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let event = serde_json::from_value(serde_json::json!({
            "ev":"history", "session_id":"cloud-history", "messages":[
                {"role":"system", "content":"Earlier conversation compacted - 350 historical messages hidden from the UI. Scroll to the top to load older history. Hidden user prompts: 98."},
                {"role":"user", "content":"First visible prompt"},
                {"role":"user", "content":"[Scheduled task]\ncheck later"},
                {"role":"user", "content":"One hundred"},
                {"role":"assistant", "content":long_answer(5).text},
                {"role":"user", "content":"One hundred and one"}
            ]
        })).unwrap();
        app.session.phase = ConnectionPhase::Connected;
        app.session.apply(ConnectionOutput::Event(event));
        cx.notify();
    });
    draw_measured(&view, cx);
    let pin = cx.debug_bounds("pinned-prompt-4-100").unwrap();
    assert!(pin.bottom() <= cx.debug_bounds("entry-6").unwrap().top());
    tap(cx, "pinned-prompt-4-100");
    draw(cx);
    assert!(cx.debug_bounds("entry-4").is_some());
    tap(cx, "jump");
    draw(cx);
    view.update(cx, |app, cx| {
        app.new_tab(cx);
        app.swipe.touch_phase(TouchPhase::Started);
        assert!(app.swipe.feed(100., 0., std::time::Instant::now()));
        assert_eq!(app.session.hidden_user_prompts, Some(0));
        cx.notify();
    });
    draw(cx);
    let parked = cx.debug_bounds("preview-pinned-prompt-4-100").unwrap();
    assert_eq!(parked.size, pin.size);
    assert!(parked.bottom() <= cx.debug_bounds("preview-entry-6").unwrap().top());
}

#[gpui::test]
fn peek_and_photo_only_prompts_remain_tappable_without_an_ordinal(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.apply_peek_history(
            serde_json::from_value(serde_json::json!({
                "ev":"history", "session_id":"peek", "messages":[
                    {"role":"user", "content":"Check this photo"},
                    {"role":"assistant", "content":long_answer(2).text}
                ]
            }))
            .unwrap(),
        );
        cx.notify();
    });
    draw_measured(&view, cx);
    assert!(cx.debug_bounds("prompt-preview-unknown").is_some());
    tap(cx, "pinned-prompt-1-unknown");
    draw(cx);
    assert!(cx.debug_bounds("entry-1").is_some());
    assert!(cx.debug_bounds("prompt-badge-1").is_none());
    tap(cx, "jump");
    view.update(cx, |app, cx| {
        app.session.transcript = vec![
            entry(880, Role::User, ""),
            long_answer(900),
            entry(901, Role::User, "What about the next one?"),
        ];
        app.session.images.insert(
            880,
            vec![jcode_mobile_core::SessionImage::new(
                "image/png",
                vec![1, 2, 3],
            )],
        );
        cx.notify();
    });
    draw_measured(&view, cx);
    tap(cx, "pinned-prompt-880-unknown");
    draw(cx);
    assert!(cx.debug_bounds("entry-880").is_some());
    assert!(cx.debug_bounds("prompt-badge-1").is_none());
    tap(cx, "jump");
    view.update(cx, |app, cx| {
        app.session.hidden_user_prompts = Some(99);
        assert_eq!(app.session.images_for(880).len(), 1);
        cx.notify();
    });
    draw_measured(&view, cx);
    tap(cx, "pinned-prompt-880-100");
    draw(cx);
    assert!(cx.debug_bounds("prompt-badge-100").is_some());
}

#[gpui::test]
fn pinned_prompt_ignores_queued_notices_and_auto_continuations(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        let mut queued = entry(5, Role::User, "Not sent yet");
        queued.is_queued = true;
        let auto = jcode_mobile_core::jcode_sdk::todo::build_auto_poke_message(1);
        let messages = serde_json::from_value(serde_json::json!([
            {"seq":1,"role":"jarvis_user","text":"Investigate the failing test"},
            {"seq":2,"role":"user","text":"DM from fox: ready"},
            {"seq":3,"role":"user","text":"[Scheduled task]\ncheck later"},
            {"seq":4,"role":"user","text":auto}
        ]))
        .unwrap();
        app.session.apply_synced_messages(messages);
        app.session
            .transcript
            .extend([queued, entry(6, Role::User, "   "), long_answer(7)]);
        cx.notify();
    });
    draw_measured(&view, cx);
    assert!(cx.debug_bounds("pinned-prompt-1-1").is_some());
}

#[gpui::test]
fn pinned_prompt_fits_narrow_phone_with_todos(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    cx.simulate_resize(gpui::size(px(320.), px(568.)));
    view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        app.seed_todo_demo(false);
        app.session.transcript[0].text = "Explain the narrow phone layout. ".repeat(16);
        app.session.transcript.push(long_answer(20));
        cx.notify();
    });
    draw_measured(&view, cx);
    let pin = cx.debug_bounds("pinned-prompt-1-1").unwrap();
    let preview = cx.debug_bounds("prompt-preview-1").unwrap();
    let badge = cx.debug_bounds("pinned-badge-1").unwrap();
    assert_eq!(badge.left(), pin.left() + px(6.));
    assert_eq!(preview.left(), badge.right() + px(6.));
    assert_eq!(preview.right(), pin.right() - px(6.));
    assert!(badge.is_contained_within(&pin));
    let todos = cx.debug_bounds("pinned-todos").unwrap();
    let composer = cx.debug_bounds("chat-composer").unwrap();
    let viewport = view.read_with(cx, |app, _| app.transcript_scroll.bounds());
    assert!(pin.left() >= px(0.) && pin.right() <= px(320.));
    assert_eq!(pin.top(), viewport.top());
    assert!(todos.bottom() <= pin.top() && pin.size.height >= px(44.));
    assert!(pin.bottom() < viewport.bottom() && viewport.bottom() <= composer.top());
}
