use super::*;
use crate::app::{self, lifecycle_coverage::fixture_app};
use jcode_mobile_core::session::Role;

#[path = "synced_chat_swipe_tests.rs"]
mod swipe_tests;

#[path = "synced_chat_latency_tests.rs"]
mod latency_tests;

#[path = "synced_chat_more_tests.rs"]
mod more_tests;

#[path = "synced_chat_photo_tests.rs"]
mod photo_tests;

fn live() -> SyncedSession {
    serde_json::from_value(serde_json::json!({"session_id":"local-chat","source":"local","title":"Computer task","live":true,"busy":false})).unwrap()
}

#[gpui::test]
fn simulator_keyboard_keeps_pending_prompt_below_intent_and_above_editor(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount, tap};
    use gpui::{Focusable, px};
    let _settings = crate::system::settings_fixture(1.6, true, true);
    let (view, cx) = mount(cx);
    cx.simulate_resize(gpui::size(px(320.), px(660.)));
    let composer = view.update(cx, |app, cx| {
        app.device = Some((320., 660.));
        let local = serde_json::from_value(serde_json::json!({
            "session_id":"queued", "source":"local", "live":true, "busy":true,
            "todo_plan":{"user_intention":"Check the keyboard and queued prompt on a narrow phone"},
            "todos":[{"id":"1", "status":"in_progress", "content":"Verify progress", "priority":"high"}],
            "todo_progress":{"done":5005,"total":5027}
        })).unwrap();
        app.open_local_chat(local, None, cx);
        app.session.phase = ConnectionPhase::Connected;
        app.follow = true;
        app.synced.chats.get_mut(&app.active_tab).unwrap().outbox.seed_post("Review tap targets", vec![]);
        app.composer.clone()
    });
    cx.update(|window, cx| window.focus(&composer.focus_handle(cx), cx));
    draw(cx);
    draw(cx);
    let keyboard = cx.debug_bounds("sim-keyboard").unwrap();
    let board = cx.debug_bounds("pinned-todos").unwrap();
    let intent = cx.debug_bounds("pinned-todo-intention").unwrap();
    let count = cx.debug_bounds("pinned-todo-count").unwrap();
    let queued = cx.debug_bounds("computer-sending-0").unwrap();
    let input = cx.debug_bounds("chat-composer").unwrap();
    assert!(intent.right() <= count.left() && count.right() <= board.right());
    assert!(board.bottom() <= queued.top(), "{board:?} obscures {queued:?}");
    assert!(queued.bottom() <= input.top() && input.bottom() <= keyboard.top() + px(1.),
        "queue {queued:?}, editor {input:?}, keyboard {keyboard:?}");
    tap(cx, "pinned-todo-chevron");
    draw(cx);
    draw(cx);
    assert!(cx.debug_bounds("sim-keyboard").is_none());
    assert!(cx.debug_bounds("pinned-todo-window").is_some());
    assert!(cx.debug_bounds("computer-sending-0").is_some());
}

#[gpui::test]
fn queued_phone_cards_distinguish_sends_before_first_history(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount};
    use gpui::px;
    let (view, cx) = mount(cx);
    cx.simulate_resize(gpui::size(px(320.), px(640.)));
    view.update(cx, |app, cx| {
        app.device = Some((320., 640.));
        app.open_local_chat(live(), None, cx);
        let queue = &mut app.synced.chats.get_mut(&app.active_tab).unwrap().outbox;
        queue.seed_receipt(command("queued").command_id, vec![]);
        queue.seed_post(&"very long dictation 👩🏽‍💻\n".repeat(500), vec![]);
        queue.seed_post("Another follow-up", vec![]);
        cx.notify();
    });
    draw(cx);
    let mut bottom = px(0.);
    for (id, badge, body) in [
        ("computer-queued-0", "queue-number-1", "queue-body-1"),
        ("computer-sending-1", "queue-number-2", "queue-body-2"),
        ("computer-queued-2", "queue-number-3", "queue-body-3"),
    ] {
        let row = cx.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        let number = cx.debug_bounds(badge).unwrap();
        let text = cx.debug_bounds(body).unwrap();
        assert!(row.left() >= px(6.) && row.right() <= px(314.), "{row:?}");
        assert!(number.is_contained_within(&row) && text.is_contained_within(&row));
        assert!(number.right() < text.left() && text.left() >= px(30.));
        assert!(row.top() >= bottom && row.size.height > px(20.) && row.size.height < px(100.));
        bottom = row.bottom();
    }
    assert!(bottom <= cx.debug_bounds("chat-composer").unwrap().top());
    view.read_with(cx, |app, _| assert!(app.session.transcript.is_empty()));
}

