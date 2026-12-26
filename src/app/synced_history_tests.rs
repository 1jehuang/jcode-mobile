use super::*;
use crate::app::navigation_coverage::{draw, mount, tap};
use gpui::{TestAppContext, VisualTestContext, point};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

fn live() -> SyncedSession {
    serde_json::from_value(json!({"session_id":"paged", "source":"local", "live":true})).unwrap()
}

fn rows(range: std::ops::Range<u64>) -> Value {
    Value::Array(range.map(|i| json!({
        "seq":i, "role":"assistant", "text":format!("Message {i}: {}", "An answer with variable wrapping. ".repeat(2 + i as usize % 7))
    })).collect())
}

fn page(first: u64, end: u64) -> Value {
    json!({"session":{"session_id":"paged", "source":"local", "live":true, "message_count":22818},
        "messages":rows(first..end), "revision":"a".repeat(64), "more":false, "older":first>0,"unchanged":false})
}

fn tail(first: u64, end: u64) -> Tail {
    TranscriptWindow {
        session: live(),
        messages: Some(serde_json::from_value(rows(first..end)).unwrap()),
        older: first > 0,
        revision: Some("a".repeat(64)),
        prior_prompt: None,
        prompt_count: None,
    }
    .into()
}

fn requests(
    replies: Vec<(String, Value)>,
) -> (String, Arc<AtomicUsize>, std::thread::JoinHandle<()>) {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let base = format!("http://{}/v1", server.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let thread = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(20);
        for (query, reply) in replies {
            let mut stream = loop {
                assert!(
                    Instant::now() < deadline,
                    "missing fixture request for {query}"
                );
                match server.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(1))
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut lines = BufReader::new(&stream).lines().map(Result::unwrap);
            assert_eq!(
                lines.next().unwrap(),
                format!("GET /v1/mobile/sessions/paged?{query} HTTP/1.1")
            );
            let headers: Vec<_> = lines.take_while(|s| !s.is_empty()).collect();
            assert!(
                headers
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case("Authorization: Bearer navigation-fixture"))
            );
            seen.fetch_add(1, Ordering::SeqCst);
            let status = if reply.get("error").is_some() {
                503
            } else {
                200
            };
            let body = reply.to_string();
            write!(stream,"HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    (base, count, thread)
}

fn pump(cx: &mut VisualTestContext, mut done: impl FnMut(&mut VisualTestContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.dispatcher.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "expected network completion");
        std::thread::sleep(Duration::from_millis(1));
    }
}

const TAIL: &str = "after_seq=-1&tail=1&prompt_hint=1";

fn numbered_window(seq: u64, count: Option<usize>) -> TranscriptWindow {
    let mut session = live();
    session.updated_at_ms = Some(10);
    TranscriptWindow {
        session,
        messages: Some(
            serde_json::from_value(json!([
                {"seq":seq,"role":"user","text":"Which route should we take?"},
                {"seq":seq+4,"role":"assistant","text":"A long reply.\n\n".repeat(90)}
            ]))
            .unwrap(),
        ),
        older: true,
        revision: Some(format!("{:064x}", count.unwrap_or_default())),
        prior_prompt: None,
        prompt_count: count,
    }
}

#[gpui::test]
fn working_time_follows_the_newest_tail_and_never_restarts_a_finished_prompt(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        let date = 1_735_689_600_000;
        let timed = |seq, text: &str| {
            let mut window = numbered_window(seq, None);
            window.session.busy = true;
            let prompt = &mut window.messages.as_mut().unwrap()[0];
            prompt.created_at = Some(text.to_owned());
            window
        };
        let time = |app: &MobileApp| app.synced_turn_started_at_ms(tab, None);
        let first = timed(480, "2025-01-01T00:00:00Z");
        app.apply_local_tail(tab, Ok(first.into()), None);
        assert_eq!(time(app), Some(date));
        let mut hit = numbered_window(480, None);
        hit.session.busy = true;
        hit.messages = None;
        app.apply_local_tail(tab, Ok(hit.into()), None);
        assert_eq!(time(app), Some(date));
        // While reading the old page, a moved tail can refer to the prompt
        // by hint only. Neither the new tool nor the scroll starts a timer.
        app.follow = false;
        let shifted = |text: &str| {
            let mut shifted = tail(501, 509);
            shifted.session.busy = true;
            shifted.session.updated_at_ms = Some(10);
            shifted.snapshot.as_mut().unwrap().pages.prior_prompt = Some(mobile_sync::PriorPrompt {
                seq: 480, text: text.into(),
            });
            shifted
        };
        app.apply_local_tail(tab, Ok(shifted("Which route should we take?")), None);
        assert!(app.local_tail_waiting());
        assert_eq!(time(app), Some(date));
        app.apply_local_tail(tab, Ok(shifted("A different prompt")), None);
        assert_eq!(time(app), None);
        app.apply_local_tail(tab, Ok(timed(550, "2025-01-01T00:01:00Z").into()), None);
        assert_eq!(time(app), Some(date + 60_000));
        app.follow = true;
        app.resume_local_tail_if_following();
        assert_eq!(time(app), Some(date + 60_000));
        app.apply_local_tail(tab, Ok(Tail::metadata(live())), None);
        assert_eq!(time(app), None);
        let mut busy = live();
        busy.busy = true;
        app.apply_local_tail(tab, Ok(Tail::metadata(busy)), None);
        assert_eq!(app.synced_turn_started_at_ms(tab, Some(1)), None);
        app.apply_local_tail(tab, Ok(timed(560, "2025-01-01T00:02:00Z").into()), None);
        assert_eq!(time(app), Some(date + 120_000));
    });
}

#[gpui::test]
fn history_size_refresh_does_not_resize_the_tab_or_replace_its_transcript(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let mut row = live();
    row.transcript_bytes = Some(1024);
    view.update(cx, |app, cx| {
        app.seed_startup_local(&row, cx);
        cx.notify();
    });
    draw(cx);
    let initial = cx.debug_bounds("tab-mark-1").unwrap();
    view.update(cx, |app, cx| {
        row.transcript_bytes = Some(256 * 1024);
        app.refresh_laptop_tiles(&[row.clone()]);
        assert_eq!(app.computer_session(1).unwrap().transcript_bytes, row.transcript_bytes);
        assert!(app.parked[0].lazy_startup && app.parked[0].session.transcript.is_empty());
        cx.notify();
    });
    draw(cx);
    assert_eq!(cx.debug_bounds("tab-mark-1"), Some(initial));
    view.update(cx, |app, cx| {
        app.focus_tab(1, cx);
        let mut window = numbered_window(480, Some(42));
        window.session.transcript_bytes = row.transcript_bytes;
        assert!(app.apply_local_tail(1, Ok(window.into()), None));
        let buffer = app.session.transcript.as_ptr();
        for expected_redraw in [true, false] {
            let mut hit = numbered_window(480, Some(42));
            hit.messages = None;
            hit.session.transcript_bytes = Some(4 * 1024 * 1024);
            assert_eq!(app.apply_local_tail(1, Ok(hit.into()), None), expected_redraw);
        }
        assert_eq!(app.computer_session(1).unwrap().transcript_bytes, Some(4 * 1024 * 1024));
        assert_eq!(app.session.transcript.as_ptr(), buffer);
        cx.notify();
    });
    draw(cx);
    assert_eq!(cx.debug_bounds("tab-mark-1").unwrap().size.height, initial.size.height);
}

