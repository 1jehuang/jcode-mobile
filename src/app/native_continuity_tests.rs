use super::*;
use crate::app::navigation_coverage::{draw, mount, tap};
use jcode_mobile_core::SessionImage;
use serde_json::json;

#[path = "native_idle_http_tests.rs"]
mod idle_http_tests;

#[path = "native_voice_tests.rs"]
mod voice_tests;

const SID: &str = "session_phone_fixture";
const REV: &str = "77777777-a123-4123-8123-000000000001";
const TURN: &str = "77777777-a123-4123-8123-000000000002";
const DRAFT: &str = "  same text  ";

#[test]
fn small_composer_keeps_delivery_and_text_restrictions_visible() {
    for state in [
        Status::Checking, Status::Working, Status::Ready, Status::Waiting,
        Status::Sending, Status::Confirming, Status::Uncertain, Status::CatchingUp,
        Status::Unavailable, Status::Blocked, Status::Failed, Status::UnknownOutcome,
    ] {
        assert!(state.composer_label(24).chars().count() <= 24);
        assert_eq!(state.composer_label(60), state.label());
    }
    assert!(Status::Ready.composer_label(30).ends_with("text only"));
    assert!(Status::UnknownOutcome.composer_label(30).ends_with("paused"));
    assert!(Status::Failed.composer_label(30).ends_with("paused"));
}

fn row() -> SyncedSession {
    serde_json::from_value(json!({"session_id": SID, "source": "local", "host": "desk",
        "runtime": "serverless", "pending_delivery": false, "message_count": 2,
        "live": false, "busy": false}))
    .unwrap()
}

fn ready() -> Snapshot {
    serde_json::from_value(json!({"tenant_id": "test-account", "session_id": SID,
    "state": "ready", "revision": REV, "provider": "openai", "cursor": "a".repeat(64),
    "history": {"ev": "history", "session_id": SID, "messages": [
        {"role": "user", "content": "same text"}, {"role": "assistant", "content": "hosted answer"}
    ]}}))
    .unwrap()
}

fn active() -> Snapshot {
    let mut snapshot = ready();
    snapshot.state = State::Active;
    snapshot.active_turn_id = Some(TURN.into());
    snapshot.cursor = Some("b".repeat(64));
    snapshot
}

fn blocked(reason: &str) -> Snapshot {
    let mut snapshot = ready();
    snapshot.state = State::Blocked;
    snapshot.reason = Some(reason.into());
    snapshot.history = None;
    snapshot.cursor = None;
    snapshot
}

fn command(kind: &str, status: &str) -> Command {
    Command {
        command_id: REV.into(),
        kind: kind.into(),
        session_id: Some(SID.into()),
        status: status.into(),
        result_session_id: (kind == "transfer" && status == "done").then(|| "separate-copy".into()),
        error: None,
    }
}

fn relay(app: &mut MobileApp, tab: u64, session: SyncedSession, answer: &str) {
    let messages = serde_json::from_value(json!([
        {"seq": 1, "role": "user", "text": "same text"}, {"seq": 2, "role": "assistant", "text": answer}
    ]))
    .unwrap();
    app.apply_local_poll(tab, Ok(SyncedTranscript { session, messages }), None);
}

// Only the eligibility predicate sees a synthetic key with a production base.
// Open and switch tabs offline. Inject owned reads and receipts synchronously.
// These snapshots have no core proof, so they cannot grant a dispatch permit.
fn open(app: &mut MobileApp, cx: &mut Context<MobileApp>) -> u64 {
    assert!(app.offline);
    app.open_local_chat(row(), Some(DRAFT.into()), cx);
    let tab = app.active_tab;
    relay(app, tab, row(), "computer answer");
    app.account.as_mut().unwrap().api_base = jcode_mobile_core::cloud::DEFAULT_API_BASE.into();
    app.offline = false;
    assert_eq!(app.native_status_for(&app.session), Some(Status::Checking));
    tab
}

fn receive(app: &mut MobileApp, tab: u64, snapshot: Snapshot, cx: &mut Context<MobileApp>) {
    let account = app.account.clone().unwrap();
    let read = app.begin_native_read(tab, &account).expect("eligible read");
    let update = read.reduce(snapshot).unwrap();
    app.finish_native_read(tab, Ok(update), cx);
}

fn live_window(prompt: &str, answer: &str) -> Tail {
    mobile_sync::TranscriptWindow {
        session: idle_computer(),
        messages: Some(serde_json::from_value(json!([
            {"seq": 11, "role": "user", "text": prompt},
            {"seq": 12, "role": "assistant", "text": answer}
        ])).unwrap()),
        older: false,
        revision: Some("e".repeat(64)),
        prior_prompt: None,
        prompt_count: None,
    }.into()
}

#[gpui::test]
fn paired_handoff_restores_send_and_relay_cursor_without_another_poll(cx: &mut gpui::TestAppContext) {
    for prompt in ["same text", "<transcription>\nsame text\n</transcription>\n<system-reminder>private"] {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            let tab = open(app, cx);
            receive(app, tab, active(), cx);
            let (_, handoff) = app.observe_local_tail(tab, Ok(live_window(prompt, "hosted answer")), None);
            assert!(handoff.is_some());
            assert_paused(app, Status::Checking);
            let read = app.begin_native_read(tab, &app.account.clone().unwrap()).unwrap();
            let mut committed = ready();
            committed.revision = Some(TURN.into());
            app.finish_native_poll(tab, read.reduce(committed), handoff, cx);
            assert!(app.local_chat_ready(&app.session));
            assert!(!app.hosted_turn_projected(tab));
            assert_eq!(app.session.transcript[0].text, prompt);
            assert_eq!(app.session.transcript[1].id, 12);
            assert_eq!(app.synced.chats[&tab].history.revision, Some("e".repeat(64)));
            assert_eq!(app.composer.read(cx).text(), DRAFT);
            assert!(app.synced.chats[&tab].native.posted.is_empty());
            app.offline = true;
            app.close_tab(tab, cx);
        });
    }
}

#[gpui::test]
fn paired_handoff_cannot_release_stale_or_unverified_history(cx: &mut gpui::TestAppContext) {
    for case in ["answer", "prompt", "expired", "different host", "pending", "failed read",
        "tool", "active", "offline", "uncertain", "receipt"] {
        // Tool review and unresolved delivery intentionally survive closing the tab.
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            let tab = open(app, cx);
            receive(app, tab, active(), cx);
            let tail = live_window(
                if case == "prompt" { "<transcription>other text</transcription>" } else { "same text" },
                if case == "answer" { "older reply" } else { "hosted answer" },
            );
            let (_, handoff) = app.observe_local_tail(tab, Ok(tail), None);
            assert!(handoff.is_some());
            let read = app.begin_native_read(tab, &app.account.clone().unwrap()).unwrap();
            let chat = app.synced.chats.get_mut(&tab).unwrap();
            match case {
                "expired" => chat.native.relay_at = Some(now_ms() - FRESH_MS),
                "different host" => chat.session.host = Some("second computer".into()),
                "pending" => chat.session.pending_delivery = Some(true),
                "uncertain" => chat.uncertain = true,
                "receipt" => chat.outbox.seed_receipt(TURN.into(), vec![]),
                "offline" => app.offline = true,
                _ => {}
            }
            let result = match case {
                "failed read" => Err("lost connection".into()),
                "tool" => read.reduce(blocked("unknown_outcome")),
                "active" => read.reduce(active()),
                _ => read.reduce(ready()),
            };
            app.finish_native_poll(tab, result, handoff, cx);
            assert!(app.hosted_turn_projected(tab), "{case}");
            assert!(!app.local_chat_ready(&app.session), "{case}");
            assert_eq!(app.session.transcript.last().unwrap().text, "hosted answer");
            assert_eq!(app.composer.read(cx).text(), DRAFT);
            assert!(app.synced.chats[&tab].native.posted.is_empty());
            app.offline = true;
            app.close_tab(tab, cx);
        });
    }
}

fn pending(app: &mut MobileApp, tab: u64, delivery: Delivery) -> Owner {
    let chat = app.synced.chats.get_mut(&tab).unwrap();
    chat.native.delivery = Some(delivery);
    chat.native.submitted = Some(DRAFT.into());
    Owner {
        tab,
        id: SID.into(),
        account: app.account.clone().unwrap(),
        login: app.auth_generation,
        poll: chat.poll_generation,
    }
}

fn assert_paused(app: &MobileApp, status: Status) {
    assert_eq!(app.native_status_for(&app.session), Some(status));
    assert!(!app.local_chat_ready(&app.session));
    assert!(!app.local_chat_cloud_failover(&app.session));
    assert!(!app.copy_available(&row()));
    assert!(app.connection.is_none() && app.auto_send.is_none());
}