#[gpui::test]
fn auto_account_completion_does_not_wait_for_a_user_prompt_echo(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount};
    let (view, cx) = mount(cx);
    let tab = view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        app.apply_local_poll(tab, snapshot(true, false, "Previous reply"), None);
        let queue = &mut app.synced.chats.get_mut(&tab).unwrap().outbox;
        queue.seed_post("/model auto-account", vec![]);
        let owner = app.account.clone().unwrap();
        app.complete_local_submission(tab, &owner, app.auth_generation, Ok(command("queued")), cx);
        tab
    });
    draw(cx);
    assert!(cx.debug_bounds("computer-queued-0").is_some());
    view.update(cx, |app, cx| {
        app.apply_local_poll(tab, snapshot(true, false, "Previous reply"), Some(Ok(command("done"))));
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("computer-queued-0").is_none());
    assert!(cx.debug_bounds("computer-sent-0").is_none());
    view.update(cx, |app, cx| {
        let owner = app.account.clone().unwrap();
        for text in ["  /model auto-account\n", "/model auto-account is a command"] {
            app.synced.chats.get_mut(&tab).unwrap().outbox.seed_post(text, vec![]);
            app.complete_local_submission(tab, &owner, app.auth_generation, Ok(command("done")), cx);
        }
    });
    draw(cx);
    assert!(cx.debug_bounds("computer-sent-0").is_some(), "ordinary prose waits for its echo");
    assert!(cx.debug_bounds("computer-sent-1").is_none());
}

#[gpui::test]
fn queued_phone_cards_survive_done_until_the_actual_echo(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount};
    let (view, cx) = mount(cx);
    let tab = view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        app.apply_local_poll(tab, snapshot(true, true, "Answer"), None);
        let q = &mut app.synced.chats.get_mut(&tab).unwrap().outbox;
        q.observe_history(&app.session);
        q.seed_post("Question", vec![]);
        let account = app.account.clone().unwrap();
        app.complete_local_submission(tab, &account, app.auth_generation, Ok(command("queued")), cx);
        app.apply_local_poll(tab, snapshot(true, true, "Answer"), Some(Ok(command("done"))));
        assert!(!app.synced.chats[&tab].outbox.retained());
        cx.notify();
        tab
    });
    draw(cx);
    assert!(cx.debug_bounds("computer-queued-0").is_none());
    assert!(cx.debug_bounds("computer-sent-0").is_some());
    view.update(cx, |app, cx| {
        let mut history = snapshot(true, true, "Answer").unwrap();
        history.messages.push(serde_json::from_value(serde_json::json!({
            "seq": 9, "role": "system", "text": "Question"
        })).unwrap());
        app.apply_local_poll(tab, Ok(history), None);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("computer-sent-0").is_some());
    view.update(cx, |app, cx| {
        let mut history = snapshot(true, true, "Answer").unwrap();
        history.messages.push(serde_json::from_value(serde_json::json!({
            "seq": 10, "role": "user", "text": "<transcription>Question</transcription>"
        })).unwrap());
        app.apply_local_poll(tab, Ok(history), None);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("entry-10").is_some());
    assert!(cx.debug_bounds("computer-sent-0").is_none());
    assert!(cx.debug_bounds("queue-number-1").is_none());
}

#[gpui::test]
fn combined_computer_echo_retires_only_delivered_cards(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount};
    for receipt_first in [true, false] {
        let (view, cx) = mount(cx);
        let tab = view.update(cx, |app, cx| {
            app.open_local_chat(live(), None, cx);
            let tab = app.active_tab;
            let account = app.account.clone().unwrap();
            app.apply_local_poll(tab, snapshot(true, true, "Checking"), None);
            for (i, text) in ["North pier", "South pier"].into_iter().enumerate() {
                let q = &mut app.synced.chats.get_mut(&tab).unwrap().outbox;
                q.observe_history(&app.session);
                q.seed_post(text, vec![]);
                // A later POST can finish before the first receipt read.
                let mut result = command(if !receipt_first && i == 0 { "queued" } else { "done" });
                if i == 1 { result.command_id = "12345678-1234-1234-1234-123456789abd".into(); }
                app.complete_local_submission(tab, &account, app.auth_generation, Ok(result), cx);
            }
            tab
        });
        draw(cx);
        assert!(cx.debug_bounds("queue-number-2").is_some());
        view.update(cx, |app, cx| {
            let mut history = snapshot(true, true, "Checking").unwrap();
            history.messages.push(serde_json::from_value(serde_json::json!({
                "seq": 9, "role": "user", "text": "North pier\n\nSouth pier"
            })).unwrap());
            // A later prompt must not prevent, or be cleared by, this echo.
            history.messages.push(serde_json::from_value(serde_json::json!({
                "seq": 10, "role": "user", "text": "Which ferry?"
            })).unwrap());
            app.apply_local_poll(tab, Ok(history), None);
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("entry-9").is_some());
        assert!(cx.debug_bounds("queue-number-1").is_none());
        view.update(cx, |app, cx| {
            assert_eq!(app.synced.chats[&tab].outbox.outstanding(), usize::from(!receipt_first));
            if !receipt_first { app.apply_local_command(tab, Some(Ok(command("done")))); }
            assert_eq!(app.debug_share_probe.submitted_count, 0);
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("queue-number-1").is_none());
    }
}

#[gpui::test]
fn combined_echo_never_consumes_unsent_or_unrelated_input(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount};
    let (view, cx) = mount(cx);
    let tab = view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        let account = app.account.clone().unwrap();
        app.apply_local_poll(tab, snapshot(true, true, "Checking"), None);
        // One multiline send is different from two consecutive corrections.
        for text in ["First\n\nSecond", "First", "Second", "Second"] {
            app.synced.chats.get_mut(&tab).unwrap().outbox.seed_post(text, vec![]);
            app.complete_local_submission(tab, &account, app.auth_generation, Ok(command("done")), cx);
        }
        let q = &mut app.synced.chats.get_mut(&tab).unwrap().outbox;
        q.seed_post("Third", vec![]);
        q.seed_post("Not sent", vec![]);
        tab
    });
    let mut history = snapshot(true, true, "Checking").unwrap();
    for (seq, text, count) in [
        (9, "First\n\nSecond", 5), // The single exact match wins.
        (10, "First\n\nThird", 5), // Can't skip a send in the middle.
        (11, "Second\n\nThird, with more text", 5),
        (12, "Third\n\nNot sent", 5), // Q2 has not left this phone.
        (13, "First\n\nSecond", 3),
        (14, "Second\n\nThird", 1), // Includes the in-flight POST.
    ] {
        history.messages.push(serde_json::from_value(serde_json::json!({
            "seq": seq, "role": "user", "text": text
        })).unwrap());
        view.update(cx, |app, cx| {
            app.apply_local_poll(tab, Ok(history.clone()), None);
            assert_eq!(app.synced.chats[&tab].outbox.outstanding(), 2);
            cx.notify();
        });
        draw(cx);
        let numbers = ["queue-number-1", "queue-number-2", "queue-number-3",
                       "queue-number-4", "queue-number-5", "queue-number-6"];
        for (i, selector) in numbers.into_iter().enumerate() {
            assert_eq!(cx.debug_bounds(selector).is_some(), i < count, "seq {seq}: {selector}");
        }
        assert!(cx.debug_bounds("computer-queued-1").is_some());
    }
}