#[gpui::test]
fn synced_prompt_count_correction_withdrawal_and_parked_parity(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let tab = view.update(cx, |app, cx| {
        app.open_local_chat(live(), Some("keep draft".into()), cx);
        app.active_tab
    });
    for (count, pin, preview, badge) in [
        (
            Some(99),
            "pinned-prompt-480-99",
            "prompt-preview-99",
            Some("prompt-badge-99"),
        ),
        (
            Some(100),
            "pinned-prompt-480-100",
            "prompt-preview-100",
            Some("prompt-badge-100"),
        ),
        (
            None,
            "pinned-prompt-480-unknown",
            "prompt-preview-unknown",
            None,
        ),
    ] {
        view.update(cx, |app, cx| {
            let mut window = numbered_window(480, count);
            window.prior_prompt = Some(mobile_sync::PriorPrompt {
                seq: 470,
                text: "Earlier question".into(),
            });
            assert!(app.apply_local_tail(tab, Ok(window.into()), None));
            assert_eq!(app.session.hidden_user_prompts, count.map(|n| n - 1));
            let buffer = app.session.transcript.as_ptr();
            let mut window = numbered_window(480, count);
            window.messages = None;
            window.prompt_count = None;
            assert!(!app.apply_local_tail(tab, Ok(window.into()), None));
            assert_eq!(app.session.transcript.as_ptr(), buffer);
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds(pin).is_some(), "{pin}");
        assert!(cx.debug_bounds(preview).is_some(), "{preview}");
        tap(cx, pin);
        draw(cx);
        assert!(cx.debug_bounds("entry-480").is_some());
        if let Some(selector) = badge {
            assert!(cx.debug_bounds(selector).is_some());
        } else {
            for selector in [
                "prompt-badge-0",
                "prompt-badge-1",
                "prompt-badge-99",
                "prompt-badge-100",
            ] {
                assert!(cx.debug_bounds(selector).is_none());
            }
        }
        tap(cx, "jump");
        draw(cx);
        assert!(cx.debug_bounds(pin).is_some());
    }
    let unknown = cx.debug_bounds("pinned-prompt-480-unknown").unwrap();
    view.update(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "keep draft");
        app.new_tab(cx);
        app.swipe.touch_phase(gpui::TouchPhase::Started);
        assert!(app.swipe.feed(100., 0., Instant::now()));
        cx.notify();
    });
    draw(cx);
    assert_eq!(
        cx.debug_bounds("preview-pinned-prompt-480-unknown")
            .unwrap()
            .size,
        unknown.size
    );
    view.update(cx, |app, cx| {
        let mut parked = Tail::from(numbered_window(480, Some(100)));
        parked.preview_only = true;
        assert!(app.apply_local_tail(tab, Ok(parked), None));
        assert_eq!(app.tab_session(tab).unwrap().hidden_user_prompts, Some(99));
        assert_eq!(app.session.hidden_user_prompts, Some(0));
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("preview-pinned-prompt-480-100").is_some());
}

#[gpui::test]
fn prompt_count_stays_with_its_deferred_snapshot_and_ignores_stale_replies(
    cx: &mut TestAppContext,
) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        app.apply_local_tail(tab, Ok(numbered_window(400, Some(98)).into()), None);
        app.follow = false;
        for n in [99, 100] {
            app.apply_local_tail(tab, Ok(numbered_window(500, Some(n)).into()), None);
            assert!(app.local_tail_waiting());
            assert_eq!(app.session.transcript[0].id, 400);
            assert_eq!(app.session.hidden_user_prompts, Some(97));
        }
        let checked = app.synced.chats[&tab].history.validated;
        for preview in [false, true] {
            let mut stale = Tail::from(numbered_window(300, Some(70)));
            stale.session.updated_at_ms = Some(9);
            stale.preview_only = preview;
            assert!(!app.apply_local_tail(tab, Ok(stale), None));
        }
        let mut stale_hit = numbered_window(500, Some(99));
        stale_hit.messages = None;
        assert!(!app.apply_local_tail(tab, Ok(stale_hit.into()), None));
        assert_eq!(app.synced.chats[&tab].history.validated, checked);
        app.follow = true;
        app.resume_local_tail_if_following();
        assert_eq!(app.session.transcript[0].id, 500);
        assert_eq!(app.session.hidden_user_prompts, Some(99));
        app.follow = false;
        app.apply_local_tail(tab, Ok(numbered_window(600, None).into()), None);
        assert_eq!(app.session.hidden_user_prompts, Some(99));
        app.follow = true;
        app.resume_local_tail_if_following();
        assert_eq!(app.session.hidden_user_prompts, None);
    });
}

#[test]
fn legacy_prompt_overlap_requires_matching_text_roles_and_media() {
    let original = json!([
        {"seq":1, "role":"user", "text":"start"},
        {"seq":4, "role":"user", "text":"keep this"},
        {"seq":10,"role":"user", "text":"", "images":[{"media_type":"image/png","data":"AQID"}]},
        {"seq":19,"role":"assistant", "text":"reply"}
    ]);
    let initial = || {
        let mut h = History::default();
        let mut state = SessionState::default();
        h.install(
            SyncedPages::default()
                .prepend(serde_json::from_value(original.clone()).unwrap(), false),
            &mut state,
        );
        (h, state)
    };
    let overlap = || Value::Array(original.as_array().unwrap()[1..].to_vec());
    let refresh = |rows: Value| {
        let (mut h, mut state) = initial();
        h.install(
            SyncedPages::default().prepend(serde_json::from_value(rows).unwrap(), true),
            &mut state,
        );
        state.hidden_user_prompts
    };
    let mut valid = overlap();
    valid[2]["text"] = json!("updated answer");
    valid
        .as_array_mut()
        .unwrap()
        .push(json!({"seq":30,"role":"user","text":"next question"}));
    assert_eq!(refresh(valid), Some(1));
    for (i, field, replacement) in [
        (0, "text", json!("keep this but rewritten")),
        (0, "role", json!("system")),
        (1, "role", json!("assistant")),
        (
            1,
            "images",
            json!([{"media_type":"image/png","data":"BAUG"}]),
        ),
        (1, "seq", json!(9)),
        (2, "role", json!("user")),
    ] {
        let mut updated = overlap();
        updated[i][field] = replacement;
        assert_eq!(refresh(updated), None, "changed {i}.{field}");
    }
    assert_eq!(
        refresh(json!([{"seq":24,"role":"user","text":"keep this"}])),
        None
    );
    let mut h = History::default();
    let mut state = SessionState::default();
    let mut hidden_tail = original.clone();
    hidden_tail
        .as_array_mut()
        .unwrap()
        .push(json!({"seq":32,"role":"assistant","text":""}));
    let full = SyncedPages::default().prepend(serde_json::from_value(hidden_tail).unwrap(), false);
    h.install(full, &mut state);
    let mut rewritten = overlap();
    rewritten
        .as_array_mut()
        .unwrap()
        .push(json!({"seq":32,"role":"user","text":"not appended"}));
    h.install(
        SyncedPages::default().prepend(serde_json::from_value(rewritten).unwrap(), true),
        &mut state,
    );
    assert_eq!(state.hidden_user_prompts, None);
    let (mut h, mut state) = initial();
    let mut hint = tail(21, 23).snapshot.unwrap();
    hint.pages.prior_prompt = Some(mobile_sync::PriorPrompt {
        seq: 4,
        text: "keep".into(),
    });
    h.install(hint, &mut state);
    assert_eq!(
        h.prior_number, None,
        "a common prefix isn't a verified hint"
    );
}