fn tool_preview(phase: &str) -> Snapshot {
    let mut snapshot = active();
    snapshot.history = Some(serde_json::from_value(json!({"ev":"history", "session_id":SID, "messages":[
        {"role":"tool", "content":"original result", "tool":{"id":"old", "name":"read", "input":{"path":"old.rs"}}},
        {"role":"user", "content":"Check the build"},
        {"role":"assistant", "content":"Reading the report."},
        {"role":phase, "content":"", "tool":{"id":"report", "name":"read"}},
        {"role":"tool_running", "content":"", "tool":{"id":"build", "name":"bash", "input":null}},
        {"role":"assistant", "content":"Checking the tests."},
        {"role":"tool", "content":"", "tool":{"id":"passed", "name":"search"}},
        {"role":"tool_failed", "content":"", "tool":{"id":"failed", "name":"read"}}
    ]})).unwrap());
    snapshot
}

#[gpui::test]
fn continuity_tools_render_in_order_through_cursor_hit_and_commit(cx: &mut gpui::TestAppContext) {
    use gpui::px;
    let (view, cx) = mount(cx);
    let tab = view.update(cx, |app, cx| {
        let tab = open(app, cx);
        receive(app, tab, tool_preview("tool_start"), cx);
        assert_paused(app, Status::Working);
        let rows = app.session.transcript.clone();
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[2].text, "Reading the report.");
        assert_eq!(rows[3].tool_calls[0].status, ToolStatus::StreamingInput);
        assert_eq!(rows[4].text, "Checking the tests.");
        relay(app, tab, row(), "delayed computer upload");
        let mut hit = active();
        hit.history = None;
        receive(app, tab, hit, cx);
        assert_eq!(app.session.transcript, rows);
        assert!(app.needs_spinner_tick());
        tab
    });
    draw(cx);
    let mut bottom = px(0.);
    for selector in ["tool-old", "tool-report", "tool-build", "tool-passed", "tool-failed"] {
        let row = cx.debug_bounds(selector).unwrap();
        assert!(row.left() >= px(0.) && row.right() <= px(390.) && row.size.width > px(0.));
        assert!(row.top() >= bottom && row.bottom() <= px(844.));
        assert!(row.size.height > px(0.) && row.size.height <= crate::app::transcript_layout::tool_header_height() + px(1.));
        bottom = row.bottom();
    }
    assert!(cx.debug_bounds("tool-headline-old").is_some());
    assert!(cx.debug_bounds("tool-tokens-old").is_some());
    for selector in [
        "tool-headline-report", "tool-headline-build", "tool-headline-passed", "tool-headline-failed",
        "tool-tokens-report", "tool-tokens-build", "tool-tokens-passed", "tool-tokens-failed",
    ] {
        assert!(cx.debug_bounds(selector).is_none(), "{selector}");
    }
    let original = cx.debug_bounds("tool-report").unwrap();
    view.update(cx, |app, cx| {
        let mut running = tool_preview("tool_running");
        running.cursor = Some("c".repeat(64));
        receive(app, tab, running, cx);
        assert_eq!(app.session.transcript[3].tool_calls[0].status, ToolStatus::Running);
        assert!(app.needs_spinner_tick());
    });
    draw(cx);
    assert_eq!(cx.debug_bounds("tool-report"), Some(original));
    view.update(cx, |app, cx| {
        let mut committed = ready();
        committed.revision = Some(TURN.into());
        committed.history = Some(serde_json::from_value(json!({"ev":"history", "session_id":SID, "messages":[
            {"role":"user", "content":"Check the build"},
            {"role":"tool", "content":"test result", "tool":{"id":"report", "name":"read", "input":{"path":"tests.rs"}}},
            {"role":"assistant", "content":"Finished."}
        ]})).unwrap());
        receive(app, tab, committed, cx);
        assert!(app.native_text_ready());
        assert!(!app.needs_spinner_tick());
        assert_eq!(app.session.transcript.len(), 3);
        let calls = &app.session.transcript[1].tool_calls;
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].status, ToolStatus::Succeeded);
        assert_eq!(calls[0].output, "test result");
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        app.offline = true;
    });
    draw(cx);
    assert_eq!(cx.debug_bounds("tool-report").unwrap().size, original.size);
    assert!(cx.debug_bounds("tool-headline-report").is_some());
    assert!(cx.debug_bounds("tool-tokens-report").is_some());
    assert!(cx.debug_bounds("tool-build").is_none());
}

#[gpui::test]
fn continuity_tools_keep_live_intents_on_the_card_and_in_latest(cx: &mut gpui::TestAppContext) {
    use gpui::px;
    let (view, cx) = mount(cx);
    let tab = view.update(cx, open);
    let mut original = None;
    for (phase, cursor) in [("tool_start", "b"), ("tool_running", "c"), ("tool_succeeded", "d")] {
        view.update(cx, |app, cx| {
            let mut snapshot = active();
            snapshot.cursor = Some(cursor.repeat(64));
            snapshot.history = Some(serde_json::from_value(json!({"ev":"history", "session_id":SID, "messages":[
                {"role":"user","content":"Verify the release"},
                {"role":"tool_failed","content":"","tool":{"id":"lookup","name":"web_search","input":{"intent":"Find release notes"}}},
                {"role":"assistant","content":"I'll check the build locally."},
                {"role":phase,"content":"","tool":{"id":"build","name":"bash","input":{"intent":"Check the build"}}}
            ]})).unwrap());
            receive(app, tab, snapshot.clone(), cx);
            snapshot.history = None;
            receive(app, tab, snapshot, cx);
            assert_paused(app, Status::Working);
            assert_eq!(app.composer.read(cx).text(), DRAFT);
            let cards = app.session.transcript.iter().flat_map(|entry| &entry.tool_calls);
            let headlines: Vec<_> = cards.filter_map(crate::tool_summary::call_headline).collect();
            assert_eq!(headlines, ["Find release notes", "Check the build"]);
            let done = phase == "tool_succeeded";
            assert_eq!(app.needs_spinner_tick(), !done);
            assert_eq!(app.jump_status_text(), if done { "Working" } else { "bash · Check the build" });
        });
        draw(cx);
        assert!(cx.debug_bounds("transcript-activity").is_some());
        for (card, headline, tokens) in [
            ("tool-lookup", "tool-headline-lookup", "tool-tokens-lookup"),
            ("tool-build", "tool-headline-build", "tool-tokens-build"),
        ] {
            let row = cx.debug_bounds(card).unwrap();
            let label = cx.debug_bounds(headline).unwrap();
            assert!(row.left() >= px(0.) && row.right() <= px(390.));
            assert!(row.size.height <= crate::app::transcript_layout::tool_header_height() + px(1.));
            assert!(label.size.width > px(0.) && label.right() <= row.right());
            assert!(cx.debug_bounds(tokens).is_none());
        }
        let build = cx.debug_bounds("tool-build").unwrap();
        assert_eq!(*original.get_or_insert(build), build);
    }
    view.update(cx, |app, _| app.offline = true);
}

#[gpui::test]
fn continuity_tools_show_the_same_receipts_before_and_after_commit(cx: &mut gpui::TestAppContext) {
    use crate::tool_summary::{call_headline, output_badge, text_badge};
    use gpui::{px, size};

    let (view, cx) = mount(cx);
    let tab = view.update(cx, open);
    let edit = "Edited f: replaced 1 occurrence(s)\n1- before\n1+ after\n2+ 界";
    let error = "🦀".repeat(20000);
    let mut committed = ready();
    committed.revision = Some(TURN.into());
    committed.history = Some(serde_json::from_value(json!({"ev":"history", "session_id":SID, "messages":[
        {"role":"user", "content":"Make the change"},
        {"role":"tool", "content":edit, "tool":{"id":"change", "name":"edit", "input":{"intent":"Update docs", "file_path":"f"}}},
        {"role":"tool_error", "content":error, "tool":{"id":"verify", "name":"bash", "input":{"intent":"Check links", "command":"check"}}}
    ]})).unwrap());
    let mut live = active();
    live.history = Some(serde_json::from_value(json!({"ev":"history", "session_id":SID, "messages":[
        {"role":"user", "content":"Make the change"},
        {"role":"tool_succeeded", "content":"", "tool":{"id":"change", "name":"edit",
            "input":{"intent":"Update docs", "output_bytes":edit.len(), "changes":[2,1]}}},
        {"role":"tool_failed", "content":"", "tool":{"id":"verify", "name":"bash",
            "input":{"intent":"Check links", "output_bytes":error.len()}}}
    ]})).unwrap());
    let mut sizes = Vec::new();
    for (i, mut snapshot) in [live, committed].into_iter().enumerate() {
        view.update(cx, |app, cx| {
            receive(app, tab, snapshot.clone(), cx);
            snapshot.history = None;
            receive(app, tab, snapshot, cx);
            let calls = &app.session.transcript[1].tool_calls;
            assert_eq!(calls.len(), 2);
            assert_eq!(calls[0].status, ToolStatus::Succeeded);
            assert!(matches!(calls[1].status, ToolStatus::Failed(_)));
            let t = crate::theme::Theme::pure_black();
            for (call, intent, text) in [(&calls[0], "Update docs", edit), (&calls[1], "Check links", error.as_str())] {
                assert_eq!(call_headline(call).as_deref(), Some(intent));
                assert_eq!(output_badge(call, &t), Some(text_badge(text, &t)));
                assert_eq!(call.output.is_empty(), i == 0);
                assert_eq!(call.input.is_empty(), i == 0);
            }
            assert_eq!(output_badge(&calls[1], &t).unwrap().0, "~20k tok");
            assert_eq!(app.composer.read(cx).text(), DRAFT);
        });
        let mut observed = Vec::new();
        for (width, scale) in [(390., 1.), (320., 1.6)] {
            let _settings = crate::system::settings_fixture(scale, true, true);
            cx.simulate_resize(size(px(width), px(844.)));
            view.update(cx, |app, cx| {
                app.device = Some((width, 844.));
                cx.notify();
            });
            draw(cx);
            for (card, headline, badge) in [
                ("tool-change", "tool-headline-change", "tool-tokens-change"),
                ("tool-verify", "tool-headline-verify", "tool-tokens-verify"),
            ] {
                let row = cx.debug_bounds(card).unwrap();
                let label = cx.debug_bounds(headline).unwrap();
                let tokens = cx.debug_bounds(badge).unwrap();
                assert!(row.left() >= px(0.) && row.right() <= px(width));
                assert_eq!(tokens.right(), row.right());
                assert!(label.size.width > px(0.) && label.right() < tokens.left());
                observed.push((row.size, label.size, tokens.size));
            }
            let added = cx.debug_bounds("tool-added-change").unwrap();
            let removed = cx.debug_bounds("tool-removed-change").unwrap();
            assert!(cx.debug_bounds("tool-headline-change").unwrap().right() < added.left());
            assert!(added.right() < removed.left());
            assert!(removed.right() < cx.debug_bounds("tool-tokens-change").unwrap().left());
            assert!(cx.debug_bounds("tool-added-verify").is_none());
        }
        sizes.push(observed);
    }
    assert_eq!(sizes[0], sizes[1]);
    view.update(cx, |app, _| app.offline = true);
}