#[gpui::test]
fn queued_phone_cards_match_wrapped_echo_once_and_restore_failure(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount, tap};
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        app.apply_local_poll(tab, snapshot(true, false, "Previous answer"), None);
        let queue = &mut app.synced.chats.get_mut(&tab).unwrap().outbox;
        // Seeding bypasses the POST, including its pre-send baseline.
        queue.observe_history(&app.session);
        queue.seed_post("Question", vec![]);
        let account = app.account.clone().unwrap();
        app.complete_local_submission(tab, &account, app.auth_generation, Ok(command("queued")), cx);
        app.synced.chats.get_mut(&tab).unwrap().outbox.seed_post("Question", vec![]);
        // The historical copy is not evidence that either new send arrived.
        app.apply_local_poll(tab, snapshot(true, false, "Previous answer"), None);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("computer-queued-0").is_some());
    assert!(cx.debug_bounds("computer-sending-1").is_some());
    view.update(cx, |app, cx| {
        let tab = app.active_tab;
        let mut history = snapshot(true, true, "Previous answer").unwrap();
        history.messages.push(serde_json::from_value(serde_json::json!({
            "seq": 9, "role": "user", "text": "<transcription>Question</transcription>"
        })).unwrap());
        app.apply_local_poll(tab, Ok(history), None);
        assert_eq!(app.synced.chats[&tab].outbox.outstanding(), 2);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("computer-queued-0").is_none());
    assert!(cx.debug_bounds("computer-sending-1").is_some());
    view.update(cx, |app, cx| {
        let tab = app.active_tab;
        app.apply_local_command(tab, Some(Ok(command("done"))));
        let account = app.account.clone().unwrap();
        app.complete_local_submission(tab, &account, app.auth_generation,
            Err(mobile_sync::SubmissionError::Rejected("Not sent".into())), cx);
    });
    draw(cx);
    assert!(cx.debug_bounds("computer-sending-0").is_none());
    tap(cx, "review-computer-message");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "Question");
        assert!(!app.synced.chats[&app.active_tab].outbox.retained());
        assert_eq!(app.debug_share_probe.submitted_count, 0);
    });
}

#[gpui::test]
fn startup_local_first_success_claims_lazy_cloud_identity_without_polling(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(app::init);
    let (view, cx) = cx.add_window_view(fixture_app);
    view.update(cx, |app, cx| {
        let account = app.account.clone().unwrap();
        app.adopt_account(account.clone(), cx);
        let origin = app.active_tab;
        let generation = app.auth_generation;
        let mut placeholder = SessionState::default();
        placeholder.session_id = Some("local-chat".into());
        let tab = app.seed_startup_tab(placeholder, cx).unwrap();
        let mut archived = live();
        archived.session_id = "archive".into();
        archived.live = false;
        let mut cloud = live();
        cloud.session_id = "cloud-only".into();
        cloud.source = "cloud".into();
        let mut second = live();
        second.session_id = "another-computer".into();
        app.complete_synced_refresh(&account, generation, Err("network".into()), cx);
        assert!(app.synced.startup_list_pending);
        app.complete_synced_refresh(
            &account,
            generation,
            Ok((
                vec![live(), archived, cloud, second],
                Err("commands unavailable".into()),
            )),
            cx,
        );
        assert_eq!(app.active_tab, origin);
        assert_eq!(app.tab_order.len(), 3);
        assert_eq!(app.synced.chats.len(), 2);
        assert!(app.synced.chats.values().all(|c| c.poll_generation == 0));
        assert_eq!(
            app.tab_session(tab).unwrap().session_title.as_deref(),
            Some("Computer task")
        );
        app.offline = false;
        app.open_external_session("local-chat".into(), Some("draft only".into()), cx);
        assert_eq!(app.active_tab, tab);
        assert_eq!(app.synced.chats[&tab].poll_generation, 1);
        assert!(app.connection.is_none() && app.auto_send.is_none());
        assert_eq!(app.composer.read(cx).text(), "draft only");
        app.offline = true;
        app.close_tab(tab, cx);
        let mut later = live();
        later.session_id = "later".into();
        app.complete_synced_refresh(
            &account,
            generation,
            Ok((vec![live(), later], Ok(vec![]))),
            cx,
        );
        assert_eq!(app.tab_order.len(), 2);
        assert_eq!(app.synced.chats.len(), 1);
    });
}