#[test]
fn prompt_count_prepend_preserves_tail_ordinals_and_rejects_conflicting_hints() {
    let mut h = History::default();
    let mut state = SessionState::default();
    h.install(
        Tail::from(numbered_window(480, Some(100)))
            .snapshot
            .unwrap(),
        &mut state,
    );
    let older = h.pages.clone().prepend(serde_json::from_value(json!([
        {"seq":200,"role":"user","text":"first"},
        {"seq":201,"role":"user","text":"<system-reminder>ignore"},
        {"seq":235,"role":"user","text":"", "images":[{"media_type":"image/png","data":"AQID"}]},
        {"seq":240,"role":"assistant","text":"reply"}
    ])).unwrap(), true);
    h.prepend(older, &mut state, 480, None);
    assert_eq!(state.hidden_user_prompts, Some(97));
    assert_eq!(state.images_for(235).len(), 1);
    assert_eq!(h.pages.prompt_count, Some(100));
    let full = h.pages.clone().prepend(vec![], false);
    h.prepend(full, &mut state, 200, None);
    assert_eq!(state.hidden_user_prompts, Some(0));
    assert_eq!(
        h.pages.prompt_count, None,
        "the real start supersedes stale metadata"
    );

    let hint = mobile_sync::PriorPrompt {
        seq: 200,
        text: "first".into(),
    };
    for earlier in [
        json!([{"seq":200,"role":"user","text":"first rewritten"}]),
        json!([{"seq":230,"role":"user","text":"", "images":[{"media_type":"image/png","data":"AQID"}]}]),
        json!([{"seq":200,"role":"assistant","text":"first"}]),
    ] {
        let mut initial = tail(300, 305).snapshot.unwrap();
        initial.pages.prior_prompt = Some(hint.clone());
        initial.pages.prompt_count = Some(100);
        h.install(initial, &mut state);
        assert_eq!(h.prior_number, Some(100));
        let mut page = h
            .pages
            .clone()
            .prepend(serde_json::from_value(earlier).unwrap(), true);
        if page.pages.first_seq() == Some(230) {
            page.pages.prior_prompt = Some(hint.clone());
        }
        h.prepend(page, &mut state, 300, None);
        assert_eq!(state.hidden_user_prompts, None);
        assert_eq!(h.pages.prompt_count, None);
        assert_eq!(h.prior_number, None);
    }
}

#[gpui::test]
fn verified_prior_prompt_keeps_100_across_a_split_page_jump(cx: &mut TestAppContext) {
    let hint = json!({"seq":220,"text":"Show these changes"});
    let mut last = page(300, 364);
    last["prior_prompt"] = hint.clone();
    last["prompt_count"] = json!(100);
    last["session"]["message_count"] = json!(300);
    let mut intermediate = page(260, 300);
    intermediate["prior_prompt"] = hint;
    let mut previous = page(200, 260);
    previous["messages"][5] = json!({"seq":205,"role":"user","text":"earlier question"});
    previous["messages"][20] = json!({"seq":220,"role":"user","text":"Show these changes"});
    let (base, seen, server) = requests(vec![
        (TAIL.into(), last),
        (format!("{TAIL}&before_seq=300"), intermediate),
        (format!("{TAIL}&before_seq=260"), previous),
    ]);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let account = app.account.as_mut().unwrap();
        account.api_base = base;
        let tail = mobile_sync::transcript_window(account, "paged", None, None).unwrap();
        app.open_local_chat(live(), Some("keep draft".into()), cx);
        app.offline = false;
        app.apply_local_tail(app.active_tab, Ok(tail.into()), None);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("prompt-preview-100").is_some());
    tap(cx, "pinned-earlier-220");
    pump(cx, |cx| {
        view.read_with(cx, |app, _| app.session.transcript[0].id == 220)
    });
    draw(cx);
    assert!(cx.debug_bounds("prompt-badge-100").is_some());
    view.read_with(cx, |app, cx| {
        assert_eq!(app.session.hidden_user_prompts, Some(99));
        assert_eq!(app.composer.read(cx).text(), "keep draft");
        assert_eq!(
            app.synced.chats[&app.active_tab].history.pages.first_seq(),
            Some(220)
        );
    });
    tap(cx, "jump");
    draw(cx);
    assert!(cx.debug_bounds("pinned-prompt-220-100").is_some());
    server.join().unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 3);
}

#[gpui::test]
fn pinned_number_survives_a_sliding_tail_and_restored_prompt(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let mut messages = rows(0..64);
    for seq in [0, 7, 16] {
        messages[seq] = json!({"seq":seq,"role":"user","text":"Why does the test fail?"});
    }
    messages[5] = json!({"seq":5,"role":"user","text":"<system-reminder>hidden"});
    let tab = view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        let mut first = tail(0, 64);
        first.snapshot =
            Some(SyncedPages::default().prepend(serde_json::from_value(messages).unwrap(), false));
        app.apply_local_tail(tab, Ok(first), None);
        cx.notify();
        tab
    });
    draw(cx);
    assert!(cx.debug_bounds("pinned-prompt-16-3").is_some());
    for first in [20, 22] {
        view.update(cx, |app, cx| {
            let mut current = tail(first, first + 64);
            current.snapshot.as_mut().unwrap().pages.prior_prompt =
                Some(mobile_sync::PriorPrompt {
                    seq: 16,
                    text: "Why does the test fail?".into(),
                });
            app.apply_local_tail(tab, Ok(current), None);
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("pinned-earlier-16").is_some());
        assert!(cx.debug_bounds("prompt-preview-3").is_some());
    }
    view.update(cx, |app, cx| {
        let mut restored = rows(16..80);
        restored[0] = json!({"seq":16,"role":"user","text":"Why does the test fail?"});
        let mut current = tail(16, 80);
        current.snapshot =
            Some(SyncedPages::default().prepend(serde_json::from_value(restored).unwrap(), true));
        app.apply_local_tail(tab, Ok(current), None);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("pinned-prompt-16-3").is_some());
}

#[gpui::test]
fn corrected_photo_hint_replaces_the_old_pin_and_opens_the_attachment(cx: &mut TestAppContext) {
    // The visible 64-row tool-heavy tail did not change. Only its prior prompt did.
    let mut old = page(780, 844);
    old["prior_prompt"] = json!({"seq":701,"text":"Older question"});
    let mut new = old.clone();
    new["prior_prompt"] = json!({"seq":713,"text":"What is in this screenshot?"});
    new["revision"] = json!("b".repeat(64));
    let mut earlier = page(716, 780);
    earlier["prior_prompt"] = new["prior_prompt"].clone();
    let mut original = page(700, 716);
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(24, 48)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let photo = jcode_mobile_core::SessionImage::new("image/png", png.into_inner());
    let (media_type, data) = photo.wire();
    original["messages"][1] = json!({"seq":701,"role":"user","text":"Older question"});
    original["messages"][13] = json!({"seq":713,"role":"user","text":"What is in this screenshot?",
        "images":[{"media_type":media_type,"data":data}]});
    let (base, seen, server) = requests(vec![
        (TAIL.into(), old),
        (format!("{TAIL}&if_window={}", "a".repeat(64)), new),
        (format!("{TAIL}&before_seq=780"), earlier),
        (format!("{TAIL}&before_seq=716"), original),
    ]);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.account.as_mut().unwrap().api_base = base;
        app.open_local_chat(live(), None, cx);
        app.offline = false;
    });
    for (revision, pin) in [
        (None, "pinned-earlier-701"),
        (Some("a".repeat(64)), "pinned-earlier-713"),
    ] {
        view.update(cx, |app, cx| {
            let tail = mobile_sync::transcript_window(
                app.account.as_ref().unwrap(),
                "paged",
                None,
                revision.as_deref(),
            )
            .unwrap();
            assert!(app.apply_local_tail(app.active_tab, Ok(tail.into()), None));
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds(pin).is_some(), "expected {pin}");
    }
    assert!(cx.debug_bounds("pinned-earlier-701").is_none());
    tap(cx, "pinned-earlier-713");
    pump(cx, |cx| {
        view.read_with(cx, |app, _| app.session.transcript[0].id == 713)
    });
    draw(cx);
    cx.run_until_parked();
    draw(cx);
    let target = Box::leak(format!("open-photo-{}", photo.id).into_boxed_str());
    assert!(cx.debug_bounds(target).is_some());
    view.read_with(cx, |app, _| {
        assert_eq!(
            app.session.transcript[0].text,
            "What is in this screenshot?"
        );
        assert_eq!(app.session.images_for(713), &[photo]);
    });
    server.join().unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 4);
}