#[gpui::test]
fn continuity_tools_stop_only_unfinished_spinners_on_blocked_history(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        receive(app, tab, tool_preview("tool_start"), cx);
        let mut expected = app.session.transcript.clone();
        for call in &mut expected[3].tool_calls {
            call.status = ToolStatus::Unknown;
        }
        let mut lost = blocked("unknown_outcome");
        lost.failed_turn_id = Some(TURN.into());
        receive(app, tab, lost, cx);
        assert_eq!(app.session.transcript, expected);
        assert!(!app.needs_spinner_tick());
        assert_paused(app, Status::UnknownOutcome);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        app.offline = true;
    });
    draw(cx);
    assert!(cx.debug_bounds("tool-build").is_some());
    assert!(cx.debug_bounds("tool-tokens-build").is_none());
}

#[gpui::test]
fn hosted_clock_survives_unchanged_reads_but_not_another_turn(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        let mut running = active();
        let start = 1_735_689_600_750;
        running.active_turn_started_at_ms = Some(start);
        receive(app, tab, running, cx);
        assert_eq!(app.synced_turn_started_at_ms(tab, Some(1)), Some(start));
        relay(app, tab, row(), "delayed upload");
        let mut hit = active();
        hit.history = None;
        receive(app, tab, hit, cx);
        assert_eq!(app.synced_turn_started_at_ms(tab, None), Some(start));
        let mut next = active();
        next.active_turn_id = Some("77777777-a123-4123-8123-000000000003".into());
        receive(app, tab, next, cx);
        assert_eq!(app.synced_turn_started_at_ms(tab, Some(start)), None);
        receive(app, tab, ready(), cx);
        assert!(!app.session.is_processing);
        assert_eq!(app.synced_turn_started_at_ms(tab, None), None);
        app.offline = true;
    });
}

#[gpui::test]
fn hosted_refresh_keeps_a_recalled_video_separate_from_the_current_draft(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        let clip = SessionImage::new("video/webm", vec![0x1a, 0x45, 0xdf, 0xa3, 1]);
        assert!(app.session.stage_recalled_prompt(String::new(), vec![clip.clone()]));
        assert!(app.session.defer_voice_draft("earlier audio".into(), vec![clip.clone()]));
        assert!(!app.session.stage_recalled_prompt("not another withdrawal".into(), vec![]));
        receive(app, tab, ready(), cx);
        assert_eq!(app.session.recalled_attachment_count(), 2);
        assert_eq!(app.session.take_recalled_prompt(), Some((String::new(), vec![clip.clone()])));
        assert_eq!(app.session.take_recalled_prompt(), Some(("earlier audio".into(), vec![clip])));
        assert!(!app.session.owns_recall());
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        assert!(app.attach.pending.is_empty());
        app.offline = true;
    });
}

fn idle_computer() -> SyncedSession {
    let mut live = row();
    live.live = true;
    live
}

#[gpui::test]
fn idle_tool_review_pauses_before_send_and_keeps_the_editor(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let live = idle_computer();
        app.open_local_chat(live.clone(), Some(DRAFT.into()), cx);
        let tab = app.active_tab;
        app.account.as_mut().unwrap().api_base = jcode_mobile_core::cloud::DEFAULT_API_BASE.into();
        app.offline = false;
        let account = app.account.clone().unwrap();
        let photo = SessionImage::new("image/jpeg", vec![1, 2, 3]);
        app.attach.pending.push(photo.clone());
        // A live catalog row is not proof of a completed hosted turn.
        assert_paused(app, Status::Checking);
        assert!(app.begin_native_read(tab, &account).is_none());
        relay(app, tab, live.clone(), "last computer result");
        let read = app.begin_native_read(tab, &account).expect("check idle computer");
        assert!(app.begin_native_read(tab, &account).is_none());
        assert_paused(app, Status::Checking);
        app.send_draft(cx);
        let mut lost = blocked("unknown_outcome");
        lost.failed_turn_id = Some(TURN.into());
        app.finish_native_read(tab, read.reduce(lost.clone()), cx);
        for _ in 0..2 {
            relay(app, tab, live.clone(), "last computer result");
            app.acknowledge_local_delivery(cx);
            assert_paused(app, Status::UnknownOutcome);
            app.send_draft(cx);
            assert!(!app.send_local_voice("follow-up", &[], cx));
            assert_eq!(app.composer.read(cx).text(), DRAFT);
            assert_eq!(app.attach.pending, [photo.clone()]);
            assert_eq!(app.session.transcript.last().unwrap().text, "last computer result");
            assert!(app.session.error_banner.is_none());
            assert_eq!(app.debug_share_probe.submitted_count, 0);
            assert!(app.synced.chats[&tab].native.posted.is_empty());
        }
        app.offline = true;
        app.close_tab(tab, cx);
        assert!(app.synced.chats[&tab].native.snapshot.is_none(), "drop the grant");
        app.open_local_chat(live.clone(), Some("notification".into()), cx);
        assert_eq!(app.active_tab, tab);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        assert_eq!(app.attach.pending, [photo]);
        app.offline = false;
        // Neither closing the tab nor switching to the offline route makes
        // the last committed reply proof about the later unconfirmed tool.
        relay(app, tab, row(), "old computer result");
        let mut foreign = ready();
        foreign.tenant_id = "another-tenant".into();
        foreign.revision = Some("77777777-a123-4123-8123-000000000006".into());
        receive(app, tab, foreign, cx);
        assert_paused(app, Status::UnknownOutcome);
        receive(app, tab, ready(), cx);
        assert_paused(app, Status::UnknownOutcome);
        relay(app, tab, live, "reviewed on computer");
        receive(app, tab, ready(), cx);
        assert_paused(app, Status::UnknownOutcome);
        // A repeated blocked view can omit the optional revision. It must
        // not erase the earlier checkpoint, even after discarding the tab.
        let mut partial = lost.clone();
        partial.revision = None;
        receive(app, tab, partial, cx);
        assert_paused(app, Status::UnknownOutcome);
        receive(app, tab, ready(), cx);
        assert_paused(app, Status::UnknownOutcome);
        let mut same = ready();
        same.revision = Some(REV.to_ascii_uppercase());
        receive(app, tab, same, cx);
        assert_paused(app, Status::UnknownOutcome);
        lost.reason = Some("failed".into());
        receive(app, tab, lost, cx);
        assert_paused(app, Status::UnknownOutcome);
        // Only a new, verified turn restores the live route. No draft replay.
        let mut resumed = ready();
        resumed.revision = Some("77777777-a123-4123-8123-000000000003".into());
        receive(app, tab, resumed, cx);
        assert!(app.local_chat_ready(&app.session) && !app.native_text_ready());
        assert_eq!(app.session.transcript.last().unwrap().text, "reviewed on computer");
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        assert_eq!(app.debug_share_probe.submitted_count, 0);
        app.offline = true;
    });
}