#[gpui::test]
fn routing_an_existing_offline_open_chat_starts_a_fresh_poll_generation(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(app::init);
    let (view, cx) = cx.add_window_view(fixture_app);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), Some("Retained draft".into()), cx);
        let tab = app.active_tab;
        let count = app.tab_order.len();
        assert_eq!(app.synced.chats[&tab].poll_generation, 0);
        app.offline = false;
        assert!(app.route_known_local_chat("local-chat", None, cx));
        assert_eq!(app.active_tab, tab);
        assert_eq!(app.tab_order.len(), count);
        assert_eq!(app.synced.chats[&tab].poll_generation, 1);
        assert_eq!(app.composer.read(cx).text(), "Retained draft");
        // Terminate the detached generation before dispatch. The loopback
        // regression separately exercises actual GETs and acknowledgements.
        app.offline = true;
        app.synced.chats.get_mut(&tab).unwrap().poll_generation += 1;
    });
}

#[gpui::test]
fn archived_local_opens_main_chat_read_only_and_preserves_both_tab_drafts(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(app::init);
    let (view, cx) = cx.add_window_view(fixture_app);
    view.update(cx, |app, cx| {
        app.composer
            .update(cx, |input, cx| input.set_text("Cloud draft", cx));
        let cloud = app.active_tab;
        let mut archived = live();
        archived.live = false;
        app.synced.sessions = vec![archived.clone()];
        assert!(app.route_known_local_chat(
            "local-chat".into(),
            Some("Archive reply draft".into()),
            cx
        ));
        let archive = app.active_tab;
        assert_ne!(archive, cloud);
        assert!(app.is_local_chat());
        assert!(
            !app.drawer_open,
            "archive must use the main transcript, not the raw drawer dump"
        );
        assert!(app.connection.is_none());
        app.apply_local_poll(archive, snapshot(false, false, "Archived **answer**"), None);
        assert!(app.local_chat_cloud_failover(&app.session));
        assert!(app.local_chat_ready(&app.session));
        assert_eq!(app.session.phase, ConnectionPhase::Connected);
        assert!(app.session.error_banner.is_none());
        let rows = app.session.transcript.clone();
        assert_eq!(app.composer.read(cx).text(), "Archive reply draft");
        assert!(app.auto_send.is_none());
        app.focus_tab(cloud, cx);
        assert_eq!(app.composer.read(cx).text(), "Cloud draft");
        app.open_local_chat(archived, Some("Must not overwrite".into()), cx);
        assert_eq!(app.active_tab, archive);
        assert_eq!(app.tab_order.len(), 2);
        assert_eq!(app.composer.read(cx).text(), "Archive reply draft");
        assert_eq!(app.session.transcript, rows);
        assert!(app.local_chat_cloud_failover(&app.session));
        assert!(app.local_chat_ready(&app.session));
    });
}

fn snapshot(live: bool, busy: bool, answer: &str) -> Result<SyncedTranscript, String> {
    let mut session = self::live();
    session.live = live;
    session.busy = busy;
    Ok(SyncedTranscript {
        session,
        messages: serde_json::from_value(serde_json::json!([
            {"seq":0,"role":"user","text":"Question"},
            {"seq":3,"role":"assistant","text":answer},
            {"seq":8,"role":"tool","text":"Tool output"}
        ]))
        .unwrap(),
    })
}

fn command(status: &str) -> Command {
    serde_json::from_value(serde_json::json!({"command_id":"12345678-1234-1234-1234-123456789abc","kind":"message","session_id":"local-chat","status":status,"error": if status == "failed" { Some("Desktop rejected message") } else { None }})).unwrap()
}