#[gpui::test]
fn pinned_prompt_outside_the_window_loads_the_real_user_row(cx: &mut TestAppContext) {
    // The newest prompt is still inline. Its count can't label the text-only
    // lookback, which could have skipped an intervening photo.
    let mut current = page(25, 89);
    current["session"]["message_count"] = json!(89);
    current["messages"][63] = json!({"seq":88,"role":"user","text":"And the next change?"});
    // The real first page below also corrects this stale tail count.
    current["prompt_count"] = json!(5);
    current["prior_prompt"] = json!({"seq":12,"text":"What changed?"});
    let mut intermediate = page(20, 25);
    intermediate["prior_prompt"] = json!({"seq": 12, "text": "What changed?"});
    let mut previous = page(0, 20);
    previous["messages"][0] = json!({"seq":0,"role":"user","text":"Run the tests."});
    previous["messages"][3] = json!({"seq":3,"role":"user","text":"<system-reminder>hidden"});
    previous["messages"][7] = json!({"seq":7,"role":"user","text":"Fix the failure."});
    previous["messages"][12] = json!({"seq":12,"role":"user","text":"What changed? Show details."});
    let (base, seen, server) = requests(vec![
        (TAIL.into(), current),
        (format!("{TAIL}&before_seq=25"), intermediate),
        (format!("{TAIL}&before_seq=20"), previous),
    ]);
    let (view, cx) = mount(cx);
    let tab = view.update(cx, |app, cx| {
        let account = app.account.as_mut().unwrap();
        account.api_base = base;
        let current = mobile_sync::transcript_window(account, "paged", None, None).unwrap();
        app.open_local_chat(live(), Some("keep draft".into()), cx);
        app.offline = false;
        let tab = app.active_tab;
        app.apply_local_tail(tab, Ok(current.into()), None);
        assert_eq!(app.session.hidden_user_prompts, Some(4));
        assert_eq!(app.prior_prompt_number(tab), None);
        cx.notify();
        tab
    });
    draw(cx);
    assert!(cx.debug_bounds("entry-12").is_none());
    assert!(cx.debug_bounds("prompt-badge-5").is_some());
    let pin = cx.debug_bounds("pinned-earlier-12").unwrap();
    assert!(pin.bottom() <= cx.debug_bounds("entry-88").unwrap().top());
    assert!(cx.debug_bounds("prompt-preview-unknown").is_some());
    tap(cx, "pinned-earlier-12");
    pump(cx, |cx| {
        view.read_with(cx, |app, _| app.session.transcript[0].id == 12)
    });
    draw(cx);
    let inline = cx.debug_bounds("entry-12").unwrap();
    assert!(cx.debug_bounds("notice-12").is_none());
    assert!(cx.debug_bounds("pinned-earlier-12").is_none());
    view.read_with(cx, |app, cx| {
        assert!(app.prior_prompt(tab).is_none());
        assert_eq!(
            app.session.transcript[0].text,
            "What changed? Show details."
        );
        assert_eq!(app.session.transcript.len(), 89 - 12);
        assert_eq!(app.composer.read(cx).text(), "keep draft");
        assert!((inline.top() - app.transcript_scroll.bounds().top() - px(12.)).abs() <= px(1.));
    });
    tap(cx, "jump");
    draw(cx);
    // Jumping past other prompts in the same fetched page must still count
    // them, without counting the hidden reminder or changing the scroll anchor.
    assert!(cx.debug_bounds("pinned-prompt-12-3").is_some());
    assert!(cx.debug_bounds("prompt-badge-4").is_some());
    server.join().unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 3);
}

#[gpui::test]
fn synced_history_is_not_a_disconnect_and_only_live_sessions_accept_commands(
    cx: &mut TestAppContext,
) {
    let mut saved = page(0, 3);
    saved["session"]["live"] = json!(false);
    let hit = format!("{TAIL}&if_window={}", "a".repeat(64));
    let (base, seen, server) = requests(vec![
        (TAIL.into(), saved),
        (hit.clone(), json!({"error":{"message":"test outage"}})),
        (
            hit,
            json!({
                "session":{"session_id":"paged","source":"local","live":true},
                "revision":"a".repeat(64),"older":false,"unchanged":true,"more":false,"messages":[]
            }),
        ),
    ]);
    cx.executor().allow_parking();
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.account.as_mut().unwrap().api_base = base;
        app.offline = false;
        let mut row = live();
        row.live = false;
        app.open_local_chat(row, Some("keep draft".into()), cx);
        assert!(!app.local_chat_ready(&app.session));
        assert!(!app.local_chat_cloud_failover(&app.session));
    });
    pump(cx, |cx| {
        view.read_with(cx, |app, _| app.session.transcript.len() == 3)
    });
    draw(cx);
    let buffer = view.read_with(cx, |app, _| {
        assert_eq!(app.session.phase, ConnectionPhase::Connected);
        assert!(app.session.error_banner.is_none());
        assert!(!app.computer_session(app.active_tab).unwrap().can_message());
        assert!(app.local_chat_cloud_failover(&app.session));
        app.session.transcript.as_ptr()
    });
    assert!(cx.debug_bounds("connection-status").is_none());
    assert!(cx.debug_bounds("err").is_none());
    assert!(cx.debug_bounds("composer-sends-to-cloud").is_some());

    // A previous transfer may still be in flight or awaiting confirmation.
    // Neither case should advertise a destination that can't accept a send.
    for submitting in [true, false] {
        view.update(cx, |app, cx| {
            app.synced.submitting = submitting;
            app.synced.uncertain_submission = !submitting;
            assert!(!app.local_chat_ready(&app.session));
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("composer-sends-to-cloud").is_none());
    }
    view.update(cx, |app, cx| {
        app.synced.uncertain_submission = false;
        app.reconnect_local_chat(cx);
        assert!(!app.local_chat_cloud_failover(&app.session));
        assert!(!app.local_chat_ready(&app.session));
    });
    pump(cx, |cx| {
        view.read_with(cx, |app, _| {
            app.session.phase == ConnectionPhase::Disconnected
        })
    });
    draw(cx);
    assert!(cx.debug_bounds("connection-status").is_some());
    assert!(cx.debug_bounds("composer-sends-to-cloud").is_none());
    view.update(cx, |app, cx| {
        let lost = app.relay_outage(app.active_tab).expect("the relay returned HTTP 5xx");
        assert_eq!(lost.failure, mobile_sync::ReadFailure::Server);
        assert_eq!(app.link_notice(app.active_tab, &app.session), Some(lost.into()));
        assert!(app.session.error_banner.is_none(), "a read is not a rejected message");
        assert_eq!(app.session.transcript.as_ptr(), buffer);
        assert_eq!(app.composer.read(cx).text(), "keep draft");
        assert!(!app.local_chat_cloud_failover(&app.session));
        assert!(!app.local_chat_ready(&app.session));
        app.send_draft(cx);
        assert!(!app.synced.submitting);
    });

    cx.executor().advance_clock(Duration::from_secs(2));
    pump(cx, |cx| {
        view.read_with(cx, |app, _| app.session.phase == ConnectionPhase::Connected)
    });
    draw(cx);
    assert!(cx.debug_bounds("connection-status").is_none());
    assert!(cx.debug_bounds("composer-sends-to-cloud").is_none());
    view.update(cx, |app, cx| {
        assert!(app.relay_outage(app.active_tab).is_none());
        assert!(app.computer_session(app.active_tab).unwrap().can_message());
        assert!(!app.local_chat_cloud_failover(&app.session));
        assert!(app.local_chat_ready(&app.session));
        assert!(app.session.error_banner.is_none());
        assert_eq!(app.session.transcript.as_ptr(), buffer);
        assert_eq!(app.composer.read(cx).text(), "keep draft");
        app.auth_generation += 1;
        app.offline = true;
    });
    server.join().unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 3);
}