#[gpui::test]
fn missing_review_revision_keeps_a_known_parent_but_allows_first_commit(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        let mut lost = blocked("unknown_outcome");
        lost.revision = None;
        lost.failed_turn_id = Some("77777777-a123-4123-8123-000000000000".into());
        receive(app, tab, lost.clone(), cx);
        assert_paused(app, Status::UnknownOutcome);
        receive(app, tab, ready(), cx);
        assert!(app.native_text_ready(), "no earlier checkpoint existed");
        receive(app, tab, active(), cx);
        lost.failed_turn_id = Some(TURN.into());
        receive(app, tab, lost, cx);
        assert_paused(app, Status::UnknownOutcome);
        let wire = app.synced.chats[&tab].native.snapshot.as_ref().unwrap();
        assert_eq!(wire.revision, None, "the gateway view must not be filled in");
        receive(app, tab, ready(), cx);
        assert_paused(app, Status::UnknownOutcome);
        // A later tool can also lose its result. Its own parent takes precedence.
        let mut later = blocked("unknown_outcome");
        later.failed_turn_id = Some("77777777-a123-4123-8123-000000000004".into());
        later.revision = Some("77777777-a123-4123-8123-000000000003".into());
        let mut stale = ready();
        stale.revision = later.revision.clone();
        receive(app, tab, later, cx);
        receive(app, tab, stale, cx);
        assert_paused(app, Status::UnknownOutcome);
        let mut resumed = ready();
        resumed.revision = Some("77777777-a123-4123-8123-000000000005".into());
        receive(app, tab, resumed, cx);
        assert!(app.native_text_ready());
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        assert_eq!(app.debug_share_probe.submitted_count, 0);
        app.offline = true;
    });
}

#[gpui::test]
fn idle_first_poll_cannot_erase_a_durable_serverless_hint(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.open_local_chat(idle_computer(), Some(DRAFT.into()), cx);
        let tab = app.active_tab;
        app.account.as_mut().unwrap().api_base = jcode_mobile_core::cloud::DEFAULT_API_BASE.into();
        app.offline = false;
        let mut missing = idle_computer();
        missing.runtime = None;
        relay(app, tab, missing, "last computer result");
        assert_paused(app, Status::Unavailable);
        assert!(app.begin_native_read(tab, &app.account.clone().unwrap()).is_none());
        relay(app, tab, idle_computer(), "last computer result");
        assert_paused(app, Status::Checking);
        receive(app, tab, blocked("unknown_outcome"), cx);
        assert_paused(app, Status::UnknownOutcome);
        app.offline = true;
    });
    draw(cx);
    assert!(cx.debug_bounds("pill-model").is_some(), "a check does not change the chat's route");
    tap(cx, "attach-photo");
    view.read_with(cx, |app, cx| {
        assert!(app.attach.menu, "the computer draft remains editable");
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        assert_eq!(app.debug_share_probe.submitted_count, 0);
    });
}

#[gpui::test]
fn idle_handoff_checks_the_actual_host_after_pending_delivery_settles(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        receive(app, tab, ready(), cx);
        let mut live = idle_computer();
        live.pending_delivery = Some(true);
        relay(app, tab, live.clone(), "hosted answer");
        receive(app, tab, ready(), cx);
        assert_paused(app, Status::Waiting);
        live.pending_delivery = Some(false);
        relay(app, tab, live.clone(), "hosted answer");
        assert_paused(app, Status::Checking);
        receive(app, tab, ready(), cx);
        live.host = Some("different computer".into());
        relay(app, tab, live, "hosted answer");
        assert_paused(app, Status::Checking);
        receive(app, tab, blocked("unknown_outcome"), cx);
        assert_paused(app, Status::UnknownOutcome);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        app.offline = true;
    });
}

#[gpui::test]
fn idle_observed_ordinary_failure_returns_only_to_the_live_computer(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        relay(app, tab, idle_computer(), "computer reply");
        receive(app, tab, active(), cx);
        assert_paused(app, Status::Working);
        let mut failure = blocked("failed");
        failure.failed_turn_id = Some(TURN.into());
        receive(app, tab, failure, cx);
        relay(app, tab, idle_computer(), "computer reply");
        assert!(app.local_chat_ready(&app.session) && !app.native_text_ready());
        assert!(!app.copy_available(&row()));
        assert_eq!(app.session.transcript.last().unwrap().text, "computer reply");
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        assert_eq!(app.debug_share_probe.submitted_count, 0);
        app.offline = true;
    });
}

#[gpui::test]
fn idle_tool_check_is_scoped_short_lived_and_never_projects_an_old_reply(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        let mut live = idle_computer();
        relay(app, tab, live.clone(), "newer computer reply");
        assert_paused(app, Status::Checking);
        receive(app, tab, ready(), cx);
        let account = app.account.clone().unwrap();
        for _ in 0..3 {
            relay(app, tab, live.clone(), "newer computer reply");
            assert!(app.native_status_for(&app.session).is_none());
            assert!(app.local_chat_ready(&app.session) && !app.copy_available(&live));
            assert!(app.begin_native_read(tab, &account).is_none());
            assert_eq!(app.session.transcript.last().unwrap().text, "newer computer reply");
        }
        app.synced.chats.get_mut(&tab).unwrap().native.verified.as_mut().unwrap().at = now_ms() - FRESH_MS;
        assert_paused(app, Status::Checking);
        let read = app.begin_native_read(tab, &account).unwrap();
        assert_eq!(read.known.as_ref().unwrap().cursor, ready().cursor, "conditional recheck");
        app.finish_native_read(tab, Err("connection lost".into()), cx);
        assert_paused(app, Status::Unavailable);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        let first = app.hosted_failed_since(tab).expect("failed idle read");
        relay(app, tab, live.clone(), "newer computer reply");
        assert_eq!(app.hosted_failed_since(tab), Some(first), "same route is still down");
        assert_paused(app, Status::Unavailable);
        live.host = Some("other computer".into());
        relay(app, tab, live.clone(), "newer computer reply");
        assert!(app.hosted_failed_since(tab).is_none(), "do not blame a new host");
        assert_paused(app, Status::Checking);
        receive(app, tab, ready(), cx);
        app.auth_generation += 1;
        assert_paused(app, Status::Checking);
        receive(app, tab, ready(), cx);
        // The idle validator must not stand in for history on a real handoff.
        relay(app, tab, row(), "computer offline");
        assert_paused(app, Status::Checking);
        let read = app.begin_native_read(tab, &account).unwrap();
        assert!(read.known.is_none());
        app.finish_native_read(tab, read.reduce(ready()), cx);
        assert!(app.native_text_ready());
        assert_eq!(app.session.transcript.last().unwrap().text, "hosted answer");
        app.offline = true;
    });
}

#[gpui::test]
fn idle_tool_check_does_not_strand_a_new_empty_computer_session(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let mut live = idle_computer();
        live.message_count = Some(0);
        app.open_local_chat(live.clone(), Some(DRAFT.into()), cx);
        let tab = app.active_tab;
        app.account.as_mut().unwrap().api_base = jcode_mobile_core::cloud::DEFAULT_API_BASE.into();
        app.offline = false;
        app.apply_local_tail(tab, Ok(Tail::metadata(live.clone())), None);
        assert_paused(app, Status::Checking);
        app.apply_local_poll(tab, Ok(SyncedTranscript { session: live.clone(), messages: vec![] }), None);
        assert!(app.local_chat_ready(&app.session) && !app.native_text_ready());
        assert!(app.begin_native_read(tab, &app.account.clone().unwrap()).is_none());
        let mut away = live.clone();
        away.live = false;
        app.apply_local_poll(tab, Ok(SyncedTranscript { session: away, messages: vec![] }), None);
        app.begin_native_read(tab, &app.account.clone().unwrap()).unwrap();
        app.finish_native_read(tab, Err("no checkpoint yet".into()), cx);
        assert_paused(app, Status::Unavailable);
        app.apply_local_poll(tab, Ok(SyncedTranscript { session: live.clone(), messages: vec![] }), None);
        assert!(app.local_chat_ready(&app.session), "no turn existed during the failed read");
        // Receipt polling can finish before another transcript ever arrives.
        app.synced.chats.get_mut(&tab).unwrap().outbox.seed_receipt(REV.into(), vec![]);
        app.apply_local_command(tab, Some(Ok(command("message", "done"))));
        assert!(app.hosted_failed_since(tab).is_none(), "the missing checkpoint predated this turn");
        assert_paused(app, Status::Checking);
        relay(app, tab, live, "not actually empty");
        assert_paused(app, Status::Checking);
        receive(app, tab, active(), cx);
        assert_paused(app, Status::Working);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        app.offline = true;
    });
}