#[gpui::test]
fn phone_overrides_but_never_restarts_a_parked_tabs_outage(cx: &mut gpui::TestAppContext) {
    use crate::app::{connection_feedback::Kind, navigation_coverage::mount};
    use crate::notify::PushEvent::NetworkUnavailable;
    use jcode_mobile_core::ConnectionOutput::Phase;
    use mobile_sync::ReadFailure::{Timeout, Unauthorized};
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let since = |n| SystemTime::UNIX_EPOCH + Duration::from_secs(n);
        let current = |app: &MobileApp| app.link_notice(app.active_tab, &app.session).unwrap();
        let cloud = app.active_tab;
        app.session.session_id = Some("cloud".into());
        app.session.apply(Phase(ConnectionPhase::Reconnecting { attempt: 1 }));
        app.session.link_lost_at = Some(since(1));
        app.composer.update(cx, |t, cx| t.set_text("Cloud draft", cx));
        app.open_local_chat(live(), Some("Local draft".into()), cx);
        let tab = app.active_tab;
        app.apply_local_poll(tab, snapshot(true, false, "Cached"), None);
        assert!(app.apply_local_tail(tab, Err(Timeout), None));
        let chat = app.synced.chats.get_mut(&tab).unwrap();
        chat.relay_outage.as_mut().unwrap().since = since(2);
        assert!(!app.apply_local_tail(tab, Err(Timeout), None), "same read, same outage");
        assert_eq!(current(app).since, Some(since(2)));
        assert_eq!(current(app).kind, Kind::Relay(Timeout));
        app.on_push(NetworkUnavailable(true), cx);
        assert!(app.phone_offline());
        app.phone_offline_since = Some(since(3));
        app.focus_tab(cloud, cx);
        app.on_push(NetworkUnavailable(true), cx);
        app.session.apply(Phase(ConnectionPhase::Reconnecting { attempt: 4 }));
        for id in [cloud, tab] {
            let phone = app.link_notice(id, app.tab_session(id).unwrap()).unwrap();
            assert_eq!((phone.kind, phone.since), (Kind::Phone, Some(since(3))));
        }
        app.on_push(NetworkUnavailable(false), cx);
        assert_eq!((current(app).kind, current(app).since), (Kind::Retrying(4), Some(since(1))));
        assert_eq!(app.composer.read(cx).text(), "Cloud draft");
        app.session.apply(Phase(ConnectionPhase::Connected));
        assert!(app.connection_status_text().is_none());
        app.focus_tab(tab, cx);
        assert_eq!((current(app).kind, current(app).since), (Kind::Relay(Timeout), Some(since(2))));
        assert!(app.apply_local_tail(tab, Err(Unauthorized), None), "a new cause has a new clock");
        assert_eq!(current(app).kind, Kind::Relay(Unauthorized));
        assert_ne!(current(app).since, Some(since(2)));
        assert_eq!(app.session.transcript[1].text, "Cached");
        assert_eq!(app.composer.read(cx).text(), "Local draft");
        // The relay recovered, but this particular chat is no longer live.
        app.apply_local_poll(tab, snapshot(false, false, "Cached"), None);
        assert!(app.relay_outage(tab).is_none());
        assert_eq!(current(app).kind, Kind::Computer);
        assert!(current(app).since.is_some());
        app.synced.chats.get_mut(&tab).unwrap().inactive_since = Some(since(4));
        app.apply_local_poll(tab, snapshot(false, false, "Cached"), None);
        assert_eq!(current(app).since, Some(since(4)));
        app.apply_local_poll(tab, snapshot(true, false, "Updated"), None);
        assert!(app.connection_status_text().is_none());
        assert!(app.computer_inactive_since(tab).is_none());
        app.on_push(NetworkUnavailable(true), cx);
        assert_ne!(current(app).since, Some(since(3)), "second outage starts afresh");
        app.on_push(NetworkUnavailable(false), cx);
        assert!(app.connection_status_text().is_none());
        assert!(app.auto_send.is_none() && app.connection.is_none());
        assert_eq!(app.session.transcript[1].text, "Updated");
        assert_eq!(app.composer.read(cx).text(), "Local draft");
    });
}

#[gpui::test]
fn polling_decodes_tagged_assistant_text_without_reinterpreting_tools(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(app::init);
    let (view, cx) = cx.add_window_view(fixture_app);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let tab = app.active_tab;
        app.apply_local_poll(
            tab,
            snapshot(
                true,
                true,
                "*\u{2063}Check \\*facts\\*\u{2063}*\n\n**Answer**\n\n🔧 bash: ls",
            ),
            None,
        );
        let answer = &app.session.transcript[1];
        assert_eq!(answer.id, 3);
        assert_eq!(answer.reasoning, "Check *facts*");
        assert_eq!(answer.text, "**Answer**\n\n🔧 bash: ls");
        assert!(answer.tool_calls.is_empty());
        assert!(app.session.transcript[2].text.is_empty());
        assert_eq!(
            app.session.transcript[2].tool_calls[0].output,
            "Tool output"
        );
        assert_eq!(
            app.session.transcript[2].tool_calls[0].status,
            jcode_mobile_core::ToolStatus::Unknown
        );
        app.apply_local_poll(tab, snapshot(true, false, "Rewritten"), None);
        assert_eq!(app.session.transcript.len(), 3);
        assert_eq!(app.session.transcript[1].text, "Rewritten");
        assert!(app.session.transcript[1].reasoning.is_empty());
    });
}