#[gpui::test]
fn earlier_history_prefetch_retries_preserves_position_and_jumps_to_new_tail(
    cx: &mut TestAppContext,
) {
    let older = format!("{TAIL}&before_seq=25");
    let (base, seen, server) = requests(vec![
        (older.clone(), json!({"error":{"message":"first page outage"}})),
        (older.clone(), json!({"error":{"message":"test outage"}})),
        (older, page(0, 25)),
    ]);
    let (view, cx) = mount(cx);
    let tab = view.update(cx, |app, cx| {
        app.account.as_mut().unwrap().api_base = base;
        app.open_local_chat(live(), Some("keep draft".into()), cx);
        app.offline = false;
        let tab = app.active_tab;
        app.apply_local_tail(tab, Ok(tail(25, 89)), None);
        cx.notify();
        tab
    });
    draw(cx);
    assert!(cx.debug_bounds("entry-88").is_some());
    view.update(cx, |app, cx| {
        app.follow = false;
        app.stream_motion.release(&app.transcript_scroll);
        app.transcript_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    });
    draw(cx);
    let anchor = cx.debug_bounds("entry-25").unwrap();
    assert_eq!(
        cx.debug_bounds("earlier-history").unwrap().size.height,
        px(44.)
    );
    pump(cx, |cx| {
        view.read_with(cx, |app, _| app.synced.chats[&tab].history.earlier_outage.is_some())
    });
    draw(cx);
    assert_eq!(seen.load(Ordering::SeqCst), 1, "no automatic retry loop");
    let first = view.read_with(cx, |app, _| {
        assert_eq!(app.session.phase, ConnectionPhase::Connected);
        assert_eq!(app.session.transcript.len(), 64);
        assert!(app.session.error_banner.is_none());
        assert!(app.link_notice(tab, &app.session).is_none());
        app.synced.chats[&tab].history.earlier_outage.unwrap()
    });
    assert_eq!(first.failure, ReadFailure::Server);
    view.update(cx, |app, cx| {
        let (label, _) = app.earlier_preview_label(tab).unwrap();
        assert!(label.starts_with("Retry history · Sync service error · "), "{label}");
        app.on_push(crate::notify::PushEvent::NetworkUnavailable(true), cx);
    });
    draw(cx);
    tap(cx, "earlier-history");
    view.update(cx, |app, cx| {
        assert!(app.synced.chats[&tab].history.loading_before.is_none());
        assert!(app.earlier_preview_label(tab).unwrap().0.starts_with("Phone offline · "));
        app.on_push(crate::notify::PushEvent::NetworkUnavailable(false), cx);
        assert_eq!(app.synced.chats[&tab].history.earlier_outage, Some(first));
    });
    draw(cx);
    assert_eq!(seen.load(Ordering::SeqCst), 1);
    tap(cx, "earlier-history");
    pump(cx, |cx| {
        view.read_with(cx, |app, _| app.synced.chats[&tab].history.loading_before.is_none())
    });
    draw(cx);
    assert_eq!(seen.load(Ordering::SeqCst), 2);
    assert_eq!(cx.debug_bounds("entry-25"), Some(anchor));
    view.read_with(cx, |app, _| {
        assert_eq!(app.synced.chats[&tab].history.earlier_outage, Some(first));
        assert!(app.relay_outage(tab).is_none());
    });
    tap(cx, "earlier-history");
    pump(cx, |cx| {
        view.read_with(cx, |app, _| app.session.transcript.len() == 89)
    });
    draw(cx);
    assert_eq!(cx.debug_bounds("entry-25"), Some(anchor));
    assert!(cx.debug_bounds("earlier-history").is_none());
    view.update(cx, |app, cx| {
        assert!(!app.follow);
        assert!(app.synced.chats[&tab].history.earlier_outage.is_none());
        assert_eq!(app.session.transcript[0].id, 0);
        app.apply_local_tail(tab, Ok(tail(125, 189)), None);
        assert!(app.local_tail_waiting());
        assert_eq!(app.session.transcript[0].id, 0);
        cx.notify();
    });
    draw(cx);
    assert_eq!(cx.debug_bounds("entry-25"), Some(anchor));
    tap(cx, "jump");
    draw(cx);
    view.read_with(cx, |app, cx| {
        assert!(app.follow && !app.local_tail_waiting());
        assert_eq!(app.composer.read(cx).text(), "keep draft");
        assert_eq!(app.session.transcript.len(), 64);
        assert_eq!(app.session.transcript.last().unwrap().id, 188);
        assert_eq!(
            -app.transcript_scroll.offset().y,
            app.transcript_scroll.max_offset().y
        );
    });
    server.join().unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 3);
}

#[gpui::test]
fn doom_scroll_busy_preview_outlives_older_inventory_and_namesakes(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let mut row = live();
        row.host = Some("home".into());
        row.updated_at_ms = Some(1);
        app.seed_startup_local(&row, cx);
        app.set_doom_scroll(true, cx);
        assert_eq!(app.swipe_neighbors(), (Some(1), Some(1)));
        let mut preview = tail(0, 2);
        preview.session = row.clone();
        preview.session.updated_at_ms = Some(3);
        preview.session.busy = true;
        preview.preview_only = true;
        assert!(app.apply_local_tail(1, Ok(preview), None));
        assert!(!app.computer_session(1).unwrap().busy);
        assert!(!app.parked[0].session.is_processing);
        assert_eq!(app.swipe_neighbors(), (None, None));

        // Guarantee a later arrival even when the entire test fits into 1ms.
        app.synced
            .chats
            .get_mut(&1)
            .unwrap()
            .history
            .preview_busy_at = Some(crate::app::sidebar::now_ms() - 1);
        row.updated_at_ms = Some(2);
        app.synced.replace_sessions(vec![row.clone()]);
        assert_eq!(app.swipe_neighbors(), (None, None));
        app.apply_local_tail(1, Ok(Tail::metadata(row.clone())), None);
        assert_eq!(app.swipe_neighbors(), (None, None));
        row.updated_at_ms = Some(4);
        let mut namesake = row.clone();
        namesake.host = Some("work".into());
        app.synced.replace_sessions(vec![namesake]);
        assert_eq!(app.swipe_neighbors(), (None, None));
        app.synced.replace_sessions(vec![row]);
        assert_eq!(app.swipe_neighbors(), (Some(1), Some(1)));
    });
}