#[gpui::test]
fn idle_rejection_drops_old_permission_and_keeps_the_photo_for_review(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    let photo = SessionImage::new("image/jpeg", vec![1, 2, 3]);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        relay(app, tab, idle_computer(), "computer reply");
        receive(app, tab, ready(), cx);
        assert!(app.local_chat_ready(&app.session));
        let account = app.account.clone().unwrap();
        app.synced.chats.get_mut(&tab).unwrap().outbox.seed_post("photo draft", vec![photo.clone()]);
        app.complete_local_submission(tab, &account, app.auth_generation, Ok(command("message", "queued")), cx);
        let mut refusal = command("message", "failed");
        refusal.error = Some("Not sent. A tool may have run.".into());
        app.apply_local_command(tab, Some(Ok(refusal)));
        assert!(!app.local_chat_ready(&app.session));
        assert!(app.synced.chats[&tab].native.snapshot.is_none(), "drop the grant after refusal");
        let mut lost = blocked("unknown_outcome");
        lost.revision = None;
        lost.failed_turn_id = Some(TURN.into());
        receive(app, tab, lost, cx);
        assert_paused(app, Status::UnknownOutcome);
        receive(app, tab, ready(), cx);
        assert_paused(app, Status::UnknownOutcome);
        assert_eq!(app.composer.read(cx).text(), DRAFT, "never overwrite a later edit");
        app.composer.update(cx, |input, cx| input.set_text("", cx));
        app.offline = true;
        cx.notify();
    });
    draw(cx);
    tap(cx, "review-computer-message");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "photo draft");
        assert_eq!(app.attach.pending, [photo]);
        assert_paused(app, Status::UnknownOutcome);
        assert_eq!(app.debug_share_probe.submitted_count, 0);
    });
}

#[gpui::test]
fn metadata_and_auth_must_still_own_the_ready_view(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        receive(app, tab, ready(), cx);
        assert!(app.native_text_ready() && app.copy_available(&row()));
        for (pending, busy, status) in [
            (Some(true), false, Status::Waiting),
            (None, false, Status::Unavailable),
            (Some(false), true, Status::Waiting),
        ] {
            let mut update = row();
            update.pending_delivery = pending;
            update.busy = busy;
            relay(app, tab, update, "obsolete");
            assert_paused(app, status);
        }
        relay(app, tab, row(), "obsolete");
        let copy = app.native_copy_check(&row()).unwrap();
        app.auth_generation += 1;
        assert_paused(app, Status::Checking);
        assert!(!copy.current(app));
        app.account.as_mut().unwrap().api_base = "https://fixture.invalid".into();
        assert_paused(app, Status::Unavailable);
        let account = app.account.clone().unwrap();
        assert!(app.begin_native_read(tab, &account).is_none());
        let mut missing = row();
        missing.runtime = None;
        relay(app, tab, missing.clone(), "obsolete");
        assert_paused(app, Status::Unavailable);
        assert!(!app.copy_available(&missing));
        app.send_draft(cx);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        assert!(!app.synced.submitting);
        app.offline = true;
    });
}

#[gpui::test]
fn stale_reads_and_wrong_session_history_do_not_replace_a_verified_page(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        receive(app, tab, ready(), cx);
        let known = app.synced.chats[&tab].native.snapshot.clone();
        let read = Read {
            id: SID.into(),
            known: known.clone(),
        };
        let mut wrong = ready();
        wrong.session_id = "session_other".into();
        assert!(read.reduce(wrong).is_err());
        let mut wrong = ready();
        wrong.tenant_id = "different-tenant".into();
        assert!(read.reduce(wrong).is_err());
        let mut wrong = ready();
        let Some(ApiEvent::History { session_id, .. }) = &mut wrong.history else {
            panic!()
        };
        *session_id = "session_other".into();
        assert!(read.reduce(wrong).is_err());
        let mut wrong = known.clone().unwrap();
        wrong.cursor = Some("f".repeat(64));
        assert!(read.reduce(wrong).is_err());
        receive(app, tab, known.unwrap(), cx);
        assert_eq!(app.session.transcript.len(), 2);
        app.synced
            .chats
            .get_mut(&tab)
            .unwrap()
            .native
            .verified
            .as_mut()
            .unwrap()
            .at = now_ms() - FRESH_MS;
        assert_paused(app, Status::Checking);
        receive(app, tab, ready(), cx);
        app.synced.chats.get_mut(&tab).unwrap().native.relay_at = Some(now_ms() + FRESH_MS);
        assert_paused(app, Status::Checking);
        let mut wrong = row();
        wrong.session_id = "session_other".into();
        relay(app, tab, wrong, "unrelated");
        assert_paused(app, Status::Unavailable);
        assert_eq!(app.session.transcript.last().unwrap().text, "hosted answer");
        assert_eq!(app.session.session_id.as_deref(), Some(SID));
        app.offline = true;
    });
}

#[gpui::test]
fn active_blocked_and_reconnect_keep_hosted_history_until_laptop_catchup(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        receive(app, tab, active(), cx);
        assert!(app.session.is_processing);
        assert_paused(app, Status::Working);
        for reason in ["legacy", "failed", "interrupted", "unsupported"] {
            receive(app, tab, blocked(reason), cx);
            assert_eq!(app.native_status_for(&app.session), Some(Status::Blocked));
            assert!(!app.local_chat_ready(&app.session) && app.copy_available(&row()));
        }
        receive(app, tab, blocked("handoff"), cx);
        assert_paused(app, Status::Unavailable);
        receive(app, tab, blocked("unknown_outcome"), cx);
        assert_paused(app, Status::UnknownOutcome);
        receive(app, tab, blocked("legacy"), cx);
        assert_paused(app, Status::UnknownOutcome);
        receive(app, tab, ready(), cx);
        assert_paused(app, Status::UnknownOutcome);
        let mut resumed = ready();
        resumed.revision = Some("77777777-a123-4123-8123-000000000003".into());
        receive(app, tab, resumed.clone(), cx);
        let mut live = row();
        live.live = true;
        relay(app, tab, live.clone(), "hosted answer");
        assert_paused(app, Status::Checking);
        receive(app, tab, resumed, cx);
        relay(app, tab, live.clone(), "older computer answer");
        assert_paused(app, Status::CatchingUp);
        assert_eq!(app.session.transcript.last().unwrap().text, "hosted answer");
        relay(app, tab, live, "hosted answer");
        assert!(app.native_status_for(&app.session).is_none());
        assert!(app.local_chat_ready(&app.session));
        assert_eq!(app.active_tab, tab);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        app.offline = true;
    });
}

fn reconnect_with_two_identical_turns(app: &mut MobileApp, cx: &mut Context<MobileApp>) -> (u64, SyncedSession) {
    let tab = open(app, cx);
    let mut hosted = ready();
    let Some(ApiEvent::History { messages, .. }) = &mut hosted.history else { panic!() };
    messages.extend_from_within(..);
    receive(app, tab, hosted.clone(), cx);
    let mut live = row();
    live.live = true;
    relay(app, tab, live.clone(), "hosted answer");
    receive(app, tab, hosted, cx);
    (tab, live)
}

#[gpui::test]
fn returning_computer_must_have_both_repeated_turns(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let (tab, mut live) = reconnect_with_two_identical_turns(app, cx);

        // A fresh heartbeat and one matching pair are still one turn short.
        relay(app, tab, live.clone(), "hosted answer");
        assert_eq!(app.session.transcript.len(), 4);
        assert_paused(app, Status::CatchingUp);

        live.message_count = Some(4);
        let messages = serde_json::from_value(json!([
            {"seq": 1, "role": "user", "text": "same text"}, {"seq": 2, "role": "assistant", "text": "hosted answer"},
            {"seq": 3, "role": "user", "text": "same text"}, {"seq": 4, "role": "assistant", "text": "hosted answer"}
        ]))
        .unwrap();
        app.apply_local_poll(tab, Ok(SyncedTranscript { session: live, messages }), None);
        assert!(app.native_status_for(&app.session).is_none());
        assert!(app.local_chat_ready(&app.session));
        assert_eq!(app.session.transcript.len(), 4);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        app.offline = true;
    });
}

#[gpui::test]
fn returning_computer_must_match_originals_behind_repeated_video_captions(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        let clip = |tag| SessionImage::new("video/webm", vec![0x1a, 0x45, 0xdf, 0xa3, tag]);
        let (first, latest) = (clip(1), clip(2));
        let mut hosted = ready();
        let Some(ApiEvent::History { messages, images, .. }) = &mut hosted.history else { panic!() };
        messages[0].content = "Video attached.".into();
        messages.extend_from_within(..);
        for (ordinal, video) in [&first, &latest].into_iter().enumerate() {
            let (media_type, data) = video.wire();
            images.push(serde_json::from_value(json!({
                "media_type": media_type, "data": data, "source": {"kind": "user_input"},
                "anchor": {"kind": "user_prompt", "ordinal": ordinal}
            })).unwrap());
        }
        let upload = |last: &[SessionImage]| {
            let mut session = row();
            session.live = true;
            session.message_count = Some(4);
            let images: Vec<_> = last.iter().map(|m| json!({"media_type": m.media_type, "data": m.wire().1})).collect();
            let messages = serde_json::from_value(json!([
                {"seq": 10, "role": "user", "text": "Video attached.",
                 "images": [{"media_type": first.media_type, "data": first.wire().1}]},
                {"seq": 11, "role": "assistant", "text": "hosted answer"},
                {"seq": 12, "role": "user", "text": "Video attached.", "images": images},
                {"seq": 13, "role": "assistant", "text": "hosted answer"}
            ])).unwrap();
            SyncedTranscript { session, messages }
        };
        let stale = upload(std::slice::from_ref(&first));
        receive(app, tab, hosted.clone(), cx);
        app.apply_local_poll(tab, Ok(stale.clone()), None);
        receive(app, tab, hosted, cx);

        // Both captions, replies and counts match, but the last clip is stale.
        app.apply_local_poll(tab, Ok(stale), None);
        assert_paused(app, Status::CatchingUp);
        assert_eq!(app.session.images_for(app.session.transcript[2].id), [latest.clone()]);

        // Neither an omitted clip, a JPEG sheet nor a partial group proves a mismatch.
        let sheet = SessionImage::new("image/jpeg", vec![0xff, 0xd8, 0xff, 0xd9]);
        for media in [vec![], vec![sheet], vec![first.clone(), latest.clone()]] {
            let SyncedTranscript { session, messages } = upload(&media);
            let tail = jcode_mobile_core::session::SyncedPages::default().prepend(messages, false);
            assert!(app.synced.chats[&tab].native.caught_up(&session, &app.session, Some(&tail)));
        }
        app.apply_local_poll(tab, Ok(upload(std::slice::from_ref(&latest))), None);
        assert!(app.local_chat_ready(&app.session));
        assert_eq!(app.session.images_for(12), [latest]);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        app.offline = true;
    });
}