#[gpui::test]
fn opening_live_local_creates_chat_without_cloud_and_preserves_other_draft(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(app::init);
    let (view, cx) = cx.add_window_view(fixture_app);
    view.update(cx, |app, cx| {
        app.composer
            .update(cx, |input, cx| input.set_text("Cloud draft", cx));
        let cloud = app.active_tab;
        app.open_local_chat(live(), Some("Notification draft".into()), cx);
        let local = app.active_tab;
        assert_ne!(local, cloud);
        assert!(app.is_local_chat());
        assert!(app.connection.is_none());
        assert_eq!(app.session.session_id.as_deref(), Some("local-chat"));
        assert_eq!(app.composer.read(cx).text(), "Notification draft");
        assert!(app.auto_send.is_none());
        assert!(!app.drawer_open);
        app.open_local_chat(live(), Some("Must not replace".into()), cx);
        assert_eq!(app.tab_order.len(), 2);
        assert_eq!(app.composer.read(cx).text(), "Notification draft");
        app.focus_tab(cloud, cx);
        assert_eq!(app.composer.read(cx).text(), "Cloud draft");
        app.focus_tab(local, cx);
        assert_eq!(app.composer.read(cx).text(), "Notification draft");
        app.reconnect(cx);
        assert!(app.connection.is_none());
        app.offline = false;
        app.reconnect(cx);
        app.start_connection(Some("local-chat".into()), cx);
        app.fork_tab(local, cx);
        app.feel_rename_tab(local, cx);
        assert!(app.connection.is_none());
        assert_eq!(app.tab_order.len(), 2);
        app.offline = true;
    });
}

#[gpui::test]
fn polling_updates_parked_tab_replaces_rows_and_tracks_busy_presence(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(app::init);
    let (view, cx) = cx.add_window_view(fixture_app);
    view.update(cx, |app, cx| {
        let cloud = app.active_tab;
        app.open_local_chat(live(), None, cx);
        let local = app.active_tab;
        app.apply_local_poll(local, snapshot(true, true, "First answer"), None);
        assert!(app.session.is_processing);
        assert!(app.local_chat_ready(&app.session));
        assert_eq!(app.session.transcript.len(), 3);
        assert_eq!(app.session.transcript[2].role, Role::Assistant);
        assert_eq!(
            app.session.transcript[2].tool_calls[0].output,
            "Tool output"
        );
        app.focus_tab(cloud, cx);
        app.apply_local_poll(local, snapshot(true, false, "Rewritten answer"), None);
        assert!(app.session.transcript.is_empty());
        app.focus_tab(local, cx);
        assert_eq!(app.session.transcript.len(), 3);
        assert_eq!(app.session.transcript[1].text, "Rewritten answer");
        assert!(!app.session.is_processing);
        // Last-known activity is not evidence that the session is still live.
        app.apply_local_poll(local, snapshot(false, true, "Rewritten answer"), None);
        assert!(app.local_chat_cloud_failover(&app.session));
        assert!(app.local_chat_ready(&app.session));
        assert_eq!(app.session.phase, ConnectionPhase::Connected);
        assert!(!app.session.is_processing);
        assert!(app.session.error_banner.is_none());
        app.apply_local_poll(local, snapshot(true, false, "Rewritten answer"), None);
        assert!(app.local_chat_ready(&app.session));
        assert!(app.session.error_banner.is_none());
    });
}

#[gpui::test]
fn message_status_never_navigates_and_failures_do_not_retry(cx: &mut gpui::TestAppContext) {
    cx.update(app::init);
    let (view, cx) = cx.add_window_view(fixture_app);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let local = app.active_tab;
        app.synced.chats.get_mut(&local).unwrap().outbox.seed_receipt(command("queued").command_id, vec![]);
        for status in ["queued", "running"] {
            app.apply_local_poll(
                local,
                snapshot(true, true, "Working"),
                Some(Ok(command(status))),
            );
            assert!(app.local_chat_ready(&app.session), "confirmed enqueue must allow a follow-up");
            assert_eq!(app.active_tab, local);
        }
        app.apply_local_poll(
            local,
            snapshot(true, false, "Done"),
            Some(Ok(command("done"))),
        );
        assert!(app.local_chat_ready(&app.session));
        assert_eq!(app.session.session_id.as_deref(), Some("local-chat"));
        assert_eq!(app.tab_order.len(), 2);
        app.synced.chats.get_mut(&local).unwrap().outbox.seed_receipt(command("queued").command_id, vec![]);
        app.apply_local_poll(
            local,
            snapshot(true, true, "Done"),
            Some(Err("Network unavailable".into())),
        );
        assert!(app.synced.chats[&local].outbox.pending().is_some());
        app.apply_local_poll(
            local,
            snapshot(true, false, "Done"),
            Some(Ok(command("failed"))),
        );
        assert!(app.synced.chats[&local].outbox.pending().is_none());
        assert!(
            app.session
                .error_banner
                .as_ref()
                .unwrap()
                .contains("Desktop rejected")
        );
        app.apply_local_poll(local, snapshot(true, false, "Done"), None);
        assert!(
            app.session
                .error_banner
                .as_ref()
                .unwrap()
                .contains("Desktop rejected")
        );
        assert!(app.connection.is_none());
    });
}