#[gpui::test]
fn doom_scroll_completed_computer_preview_does_not_paint_its_busy_seed(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let mut row = live();
        row.updated_at_ms = Some(1);
        row.busy = true;
        app.seed_startup_local(&row, cx);
        app.set_doom_scroll(true, cx);
        assert_eq!(app.swipe_neighbors(), (None, None));
        row.busy = false;
        row.updated_at_ms = Some(2);
        app.synced.replace_sessions(vec![row.clone()]);
        let mut preview = tail(0, 2);
        preview.session = row;
        preview.preview_only = true;
        assert!(app.apply_local_tail(1, Ok(preview), None));
        cx.notify();
    });
    draw(cx);
    view.update(cx, |app, cx| {
        let parked = &app.parked[0].session;
        assert!(parked.is_processing);
        assert_eq!(app.panel_activity(parked), None);
        assert_eq!(app.jump_status_text_for(parked), "Latest");
        assert_eq!(app.swipe_neighbors(), (Some(1), Some(1)));
        app.focus_tab(1, cx);
    });
    draw(cx);
    assert!(cx.debug_bounds("entry-1").is_some());
    assert!(cx.debug_bounds("transcript-activity").is_none());
    view.update(cx, |app, cx| {
        assert!(app.doom_scrolling() && app.session.is_processing);
        assert_eq!(app.jump_status_text(), "Latest");
        app.set_doom_scroll(false, cx);
        assert_eq!(app.jump_status_text(), "Responding");
    });
    draw(cx);
    assert!(cx.debug_bounds("transcript-activity").is_some());
}

#[gpui::test]
fn synced_latest_age_tracks_deferred_replies_while_reading_back(cx: &mut TestAppContext) {
    const NOW: u64 = 1_735_689_720_000; // 2025-01-01T00:02:00Z
    let mut messages = rows(0..66);
    messages[63]["role"] = json!("user");
    messages[64]["created_at"] = json!("2025-01-01T00:00:00Z");
    messages[65]["created_at"] = json!("2025-01-01T00:01:00Z");
    let messages: Vec<mobile_sync::SyncedMessage> = serde_json::from_value(messages).unwrap();
    let window = |first: usize, unchanged: bool| TranscriptWindow {
        session: live(),
        messages: (!unchanged).then(|| messages[first..first + 64].to_vec()),
        older: first > 0,
        revision: Some(format!("{first:064x}")),
        prior_prompt: None,
        prompt_count: None,
    };

    let (view, cx) = mount(cx);
    let tab = view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let mut initial = window(0, false);
        initial.session.busy = true;
        app.apply_local_tail(app.active_tab, Ok(initial.into()), None);
        cx.notify();
        app.active_tab
    });
    draw(cx);
    view.update(cx, |app, cx| {
        app.follow = false;
        app.stream_motion.release(&app.transcript_scroll);
        app.transcript_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    });
    draw(cx);
    let anchor = cx.debug_bounds("entry-0").unwrap();
    view.read_with(cx, |app, _| {
        assert_eq!(
            MobileApp::jump_status_at(&app.session, NOW),
            ("Working".into(), None)
        );
    });

    for (first, unchanged, label) in [
        (1, false, "Latest · 2m ago"),
        (2, false, "Latest · 1m ago"),
        (2, true, "Latest · 1m ago"),
    ] {
        view.update(cx, |app, cx| {
            let changed = app.apply_local_tail(tab, Ok(window(first, unchanged).into()), None);
            assert_eq!(changed, !unchanged);
            assert!(!app.follow && app.local_tail_waiting());
            assert_eq!(app.session.transcript.last().unwrap().id, 63);
            assert_eq!(
                MobileApp::jump_status_at(&app.session, NOW),
                (label.into(), Some(NOW + 60_000))
            );
            if changed {
                cx.notify();
            }
        });
        draw(cx);
        assert!(cx.debug_bounds("jump").is_some());
        assert_eq!(cx.debug_bounds("entry-0"), Some(anchor));
    }
}

#[gpui::test]
fn earlier_history_starts_before_the_edge_and_keeps_the_visible_row(cx: &mut TestAppContext) {
    let (base, seen, server) = requests(vec![(format!("{TAIL}&before_seq=32"), page(0, 32))]);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.account.as_mut().unwrap().api_base = base;
        app.open_local_chat(live(), None, cx);
        app.offline = false;
        let mut window = tail(32, 96);
        let mut data = rows(32..96);
        // A resolved badge below the reader can rewrap many lines. Anchoring
        // by total height alone would also shift the current assistant row.
        data[2] =
            json!({"seq":34, "role":"user", "text":"Wrap after the next phrase. ".repeat(150)});
        window.snapshot =
            Some(SyncedPages::default().prepend(serde_json::from_value(data).unwrap(), true));
        app.apply_local_tail(app.active_tab, Ok(window), None);
        assert_eq!(app.session.hidden_user_prompts, None);
        cx.notify();
    });
    draw(cx);
    assert_eq!(seen.load(Ordering::SeqCst), 0);
    let viewport = view.update(cx, |app, cx| {
        app.follow = false;
        let scroll = &app.transcript_scroll;
        let viewport = scroll.bounds();
        scroll.set_offset(point(px(0.), px(-86.)));
        cx.notify();
        viewport
    });
    draw(cx);
    let anchor = cx.debug_bounds("entry-32").unwrap();
    assert!(anchor.top() < viewport.top() && anchor.bottom() > viewport.top());
    pump(cx, |cx| {
        view.read_with(cx, |app, _| app.session.transcript.len() == 96)
    });
    draw(cx);
    assert_eq!(cx.debug_bounds("entry-32"), Some(anchor));
    view.read_with(cx, |app, _| {
        assert_eq!(app.session.hidden_user_prompts, Some(0))
    });
    assert_eq!(seen.load(Ordering::SeqCst), 1);
    server.join().unwrap();
}

#[gpui::test]
fn short_history_fills_automatically_without_releasing_follow(cx: &mut TestAppContext) {
    let (base, seen, server) = requests(vec![
        (format!("{TAIL}&before_seq=26"), page(25, 26)),
        (format!("{TAIL}&before_seq=25"), page(0, 25)),
    ]);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.account.as_mut().unwrap().api_base = base;
        app.open_local_chat(live(), Some("Draft".into()), cx);
        app.offline = false;
        app.apply_local_tail(app.active_tab, Ok(tail(26, 27)), None);
        cx.notify();
    });
    pump(cx, |cx| {
        draw(cx);
        view.read_with(cx, |app, _| app.session.transcript.len() == 27)
    });
    draw(cx);
    view.read_with(cx, |app, cx| {
        assert!(app.follow);
        assert_eq!(app.composer.read(cx).text(), "Draft");
        assert_eq!(
            -app.transcript_scroll.offset().y,
            app.transcript_scroll.max_offset().y
        );
        assert!(app.transcript_scroll.max_offset().y > px(0.));
    });
    assert!(cx.debug_bounds("earlier-history").is_none());
    assert_eq!(seen.load(Ordering::SeqCst), 2);
    server.join().unwrap();
}