#[test]
fn desktop_video_blocks_are_not_a_general_caption_rewrite() {
    let clip = SessionImage::new("video/webm", vec![0x1a, 0x45, 0xdf, 0xa3]);
    let one = std::slice::from_ref(&clip);
    assert!(same_prompt("[Attachment]", one, "[Video]", one));
    assert!(same_prompt("[Video]", one, "[Video]\n\n[Video]", one));
    assert!(same_prompt("check", one, "[Video]\n\ncheck", one));
    for text in ["[Video]\ncheck", "check\n\n[Video]", "[Video]\n\n[Video]\n\ncheck"] {
        assert!(!same_prompt("check", one, text, one));
    }
    assert!(!same_prompt("check", &[], "[Video]\n\ncheck", &[]));
    assert!(!same_prompt("check", one, "[Video]\n\ncheck", &[]));
    let with_file = |name| [clip.clone(), SessionImage::file(name, vec![1])];
    assert!(!same_prompt("check", &with_file("a"), "[Video]\n\ncheck", &with_file("b")));
}

#[gpui::test]
fn returning_computer_recognizes_desktop_video_blocks_only_with_matching_originals(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        let clip = |tag| SessionImage::new("video/webm", vec![0x1a, 0x45, 0xdf, 0xa3, tag]);
        let file = SessionImage::file("note.txt", b"hello".to_vec());
        let files = "\n\n[Attached files (JSON)]\n[{\"name\":\"note.txt\",\"text\":\"hello\"}]";
        let caption = "[Video]\n\nlook at the end";
        let mut hosted = ready();
        let Some(ApiEvent::History { messages, images, .. }) = &mut hosted.history else { panic!() };
        messages[0].content = format!("{caption}{files}");
        for item in [clip(1), clip(2)] {
            let (media_type, data) = item.wire();
            images.push(serde_json::from_value(json!({
                "media_type": media_type, "data": data, "source": {"kind": "user_input"},
                "anchor": {"kind": "user_prompt", "ordinal": 0}
            })).unwrap());
        }
        let upload = |text: &str, media: &[SessionImage]| {
            let mut session = row();
            session.live = true;
            let images: Vec<_> = media.iter().map(|m| json!({"media_type": m.media_type, "data": m.wire().1})).collect();
            let messages = serde_json::from_value(json!([
                {"seq": 10, "role": "user", "text": format!("{text}{files}"), "images": images},
                {"seq": 11, "role": "assistant", "text": "hosted answer"}
            ])).unwrap();
            SyncedTranscript { session, messages }
        };
        let wire = format!("[Video]\n\n[Video]\n\n<transcription>{caption}</transcription>");
        let clips = [clip(1), clip(2)];
        receive(app, tab, hosted.clone(), cx);
        app.apply_local_poll(tab, Ok(upload(&wire, &clips)), None);
        receive(app, tab, hosted, cx);
        assert_eq!(app.session.images_for(app.session.transcript[0].id), [clip(1), clip(2), file.clone()]);
        for (text, media) in [
            (wire.as_str(), vec![clip(2), clip(1)]),
            (wire.as_str(), vec![]),
            ("[Video]\n\n[Video]\n\nlook at the end", clips.to_vec()),
            ("look at the end\n\n[Video]\n\n[Video]", clips.to_vec()),
        ] {
            app.apply_local_poll(tab, Ok(upload(text, &media)), None);
            assert_paused(app, Status::CatchingUp);
        }
        app.apply_local_poll(tab, Ok(upload(&wire, &clips)), None);
        assert!(app.local_chat_ready(&app.session));
        assert_eq!(app.session.images_for(10), [clip(1), clip(2), file]);
        assert_eq!(app.session.transcript[0].text, wire, "do not rewrite the user's transcript");
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        app.offline = true;
    });
}

#[gpui::test]
fn paginated_computer_tail_respects_known_prompt_totals(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let (tab, mut live) = reconnect_with_two_identical_turns(app, cx);
        live.message_count = Some(66);
        let messages = serde_json::from_value(json!([
            {"seq": 64, "role": "user", "text": "same text"},
            {"seq": 65, "role": "assistant", "text": "hosted answer"}
        ]))
        .unwrap();
        let mut tail = jcode_mobile_core::session::SyncedPages::default().prepend(messages, true);
        let native = &app.synced.chats[&tab].native;
        for (count, caught_up) in [(Some(1), false), (Some(2), true), (None, true)] {
            tail.pages.prompt_count = count;
            assert_eq!(native.caught_up(&live, &app.session, Some(&tail)), caught_up);
        }
        app.offline = true;
    });
}

#[gpui::test]
fn tap_during_read_rechecks_revision_editor_voice_and_attachments(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        receive(app, tab, ready(), cx);
        let account = app.account.clone().unwrap();
        let read = app.begin_native_read(tab, &account).unwrap();
        app.send_draft(cx);
        app.send_draft(cx);
        assert_paused(app, Status::Sending);
        let mut changed = ready();
        changed.revision = Some(TURN.into());
        changed.cursor = Some("c".repeat(64));
        app.finish_native_read(tab, read.reduce(changed), cx);
        assert!(app.native_text_ready());
        let owner = pending(app, tab, Delivery::Preparing);
        assert!(!app.recheck_native_send(&owner, &ready(), DRAFT, cx));
        receive(app, tab, ready(), cx);
        let owner = pending(app, tab, Delivery::Preparing);
        app.attach.pending.push(SessionImage::new("image/jpeg", vec![1]));
        assert!(!app.recheck_native_send(&owner, &ready(), DRAFT, cx));
        app.send_draft(cx);
        assert_eq!(app.attach.pending.len(), 1);
        app.attach.pending.clear();
        assert!(!app.send_local_voice("voice", &[SessionImage::new("image/jpeg", vec![1])], cx));
        let owner = pending(app, tab, Delivery::Preparing);
        app.composer.update(cx, |input, cx| input.set_text("edited", cx));
        assert!(!app.recheck_native_send(&owner, &ready(), DRAFT, cx));
        assert_eq!(app.composer.read(cx).text(), "edited");
        assert!(!app.pending_computer_delivery(tab));
        assert!(app.synced.chats[&tab].native.posted.is_empty());
        app.offline = true;
    });
}

#[gpui::test]
fn slow_hosted_read_keeps_the_editor_and_only_its_result_clears_the_wait(cx: &mut gpui::TestAppContext) {
    use crate::app::connection_feedback::SLOW_AFTER;
    use gpui::{px, size};
    let _settings = crate::system::settings_fixture(1.6, true, true);
    let (view, cx) = mount(cx);
    cx.simulate_resize(size(px(320.), px(568.)));
    let (tx, rx) = futures::channel::oneshot::channel::<()>();
    let scroll = view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        let tab = open(app, cx);
        receive(app, tab, active(), cx);
        let account = app.account.clone().unwrap();
        let generation = app.auth_generation;
        let poll = app.synced.chats[&tab].poll_generation;
        let read = app.begin_native_read(tab, &account).unwrap();
        let mut next = active();
        next.history = None; // conditional hit, no page replacement
        let request = cx.background_spawn(async move {
            rx.await.unwrap();
            read.reduce(next)
        });
        app.offline = true;
        cx.spawn(async move |this, cx| {
            let result = observe_read(request, &this, cx, tab, &account, generation, poll).await;
            this.update(cx, |app, cx| {
                app.offline = false;
                app.finish_native_read(tab, result, cx);
                app.offline = true;
            }).unwrap();
        }).detach();
        app.transcript_scroll.clone()
    });
    draw(cx);
    let editor = cx.debug_bounds("composer-input").unwrap();
    let before = (scroll.bounds(), scroll.offset(), scroll.max_offset());
    cx.dispatcher.run_until_parked();
    cx.executor().advance_clock(SLOW_AFTER - Duration::from_millis(1));
    draw(cx);
    assert!(cx.debug_bounds("connection-status").is_none());
    cx.executor().advance_clock(Duration::from_millis(1));
    draw(cx);
    let status = cx.debug_bounds("connection-status").unwrap();
    assert!(!status.intersects(&editor));
    assert!(cx.debug_bounds("retry-connection").is_none());
    assert_eq!(cx.debug_bounds("composer-input"), Some(editor));
    assert_eq!((scroll.bounds(), scroll.offset(), scroll.max_offset()), before);
    tx.send(()).unwrap();
    cx.dispatcher.run_until_parked();
    draw(cx);
    assert!(cx.debug_bounds("connection-status").is_none());
    assert_eq!(cx.debug_bounds("composer-input"), Some(editor));
    assert_eq!((scroll.bounds(), scroll.offset(), scroll.max_offset()), before);
    view.read_with(cx, |app, cx| {
        assert!(app.session.is_processing);
        assert_eq!(app.session.transcript.last().unwrap().text, "hosted answer");
        assert_eq!(app.composer.read(cx).text(), DRAFT);
    });
}