#[gpui::test]
fn uncertain_submission_and_offline_preserve_draft_and_account_fences(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(app::init);
    let (view, cx) = cx.add_window_view(fixture_app);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        let local = app.active_tab;
        let account = app.account.clone().unwrap();
        let generation = app.auth_generation;
        assert!(app.local_chat_current(local, &account, generation));
        app.apply_local_poll(local, snapshot(true, false, "Existing"), None);
        app.composer
            .update(cx, |input, cx| input.set_text("Keep my message", cx));
        app.send_draft(cx);
        assert_eq!(app.composer.read(cx).text(), "Keep my message");
        assert!(!app.synced.chats[&local].outbox.retained());
        app.synced.chats.get_mut(&local).unwrap().uncertain = true;
        app.apply_local_poll(local, snapshot(true, false, "Existing"), None);
        assert!(!app.local_chat_ready(&app.session));
        assert!(
            app.session
                .error_banner
                .as_ref()
                .unwrap()
                .contains("uncertain")
        );
        assert!(!app.local_chat_current(local, &account, generation.wrapping_add(1)));
        let mut other = account.clone();
        other.api_key = "other account".into();
        assert!(!app.local_chat_current(local, &other, generation));
        app.close_tab(local, cx);
        assert!(!app.local_chat_current(local, &account, generation));
    });
}

#[gpui::test]
fn local_composer_hides_cloud_controls_and_stop_button(cx: &mut gpui::TestAppContext) {
    cx.update(app::init);
    let (view, cx) = cx.add_window_view(fixture_app);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), None, cx);
        app.apply_local_poll(app.active_tab, snapshot(true, true, "Working"), None);
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("local-chat-location").is_none());
    assert!(cx.debug_bounds("pill-runtime").is_none(), "legacy runner has no runtime");
    assert!(cx.debug_bounds("pill-account").is_none(), "legacy runner has no confirmed method");
    for pill in ["pill-machine", "pill-model", "location"] {
        assert!(cx.debug_bounds(pill).is_some(), "missing {pill}");
        crate::app::navigation_coverage::tap(cx, pill);
        view.read_with(cx, |app, _| assert!(!app.dir_picker && !app.model_picker));
    }
    assert!(cx.debug_bounds("stop").is_none());
    assert!(cx.debug_bounds("send").is_some());
}

#[gpui::test]
fn drawn_terminal_submission_across_tabs_does_not_wait_for_another_ack(
    cx: &mut gpui::TestAppContext,
) {
    use crate::app::navigation_coverage::{mount, tap};
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.composer
            .update(cx, |input, cx| input.set_text("Cloud draft", cx));
        app.open_local_chat(live(), None, cx);
        app.apply_local_poll(app.active_tab, snapshot(true, false, "Existing"), None);
        app.synced
            .chats
            .get_mut(&app.active_tab)
            .unwrap()
            .outbox.seed_post("Submitted", vec![]);
        cx.notify();
    });
    tap(cx, "tab-0");
    view.update(cx, |app, cx| {
        assert_eq!(app.active_tab, 0);
        let account = app.account.clone().unwrap();
        app.complete_local_submission(
            1,
            &account,
            app.auth_generation,
            Ok(command("done")),
            cx,
        );
        assert_eq!(app.composer.read(cx).text(), "Cloud draft");
    });
    tap(cx, "tab-1");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.active_tab, 1);
        assert_eq!(app.composer.read(cx).text(), "");
        assert!(
            app.local_chat_ready(&app.session),
            "a terminal POST acknowledgement must not need a second poll acknowledgement"
        );
        assert!(app.synced.chats[&1].outbox.pending().is_none());
    });
}

#[gpui::test]
fn drawn_delivery_ack_preserves_poll_outage_until_recovery(cx: &mut gpui::TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount, tap};
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), Some("Keep uncertain draft".into()), cx);
        let tab = app.active_tab;
        app.apply_local_poll(tab, snapshot(true, false, "Last good answer"), None);
        let account = app.account.clone().unwrap();
        app.synced.chats.get_mut(&tab).unwrap().outbox.seed_post("Earlier submit", vec![]);
        app.complete_local_submission(
            tab,
            &account,
            app.auth_generation,
            Err(mobile_sync::SubmissionError::Uncertain("response lost".into())),
            cx,
        );
        app.apply_local_poll(tab, Err("fixture connection refused".into()), None);
        cx.notify();
    });
    tap(cx, "local-delivery-checked");
    view.read_with(cx, |app, cx| {
        assert!(!app.local_delivery_uncertain(&app.session));
        assert_eq!(app.session.phase, ConnectionPhase::Disconnected);
        assert_eq!(app.composer.read(cx).text(), "Keep uncertain draft");
        assert_eq!(app.session.transcript[1].text, "Last good answer");
        assert!(app.session.error_banner.is_none(), "failed reads aren't delivery banners");
        assert_eq!(app.relay_outage(app.active_tab).unwrap().failure, mobile_sync::ReadFailure::Unreachable);
    });
    draw(cx);
    assert!(cx.debug_bounds("local-delivery-checked").is_none());
    assert!(cx.debug_bounds("composer-connection-status").is_some());
    // A successful history read restores sync. Only a live session restores
    // computer delivery. Neither transition submits the retained draft.
    view.update(cx, |app, cx| {
        let tab = app.active_tab;
        app.apply_local_poll(tab, snapshot(false, false, "Last good answer"), None);
        assert!(app.local_chat_cloud_failover(&app.session));
        app.apply_local_poll(tab, snapshot(true, false, "Recovered answer"), None);
        assert!(!app.local_chat_cloud_failover(&app.session));
        assert!(app.local_chat_ready(&app.session));
        assert!(app.session.error_banner.is_none());
        assert_eq!(app.composer.read(cx).text(), "Keep uncertain draft");
        assert_eq!(app.session.transcript[1].text, "Recovered answer");
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("composer-connection-status").is_none());
}