#[gpui::test]
fn one_window_to_first_draw_parked_idle_stops_and_focus_revalidates(cx: &mut TestAppContext) {
    let (base, seen, server) = requests(vec![
        (TAIL.into(), page(22754, 22818)),
        (
            format!("{TAIL}&if_window={}", "a".repeat(64)),
            json!({
                "session":{"session_id":"paged","source":"local","live":true,"busy":true},
                "revision":"a".repeat(64),"older":true,"unchanged":true,"more":false,"messages":[]
            }),
        ),
    ]);
    cx.executor().allow_parking();
    let (view, cx) = mount(cx);
    // Park on a static conversation. Rendering the animated home screen for
    // eight simulated seconds can outlast the loopback server's real deadline.
    view.update(cx, |app, _| {
        app.session
            .apply_synced_messages(serde_json::from_value(rows(0..1)).unwrap());
    });
    let started = Instant::now();
    let (origin, tab) = view.update(cx, |app, cx| {
        app.account.as_mut().unwrap().api_base = base;
        let origin = app.active_tab;
        app.offline = false;
        app.open_local_chat(live(), None, cx);
        assert!(app.opening_local_history());
        (origin, app.active_tab)
    });
    pump(cx, |cx| {
        view.read_with(cx, |app, _| app.session.transcript.len() == 64)
    });
    draw(cx);
    assert!(cx.debug_bounds("entry-22817").is_some());
    eprintln!(
        "computer history fixture: one GET, 64 of 22818 rows, GPUI through draw {:?}",
        started.elapsed()
    );
    assert_eq!(seen.load(Ordering::SeqCst), 1);
    let buffer = view.update(cx, |app, cx| {
        let h = &app.synced.chats[&tab].history;
        assert!(h.opened.is_none() && h.render_started.is_none());
        let ptr = app.session.transcript.as_ptr();
        app.focus_tab(origin, cx);
        ptr
    });
    cx.executor().advance_clock(Duration::from_secs(8));
    cx.dispatcher.run_until_parked();
    assert_eq!(seen.load(Ordering::SeqCst), 1);
    view.update(cx, |app, cx| app.focus_tab(tab, cx));
    pump(cx, |cx| {
        view.read_with(cx, |app, _| app.session.is_processing)
    });
    view.update(cx, |app, _| {
        assert_eq!(app.session.transcript.as_ptr(), buffer);
        assert_eq!(app.session.transcript.len(), 64);
        assert_eq!(app.synced.chats[&tab].poll_generation, 2);
        app.auth_generation += 1;
        app.offline = true;
    });
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.dispatcher.run_until_parked();
    server.join().unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 2);
}

#[gpui::test]
fn unchanged_messages_refresh_context_and_pinned_board_without_replacing_history(
    cx: &mut TestAppContext,
) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        assert!(app.apply_local_tail(tab, Ok(tail(40, 50)), None));
        let ptr = app.session.transcript.as_ptr();
        let mut row = live();
        row.context = Some(serde_json::from_value(json!({"runtime":"serverless", "execution_machine":"workstation", "repo":"project"})).unwrap());
        row.cwd = Some("/work/project/src".into());
        row.todos = Some(json!([{"id":"1", "content":"Next task", "priority":"high", "status":"in_progress"}]));
        assert!(app.apply_local_tail(tab, Ok(Tail::metadata(row.clone())), None));
        assert_eq!(app.session.todo_state.as_ref().unwrap().todos[0].content, "Next task");
        assert_eq!(app.session.working_dir, row.cwd);
        assert!(!app.apply_local_tail(tab, Ok(Tail::metadata(row.clone())), None));
        row.context.as_mut().unwrap().execution_machine = Some("Jcode Cloud".into());
        assert!(app.apply_local_tail(tab, Ok(Tail::metadata(row.clone())), None));
        assert_eq!(app.computer_session(tab).unwrap().context, row.context);
        row.todos = Some(json!([]));
        assert!(app.apply_local_tail(tab, Ok(Tail::metadata(row)), None));
        assert!(app.session.todo_state.as_ref().unwrap().todos.is_empty());
        assert_eq!(app.session.transcript.as_ptr(), ptr);
    });
}

#[gpui::test]
fn unchanged_transcript_repaints_for_cost_provider_and_auth_alone(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let mut row = live();
    row.context = Some(serde_json::from_value(json!({
        "runtime":"serverless", "execution_machine":"desk", "provider":"openai",
        "model":"gpt-5.1", "auth_method":"api_key", "session_api_cost":{"nanos":"140000000"}
    })).unwrap());
    let (tab, ptr) = view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        assert!(app.apply_local_tail(tab, Ok(tail(40, 50)), None));
        (tab, app.session.transcript.as_ptr())
    });
    let poll = |row: &jcode_mobile_core::mobile_sync::SyncedSession, cx: &mut gpui::VisualTestContext| {
        view.update(cx, |app, cx| {
            assert!(app.apply_local_tail(tab, Ok(Tail::metadata(row.clone())), None));
            assert!(!app.apply_local_tail(tab, Ok(Tail::metadata(row.clone())), None));
            assert_eq!(app.session.transcript.as_ptr(), ptr);
            cx.notify();
        });
        draw(cx);
    };
    poll(&row, cx);
    tap(cx, "pill-account");
    view.read_with(cx, |app, _| assert_eq!(app.test_toast(), Some("Authentication: API key")));
    tap(cx, "pill-cost");
    view.read_with(cx, |app, _| assert_eq!(app.test_toast(), Some("Estimated API cost this session: $0.14")));
    row.context.as_mut().unwrap().session_api_cost.as_mut().unwrap().nanos = 240_000_000;
    poll(&row, cx);
    tap(cx, "pill-cost");
    view.read_with(cx, |app, _| assert_eq!(app.test_toast(), Some("Estimated API cost this session: $0.24")));
    row.context.as_mut().unwrap().provider = Some("anthropic".into());
    poll(&row, cx);
    tap(cx, "pill-provider");
    view.read_with(cx, |app, _| assert_eq!(app.test_toast(), Some("Provider: Anthropic")));
    row.context.as_mut().unwrap().model = Some("claude-opus-5-5".into());
    poll(&row, cx);
    tap(cx, "pill-model");
    view.read_with(cx, |app, _| assert_eq!(app.test_toast(), Some("Model: Opus 5.5")));
    row.context.as_mut().unwrap().auth_method = Some("oauth".into());
    poll(&row, cx);
    assert!(cx.debug_bounds("pill-cost").is_none());
    tap(cx, "pill-account");
    view.read_with(cx, |app, _| assert_eq!(app.test_toast(), Some("Authentication: OAuth")));
    row.context.as_mut().unwrap().auth_method = None;
    poll(&row, cx);
    assert!(cx.debug_bounds("pill-cost").is_none());
    assert!(cx.debug_bounds("pill-account").is_none());
}

#[gpui::test]
fn legacy_sandbox_expires_without_renewing_typed_activity(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let mut row = live();
    row.host = Some("desk".into());
    row.context = Some(serde_json::from_value(json!({
        "runtime":"serverless", "execution_machine":"sandbox"
    })).unwrap());
    let tab = view.update(cx, |app, cx| {
        app.open_local_chat(row.clone(), None, cx);
        app.active_tab
    });
    draw(cx);
    tap(cx, "pill-machine");
    view.read_with(cx, |app, _| assert_eq!(app.test_toast(), Some("Execution machine: Sandbox")));
    view.update(cx, |app, cx| {
        app.synced.chats.get_mut(&tab).unwrap().environments_until_ms = Some(1);
        cx.notify();
    });
    draw(cx);
    tap(cx, "pill-machine");
    view.update(cx, |app, _| {
        assert_eq!(app.test_toast(), Some("No active execution environment"));
        let mut typed = row.clone();
        typed.context.as_mut().unwrap().execution_environments = Some(vec![]);
        assert!(app.apply_local_tail(tab, Ok(Tail::metadata(typed)), None));
        let until = app.computer_environments_until_ms(tab).unwrap();
        app.apply_local_tail(tab, Ok(Tail::metadata(row)), None);
        assert_eq!(app.computer_environments_until_ms(tab), Some(until));
        assert_eq!(app.computer_session(tab).unwrap().live_environments(), Some([].as_slice()));
    });
}