#[gpui::test]
fn a_good_relay_poll_cannot_hide_a_failed_hosted_read(cx: &mut gpui::TestAppContext) {
    use crate::app::connection_feedback::Kind;
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        receive(app, tab, active(), cx);
        let account = app.account.clone().unwrap();
        let _read = app.begin_native_read(tab, &account).unwrap();
        app.finish_native_read(tab, Err("hosted read failed".into()), cx);
        relay(app, tab, row(), "stale laptop copy");
        assert_eq!(app.link_notice(tab, &app.session).unwrap().kind, Kind::Hosted);
        assert_eq!(app.delayed_activity(tab, &app.session), Some("Sync paused"));
        assert!(app.session.is_processing);
        assert_eq!(app.session.transcript.last().unwrap().text, "hosted answer");
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        let mut same = active();
        same.history = None;
        receive(app, tab, same, cx);
        assert_eq!(app.link_notice(tab, &app.session), None);
        assert_eq!(app.delayed_activity(tab, &app.session), None);
        assert!(app.session.is_processing);
        assert!(app.synced.chats[&tab].native.posted.is_empty());
        app.offline = true;
    });
}

#[gpui::test]
fn path_loss_revokes_preflight_but_not_a_posted_receipt(cx: &mut gpui::TestAppContext) {
    use crate::notify::PushEvent::NetworkUnavailable;
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        receive(app, tab, ready(), cx);
        let account = app.account.clone().unwrap();
        let copy = app.native_copy_check(&row()).unwrap();
        app.on_push(NetworkUnavailable(false), cx);
        assert!(copy.current(app), "duplicate path report is not a loss");
        app.on_push(NetworkUnavailable(true), cx);
        assert_paused(app, Status::Unavailable);
        app.on_push(NetworkUnavailable(false), cx);
        assert!(!copy.current(app), "a stale preflight cannot create a Cloud copy");
        assert!(app.native_copy_check(&row()).unwrap().current(app));

        let read = app.begin_native_read(tab, &account).unwrap();
        app.send_draft(cx);
        assert_paused(app, Status::Sending);
        app.on_push(NetworkUnavailable(true), cx);
        app.on_push(NetworkUnavailable(false), cx);
        app.finish_native_read(tab, read.reduce(ready()), cx);
        assert!(app.native_text_ready());
        assert!(!app.pending_computer_delivery(tab));

        let owner = pending(app, tab, Delivery::Preparing);
        app.on_push(NetworkUnavailable(true), cx);
        app.on_push(NetworkUnavailable(false), cx);
        app.send_draft(cx);
        assert!(!app.recheck_native_send(&owner, &ready(), DRAFT, cx));
        assert!(app.synced.chats[&tab].native.posted.is_empty());
        assert_eq!(app.composer.read(cx).text(), DRAFT);

        let owner = pending(app, tab, Delivery::Posting(TURN.into()));
        app.on_push(NetworkUnavailable(true), cx);
        assert!(app.finish_native_send(&owner, TURN, SendOutcome::Uncertain, cx));
        app.on_push(NetworkUnavailable(false), cx);
        assert_paused(app, Status::Uncertain);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        receive(app, tab, active(), cx);
        assert!(!app.pending_computer_delivery(tab));
        assert!(app.composer.read(cx).text().is_empty());
        app.offline = true;
    });
}

#[gpui::test]
fn lost_response_is_not_resolved_by_text_failure_or_an_unrelated_revision(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        receive(app, tab, ready(), cx);
        let owner = pending(app, tab, Delivery::Posting(TURN.into()));
        assert!(!app.finish_native_send(&owner, REV, SendOutcome::Accepted, cx));
        assert!(app.finish_native_send(&owner, TURN, SendOutcome::Uncertain, cx));
        receive(app, tab, ready(), cx);
        assert_paused(app, Status::Uncertain);
        let mut failure = blocked("failed");
        failure.failed_turn_id = Some(TURN.into());
        receive(app, tab, failure.clone(), cx);
        assert_paused(app, Status::Failed);
        failure.reason = Some("unknown_outcome".into());
        receive(app, tab, failure, cx);
        assert_paused(app, Status::UnknownOutcome);
        app.acknowledge_local_delivery(cx);
        assert!(app.pending_computer_delivery(tab));
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        receive(app, tab, active(), cx);
        assert_paused(app, Status::Working);
        assert!(!app.pending_computer_delivery(tab));
        assert!(app.composer.read(cx).text().is_empty());
        app.offline = true;
    });
}

#[gpui::test]
fn close_reopen_keeps_unconfirmed_work_and_does_not_clear_retyped_text(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    let tab = view.update(cx, |app, cx| {
        let tab = open(app, cx);
        receive(app, tab, ready(), cx);
        let owner = pending(app, tab, Delivery::Posting(TURN.into()));
        app.offline = true;
        app.close_tab(tab, cx);
        assert!(app.synced.chats[&tab].native.snapshot.is_none());
        app.open_local_chat(row(), Some("notification".into()), cx);
        assert_eq!(app.active_tab, tab);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        assert!(!app.finish_native_send(&owner, TURN, SendOutcome::Accepted, cx));
        assert_paused(app, Status::Uncertain);
        app.composer.update(cx, |input, cx| input.set_text("new message", cx));
        tab
    });
    view.update(cx, |app, cx| {
        app.composer.update(cx, |input, cx| input.set_text(DRAFT, cx))
    });
    view.update(cx, |app, cx| {
        relay(app, tab, row(), "stale");
        app.offline = false;
        let mut committed = ready();
        committed.revision = Some(TURN.into());
        receive(app, tab, committed, cx);
        assert!(!app.pending_computer_delivery(tab));
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        app.offline = true;
    });
}

#[gpui::test]
fn parked_receipt_does_not_touch_the_active_draft_or_navigate(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let sibling = app.active_tab;
        let tab = open(app, cx);
        receive(app, tab, ready(), cx);
        let copy = app.native_copy_check(&row()).unwrap();
        let owner = pending(app, tab, Delivery::Posting(TURN.into()));
        app.offline = true;
        app.focus_tab(sibling, cx);
        app.composer.update(cx, |input, cx| input.set_text("sibling draft", cx));
        app.offline = false;
        assert!(!copy.current(app));
        assert!(app.finish_native_send(&owner, TURN, SendOutcome::Accepted, cx));
        receive(app, tab, ready(), cx);
        assert!(app.pending_computer_delivery(tab));
        assert!(!app.copy_available(&row()));
        assert_eq!(app.composer.read(cx).text(), "sibling draft");
        let parked = app.parked.iter().find(|p| p.id == tab).unwrap();
        assert!(parked.preview_composer.read(cx).text().is_empty());
        assert_eq!(app.native_status_for(&parked.session), Some(Status::Confirming));
        let mut committed = ready();
        committed.revision = Some(TURN.into());
        receive(app, tab, committed, cx);
        assert!(!app.pending_computer_delivery(tab));
        assert_eq!(app.active_tab, sibling);
        app.offline = true;
    });
}

#[gpui::test]
fn cloud_copy_is_separate_and_stale_inventory_cannot_release_pending_work(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        receive(app, tab, ready(), cx);
        let copy = app.native_copy_check(&row()).unwrap();
        assert!(copy.current(app) && copy.matches(&ready()));
        assert!(!copy.matches(&active()));
        let mut changed = ready();
        changed.provider = Some("anthropic".into());
        assert!(!copy.matches(&changed));
        app.synced.commands.push(command("message", "running"));
        assert_paused(app, Status::Waiting);
        app.synced.commands.clear();
        app.record_cloud_transfer(&row(), "copy prompt");
        assert!(!copy.current(app));
        assert_paused(app, Status::Waiting);
        let account = app.account.clone().unwrap();
        let generation = app.auth_generation;
        app.offline = true;
        app.complete_synced_transfer(&account, generation, Ok(command("transfer", "queued")), cx);
        app.synced.polling = Some(REV.into());
        app.complete_synced_commands(&account, generation, app.synced.refresh_epoch, Ok(vec![]), cx);
        assert_paused(app, Status::Waiting);
        assert!(app.complete_transfer_poll(&account, generation, REV, SID, Ok(command("transfer", "done")), cx));
        assert_eq!(app.active_tab, tab);
        assert_eq!(app.session.session_id.as_deref(), Some(SID));
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        assert!(app.connection.is_none() && app.synced.polling.is_none());
    });
}