#[gpui::test]
fn drawn_delivery_ack_clears_warning_without_claiming_the_computer_is_offline(
    cx: &mut gpui::TestAppContext,
) {
    use crate::app::navigation_coverage::{mount, tap};
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), Some("Still my draft".into()), cx);
        let tab = app.active_tab;
        let account = app.account.clone().unwrap();
        app.synced.chats.get_mut(&tab).unwrap().outbox.seed_post("Earlier submit", vec![]);
        app.complete_local_submission(
            tab,
            &account,
            app.auth_generation,
            Err(mobile_sync::SubmissionError::Uncertain("response lost".into())),
            cx,
        );
        app.apply_local_poll(tab, snapshot(false, false, "Offline answer"), None);
        cx.notify();
    });
    tap(cx, "local-delivery-checked");
    view.read_with(cx, |app, cx| {
        assert!(!app.local_delivery_uncertain(&app.session));
        assert!(app.local_chat_cloud_failover(&app.session));
        assert!(app.local_chat_ready(&app.session));
        assert_eq!(app.composer.read(cx).text(), "Still my draft");
        assert!(app.session.error_banner.is_none());
        assert_eq!(app.session.phase, ConnectionPhase::Connected);
    });
}

#[gpui::test]
fn drawn_parked_pending_send_keeps_new_draft_and_replaces_transcript_in_order(
    cx: &mut gpui::TestAppContext,
) {
    use crate::app::navigation_coverage::{mount, tap};
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.open_local_chat(live(), Some("Submitted draft".into()), cx);
        app.apply_local_poll(app.active_tab, snapshot(true, false, "Existing"), None);
        app.synced
            .chats
            .get_mut(&app.active_tab)
            .unwrap()
            .outbox.seed_post("Submitted", vec![]);
        // Typing is allowed while the submission response is in flight.
        app.composer
            .update(cx, |input, cx| input.set_text("New follow-up draft", cx));
        cx.notify();
    });
    tap(cx, "tab-0");
    view.update(cx, |app, cx| {
        app.composer
            .update(cx, |input, cx| input.set_text("Unrelated cloud draft", cx));
        let account = app.account.clone().unwrap();
        app.complete_local_submission(
            1,
            &account,
            app.auth_generation,
            Ok(command("queued")),
            cx,
        );
        assert!(app.synced.chats[&1].outbox.pending().is_some());
        app.apply_local_poll(
            1,
            snapshot(true, true, "Partial"),
            Some(Ok(command("running"))),
        );
        assert!(app.synced.chats[&1].outbox.pending().is_some());
        app.apply_local_poll(
            1,
            snapshot(true, false, "Rewritten final"),
            Some(Ok(command("done"))),
        );
        assert_eq!(app.composer.read(cx).text(), "Unrelated cloud draft");
        assert!(app.session.transcript.is_empty());
        cx.notify();
    });
    tap(cx, "tab-1");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "New follow-up draft");
        assert!(app.local_chat_ready(&app.session));
        assert!(!app.session.is_processing);
        assert!(app.synced.chats[&1].outbox.pending().is_none());
        assert_eq!(
            app.session
                .transcript
                .iter()
                .map(|entry| entry.id)
                .collect::<Vec<_>>(),
            vec![0, 3, 8]
        );
        assert_eq!(app.session.transcript[1].text, "Rewritten final");
    });
}

#[gpui::test]
fn startup_local_ignores_previous_login_and_preserves_active_cloud(cx: &mut gpui::TestAppContext) {
    cx.update(app::init);
    let (view, cx) = cx.add_window_view(fixture_app);
    view.update(cx, |app, cx| {
        let account = app.account.clone().unwrap();
        let old = app.auth_generation;
        app.adopt_account(account.clone(), cx);
        let active = app.active_tab;
        app.session.session_id = Some("cloud-in-use".into());
        let mut overlap = live();
        overlap.session_id = "cloud-in-use".into();
        app.complete_synced_refresh(&account, old, Ok((vec![live()], Ok(vec![]))), cx);
        assert!(app.synced.startup_list_pending);
        assert_eq!(app.tab_order, [active]);
        app.complete_synced_refresh(
            &account,
            app.auth_generation,
            Ok((vec![overlap, live(), live()], Ok(vec![]))),
            cx,
        );
        assert!(!app.is_local_chat());
        assert_eq!(app.active_tab, active);
        assert_eq!(app.tab_order.len(), 2);
        let mut cloud = SessionState::default();
        cloud.session_id = Some("local-chat".into());
        assert!(app.seed_startup_tab(cloud, cx).is_none());
        assert_eq!(app.synced.chats.len(), 1);
    });
}