#[gpui::test]
fn only_fresh_live_reports_renew_environment_activity(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let mut row = live();
    row.host = Some("desk".into());
    row.context = Some(serde_json::from_value(json!({"runtime":"serverless", "execution_environments":[
        {"kind":"device", "name":"xps14", "state":"busy"}
    ]})).unwrap());
    let mut omitted = row.clone();
    omitted.context.as_mut().unwrap().execution_environments = None;
    let tab = view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        assert!(app.apply_local_tail(tab, Ok(tail(40, 50)), None));
        let ptr = app.session.transcript.as_ptr();
        assert!(app.apply_local_tail(tab, Ok(Tail::metadata(row.clone())), None));
        let end = app.computer_environments_until_ms(tab).unwrap();
        let mut preview = Tail::metadata(omitted.clone());
        preview.preview_only = true;
        assert!(!app.apply_local_tail(tab, Ok(preview), None));
        assert!(!app.apply_local_tail(tab, Ok(Tail::metadata(omitted.clone())), None));
        assert_eq!(app.computer_environments_until_ms(tab), Some(end));
        assert_eq!(app.session.transcript.as_ptr(), ptr);
        assert!(!app.session.is_processing); // No environment can start a turn.
        cx.notify();
        tab
    });
    draw(cx);
    assert!(cx.debug_bounds("environment-0-Busy").is_some());
    view.update(cx, |app, cx| {
        app.synced.chats.get_mut(&tab).unwrap().environments_until_ms = Some(1);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("chat-environments").is_none());
    view.update(cx, |app, cx| {
        assert!(app.apply_local_tail(tab, Ok(Tail::metadata(row.clone())), None));
        let mut changed_host = omitted.clone();
        changed_host.host = Some("other".into());
        assert!(app.apply_local_tail(tab, Ok(Tail::metadata(changed_host)), None));
        assert!(app.computer_environments_until_ms(tab).is_none());
        app.focus_tab(0, cx);
        app.refresh_laptop_tiles(&[row.clone()]);
        let until = app.computer_environments_until_ms(tab).unwrap();
        app.refresh_laptop_tiles(&[omitted]);
        assert_eq!(app.computer_environments_until_ms(tab), Some(until));
        assert_eq!(app.computer_session(tab).unwrap().live_environments(), row.live_environments());
        row.live = false;
        app.refresh_laptop_tiles(&[row]);
        assert!(app.computer_environments_until_ms(tab).is_none());
        assert!(app.session.execution_environments.is_none());
    });
}

#[gpui::test]
fn validated_hits_skip_redraw_and_recover_after_outage(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        assert!(app.apply_local_tail(tab, Ok(tail(40, 50)), None));
        let ptr = app.session.transcript.as_ptr();
        assert!(!app.apply_local_tail(tab, Ok(Tail::metadata(live())), None));
        assert!(app.apply_local_tail(tab, Err(mobile_sync::ReadFailure::Unreachable), None));
        assert_eq!(app.session.phase, ConnectionPhase::Disconnected);
        assert!(app.apply_local_tail(tab, Ok(Tail::metadata(live())), None));
        assert_eq!(app.session.phase, ConnectionPhase::Connected);
        assert!(app.session.error_banner.is_none());
        assert_eq!(app.session.transcript.as_ptr(), ptr);
        let mut wrong = tail(51, 60);
        wrong.session.session_id = "other".into();
        app.apply_local_tail(tab, Ok(wrong), None);
        assert_eq!(app.session.transcript.as_ptr(), ptr);
        assert_eq!(app.synced.chats[&tab].history.pages.first_seq(), Some(40));
        app.apply_local_tail(tab, Ok(tail(0, 0)), None);
        assert!(app.session.transcript.is_empty());
    });
}

#[gpui::test]
fn a_page_failure_only_follows_its_cursor_even_at_large_text(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1.6, true, true);
    let (view, cx) = mount(cx);
    cx.simulate_resize(gpui::size(px(320.), px(568.)));
    view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        cx.notify();
    });
    draw(cx);
    view.update(cx, |app, cx| {
        assert!(app.content_width() <= 320.);
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        app.apply_local_tail(tab, Ok(tail(30, 60)), None);
        let outage = ReadOutage {
            failure: ReadFailure::Timeout,
            since: SystemTime::now() - Duration::from_secs(150),
        };
        app.synced.chats.get_mut(&tab).unwrap().history.earlier_outage = Some(outage);
        app.apply_local_tail(tab, Ok(tail(30, 61)), None);
        let (text, font) = app.earlier_preview_label(tab).unwrap();
        assert!(text.starts_with("Retry history · Sync timeout") && text.ends_with("2m"), "{text}");
        assert!(f32::from(font) * 0.6 * text.chars().count() as f32 <= app.content_width() - 31.);
        assert_eq!(app.synced.chats[&tab].history.earlier_outage, Some(outage));
        app.apply_local_tail(tab, Ok(tail(31, 62)), None);
        assert!(app.synced.chats[&tab].history.earlier_outage.is_none());
        assert_eq!(app.earlier_preview_label(tab).unwrap().0, "Load earlier messages");
    });
}

#[gpui::test]
fn abandoned_earlier_request_cannot_win_a_same_cursor_retry(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        app.apply_local_tail(tab, Ok(tail(30, 60)), None);
        let h = &mut app.synced.chats.get_mut(&tab).unwrap().history;
        assert!(h.begin_earlier(29).is_none());
        let first = h.begin_earlier(30).unwrap();
        assert!(h.begin_earlier(30).is_none());
        assert!(h.owns_earlier(first, 30));
        app.follow = true;
        app.resume_local_tail_if_following();
        let h = &mut app.synced.chats.get_mut(&tab).unwrap().history;
        let second = h.begin_earlier(30).unwrap();
        assert!(!h.owns_earlier(first, 30));
        assert!(h.owns_earlier(second, 30));
        assert!(app.earlier_preview_label(tab).is_some());
        assert!(app.earlier_preview_label(0).is_none());
    });
}

#[gpui::test]
fn cold_busy_tail_reads_only_the_hinted_date_without_paging(cx: &mut TestAppContext) {
    cx.executor().allow_parking(); // The real poll wakes GPUI from its HTTP thread.
    let mut newest = page(200, 264);
    newest["session"]["host"] = json!("desktop");
    newest["session"]["busy"] = json!(true);
    newest["prior_prompt"] = json!({"seq":123,"text":"Run the checks"});
    let mut older = page(60, 124);
    older["session"] = newest["session"].clone();
    older["revision"] = json!("b".repeat(64));
    older["messages"][63] = json!({"seq":123,"role":"user","text":"Run the checks",
        "created_at":"2025-01-01T00:00:00.123Z"});
    let (base, seen, server) = requests(vec![
        (TAIL.into(), newest),
        (format!("{TAIL}&before_seq=124"), older),
    ]);
    let (view, cx) = mount(cx);
    let (tab, tasks) = view.update(cx, |app, cx| {
        app.account.as_mut().unwrap().api_base = base;
        app.open_local_chat(live(), None, cx);
        app.offline = false;
        let tab = app.active_tab;
        (tab, app.local_chat_poll_tasks(tab, None, cx))
    });
    pump(cx, |cx| view.read_with(cx, |app, _| {
        app.synced_turn_started_at_ms(tab, None) == Some(1_735_689_600_123)
    }));
    view.update(cx, |app, cx| {
        let h = &app.synced.chats[&tab].history;
        assert_eq!(h.pages.first_seq(), Some(200));
        assert_eq!(h.pages.last_prompt, Some((123, Some(1_735_689_600_123))));
        assert_eq!(h.revision, Some("a".repeat(64)));
        assert!(h.loading_before.is_none() && h.waiting.is_none());
        assert_eq!(app.session.transcript[0].id, 200);
        assert!(app.session.is_processing && app.session.error_banner.is_none());
        assert!(app.follow);
        app.load_missing_prompt_clock(tab, cx);
    });
    cx.run_until_parked();
    drop(tasks);
    server.join().unwrap();
    cx.executor().forbid_parking();
    assert_eq!(seen.load(Ordering::SeqCst), 2);
}