#[gpui::test]
fn computer_receipt_survives_close_and_invalidates_a_native_preflight(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        receive(app, tab, ready(), cx);
        let owner = pending(app, tab, Delivery::Preparing);
        app.synced
            .chats
            .get_mut(&tab)
            .unwrap()
            .outbox
            .seed_receipt(REV.into(), vec![SessionImage::new("image/jpeg", vec![2])]);
        assert!(!app.recheck_native_send(&owner, &ready(), DRAFT, cx));
        assert_paused(app, Status::Waiting);
        app.offline = true;
        app.close_tab(tab, cx);
        app.open_local_chat(row(), Some("later draft".into()), cx);
        assert_eq!(app.active_tab, tab);
        relay(app, tab, row(), "obsolete");
        app.offline = false;
        receive(app, tab, ready(), cx);
        let mut wrong = command("message", "done");
        wrong.command_id = TURN.into();
        for result in [
            Ok(wrong),
            Ok(command("transfer", "done")),
            Err(mobile_sync::ReadFailure::Unreachable),
            Ok(command("message", "running")),
        ] {
            app.apply_local_command(tab, Some(result));
            assert_paused(app, Status::Waiting);
            let queue = &app.synced.chats[&tab].outbox;
            assert_eq!(queue.pending(), Some(REV));
            assert_eq!(queue.receipt_images(), 1);
        }
        app.apply_local_command(tab, Some(Ok(command("message", "done"))));
        assert!(app.native_text_ready());
        assert_eq!(app.synced.chats[&tab].outbox.receipt_images(), 0);
        assert_eq!(app.composer.read(cx).text(), "later draft");
        app.offline = true;
    });
}

#[gpui::test]
fn hosting_mid_queue_retains_followups_for_explicit_review(cx: &mut gpui::TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let tab = open(app, cx);
        let mut live = row();
        live.live = true;
        live.busy = true;
        relay(app, tab, live, "desktop started");
        let queue = &mut app.synced.chats.get_mut(&tab).unwrap().outbox;
        queue.seed_post("same text", vec![]);
        queue.seed_post("keep this follow-up", vec![]);
        receive(app, tab, active(), cx);
        assert_paused(app, Status::Waiting);
        // Even if the catalog still says live, the queued follow-up must not
        // escape onto the wire after joining an active gateway turn.
        app.account.as_mut().unwrap().api_base = "http://127.0.0.1:1/v1".into();
        let account = app.account.clone().unwrap();
        app.complete_local_submission(tab, &account, app.auth_generation, Ok(command("message", "queued")), cx);
        assert_eq!(app.synced.chats[&tab].outbox.outstanding(), 1);
        assert_eq!(app.synced.chats[&tab].outbox.pending(), Some(REV));
        assert_eq!(app.debug_share_probe.submitted_count, 0);
        app.offline = true;
        app.composer.update(cx, |input, cx| input.set_text("", cx));
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("computer-queued-0").is_some());
    view.update(cx, |app, cx| {
        let tab = app.active_tab;
        app.apply_local_command(tab, Some(Ok(command("message", "done"))));
        assert_eq!(app.synced.chats[&tab].outbox.outstanding(), 0);
        assert_paused(app, Status::Waiting);
        cx.notify();
    });
    tap(cx, "review-computer-message");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "keep this follow-up");
        assert!(!app.pending_computer_delivery(app.active_tab));
        assert_eq!(app.debug_share_probe.submitted_count, 0);
    });
}

/// Opt-in companion to the isolated Worker + gateway + synthetic desktop
/// fixture. The dev-only core hook pins both HTTP origins to numeric loopback.
#[cfg(all(debug_assertions, target_os = "linux"))]
#[gpui::test]
#[ignore = "requires the synthetic continuity gateway and relay loopback fixture"]
fn native_continuity_loopback(cx: &mut gpui::TestAppContext) {
    use std::io::Write as _;
    let account = continuity::install_test_loopback().expect("synthetic loopback account");
    let id = std::env::var("JCODE_CONTINUITY_SESSION_ID").unwrap();
    let expected_active = std::env::var("JCODE_CONTINUITY_ACTIVE_ID").ok();
    let prompt = std::env::var("JCODE_CONTINUITY_PROMPT").unwrap();
    assert!(continuity::eligible(&account));
    cx.executor().allow_parking();
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.account = Some(account);
        app.offline = false;
        app.open_external_session(id.clone(), None, cx);
    });
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut active = None;
    let mut original = None;
    let mut sent = false;
    loop {
        cx.dispatcher.run_until_parked();
        // GPUI's headless dispatcher has no display link. Render the closing
        // external-lookup drawer until its last input mask has gone away.
        if view.read_with(cx, |app, _| !app.drawer_open && app.drawer_t > 0.) {
            draw(cx);
        }
        let (status, turn, revision, posted, desktop_prompt, phone_prompt, answer) = view.read_with(cx, |app, _| {
            let session = &app.session;
            let chat = app.synced.chats.get(&app.active_tab);
            let native = chat.map(|chat| &chat.native);
            let snapshot = native.and_then(|n| n.snapshot.as_ref());
            if let Some(chat) = chat {
                assert_eq!(session.session_id.as_ref(), Some(&id));
                assert_eq!(*original.get_or_insert(app.active_tab), app.active_tab);
                assert!(app.connection.is_none() && app.auto_send.is_none());
                assert_eq!(app.tab_order.len(), 2);
                assert!(!app.local_chat_cloud_failover(session));
                assert!(!app.synced.submitting && !app.local_transfer_in_flight(&id));
                if chat.session.live && snapshot.is_some() {
                    assert!(!app.local_chat_ready(session));
                }
            }
            let has = |role, text: &str| {
                session
                    .transcript
                    .iter()
                    .any(|row| row.role == role && row.text.trim() == text)
            };
            (
                app.native_status_for(session),
                snapshot.and_then(|s| s.active_turn_id.clone()),
                snapshot.and_then(|s| s.revision.clone()),
                native.map(|n| n.posted.clone()).unwrap_or_default(),
                has(Role::User, "Inspect the workspace"),
                has(Role::User, prompt.trim()),
                session
                    .transcript
                    .last()
                    .is_some_and(|e| e.role == Role::Assistant && e.text.trim() == "done"),
            )
        });
        if active.is_none()
            && let Some(turn) = turn
            && desktop_prompt
        {
            if let Some(expected) = &expected_active {
                assert_eq!(&turn, expected);
            }
            assert_eq!(status, Some(Status::Working));
            draw(cx);
            assert!(cx.debug_bounds("composer-connection-status").is_some());
            active = Some(turn);
            println!("JCODE_CONTINUITY_ACTIVE");
            std::io::stdout().flush().unwrap();
        }
        assert!(posted.len() <= 1, "a tap cannot be retried");
        if !sent
            && active.is_some()
            && status == Some(Status::Ready)
            && revision == active
            && answer
            && view.read_with(cx, |app, _| !app.drawer_open && app.drawer_t == 0.)
        {
            view.update(cx, |app, cx| {
                assert!(app.computer_session(app.active_tab).unwrap().offline_for_native());
                assert!(app.local_chat_ready(&app.session));
                app.composer.update(cx, |input, cx| input.set_text(prompt.clone(), cx));
                cx.notify();
            });
            println!("JCODE_CONTINUITY_READY");
            std::io::stdout().flush().unwrap();
            tap(cx, "send");
            view.read_with(cx, |app, _| {
                let native = &app.synced.chats[&app.active_tab].native;
                assert!(
                    native.pending() || !native.posted.is_empty(),
                    "tap did not dispatch: status={:?}, drawer_open={}, drawer_t={}",
                    app.native_status_for(&app.session),
                    app.drawer_open,
                    app.drawer_t
                );
            });
            sent = true;
        } else if sent
            && status == Some(Status::Ready)
            && phone_prompt
            && desktop_prompt
            && answer
            && let [turn] = &posted[..]
            && revision.as_ref() == Some(turn)
        {
            draw(cx);
            view.update(cx, |app, cx| {
                assert!(app.composer.read(cx).text().is_empty());
                assert!(!app.pending_computer_delivery(app.active_tab));
                app.offline = true;
                app.auth_generation += 1;
            });
            println!("JCODE_CONTINUITY_COMMITTED {turn}");
            std::io::stdout().flush().unwrap();
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out: status={status:?}, active_seen={}, sent={sent}, posted={}, desktop_prompt={desktop_prompt}, phone_prompt={phone_prompt}, answer={answer}",
            active.is_some(),
            posted.len()
        );
        // The relay expires presence in wall time. Drive only GPUI's simulated
        // timer here, never the command or history reducers directly.
        let tick = Duration::from_millis(50);
        std::thread::sleep(tick);
        cx.executor().advance_clock(tick);
    }
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.dispatcher.run_until_parked();
    cx.executor().forbid_parking();
}
