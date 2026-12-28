use super::*;
use futures::channel::mpsc::unbounded;
use jcode_mobile_core::{ApiEvent, ConnectionOutput, mobile_sync::SyncedSession};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::time::Instant;

const RECEIPT: &str = "12345678-1234-1234-1234-123456789abc";

#[path = "session_shortcut_benchmark.rs"]
mod benchmark;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) enum Reply {
    Submit, LostSubmit, Queued, Running, Done, Failed, Missing, NotLive, OtherHost, Live, History,
    LiveWindow, RefreshWindow,
}
use Reply::*;

pub(in crate::app) fn api(
    kind: &'static str,
    child: &'static str,
    reads: &[Reply],
) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let mut script = reads.to_vec();
    if script.first() != Some(&LostSubmit) {
        script.insert(0, Submit);
    }
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        for step in script {
            let mut socket = loop {
                if let Ok((stream, _)) = listener.accept() {
                    break stream;
                }
                assert!(Instant::now() < deadline, "missing {kind} request {step:?}");
                std::thread::sleep(Duration::from_millis(1));
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut input = BufReader::new(&socket);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert!(input.read_line(&mut headers).unwrap() > 0);
            }
            assert!(
                headers
                    .to_lowercase()
                    .contains("authorization: bearer action-test\r\n")
            );
            let response = match step {
                Submit | LostSubmit => {
                    assert!(headers.starts_with("POST /v1/mobile/commands HTTP/"));
                    let n = headers.lines().find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length").then(|| value.trim().parse().unwrap())
                    }).unwrap();
                    let mut body = vec![0; n];
                    input.read_exact(&mut body).unwrap();
                    let mut expected = json!({"kind":kind,"session_id":"parent"});
                    if kind == "transfer" { expected["text"] = json!("Source draft"); }
                    let sent = serde_json::from_slice::<Value>(&body).unwrap();
                    if kind == "local_close" {
                        let at = sent["requested_at_ms"].as_u64().unwrap();
                        assert!(crate::app::sidebar::now_ms().abs_diff(at) < 15_000);
                        expected["requested_at_ms"] = json!(at);
                        expected["close_token"] = json!("ab".repeat(16));
                    }
                    assert_eq!(sent, expected);
                    if step == LostSubmit {
                        // The computer could have started a session even though
                        // the phone never receives an acknowledgement.
                        continue;
                    }
                    json!({"command":{"command_id":RECEIPT,"session_id":"parent","kind":kind,"target":"local","status":"queued"}})
                }
                Queued | Running | Done | Failed => {
                    assert!(headers.starts_with(&format!("GET /v1/mobile/commands/{RECEIPT}?receipt=1 ")));
                    let status = match step { Queued => "queued", Running => "running", Done => "done", _ => "failed" };
                    json!({"command":{"command_id":RECEIPT,"session_id":"parent","kind":kind,"status":status,"result_session_id":(step == Done).then_some(child)}})
                }
                Missing | NotLive | OtherHost | Live => {
                    assert!(headers.starts_with(&format!("GET /v1/mobile/sessions/{child}?metadata=1")));
                    let host = if step == OtherHost { "another-computer" } else { "laptop" };
                    if step == Missing {
                        json!({"error":{"code":"not_found","message":"Not synced yet"}})
                    } else {
                        json!({"session":{"session_id":child,"source":"local","host":host,"live":step != NotLive,"cwd":"/on/computer"}})
                    }
                }
                History | LiveWindow | RefreshWindow => {
                    let revision = "a".repeat(64);
                    let prefix = format!("GET /v1/mobile/sessions/{child}?");
                    match step {
                        LiveWindow => assert!(headers.starts_with(&format!("{prefix}metadata=1&limit=1&after_seq=-1&live_tail=1&prompt_hint=1 "))),
                        RefreshWindow => assert!(headers.starts_with(&format!("{prefix}after_seq=-1&tail=1&prompt_hint=1&if_window={revision} "))),
                        _ => assert!(headers.starts_with(&format!("{prefix}after_seq=-1"))),
                    }
                    let messages = if kind == "local_fork" {
                        json!([{"seq":0,"role":"assistant","text":ANSWER}])
                    } else { json!([]) };
                    let mut response = json!({"session":{"session_id":child,"source":"local","host":"laptop","live":true,"cwd":"/on/computer"},"messages":messages,"more":false});
                    if step != History {
                        response["revision"] = json!(revision);
                        response["older"] = json!(false);
                        response["unchanged"] = json!(step == RefreshWindow);
                        if step == RefreshWindow {
                            response["messages"] = json!([]);
                            response["session"]["busy"] = json!(true);
                        }
                    }
                    response
                }
            }.to_string();
            let status = if step == Missing { "404 Not Found" } else { "200 OK" };
            write!(socket, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).unwrap();
        }
    });
    (url, server)
}

fn computer_source(app: &mut MobileApp, base: String, supported: bool) -> SyncedSession {
    let mut account = fixture_account();
    account.api_key = "action-test".into();
    account.api_base = base;
    app.account = Some(account);
    serde_json::from_value(json!({
        "session_id":"parent", "source":"local", "live":true,"host":"laptop", "cwd":"/private/repo",
        "context":{"session_actions":supported}
    })).unwrap()
}

fn computer(
    view: &Entity<MobileApp>,
    cx: &mut VisualTestContext,
    base: String,
    supported: bool,
) -> u64 {
    view.update(cx, |app, cx| {
        let source = computer_source(app, base, supported);
        app.open_local_chat(source, Some("Source draft".into()), cx);
        app.session.transcript = vec![entry(3, Role::Assistant, ANSWER)];
        app.active_tab
    })
}

fn repo_editor(app: &mut MobileApp, base: String) -> SyncedSession {
    let source = computer_source(app, base, true);
    app.synced.sessions = vec![source.clone()];
    app.session = Default::default();
    app.session.session_id = Some("empty-cloud".into());
    app.session.phase = ConnectionPhase::Connected;
    app.attach.pending.push(SessionImage::new("image/jpeg", vec![1]));
    app.offline = false;
    source
}

#[gpui::test]
fn inventory_repo_reuses_editor_and_retires_cloud_sends(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (view, cx) = setup(cx);
    let (base, server) = api("local_repo", "fresh", &[Running, Done, LiveWindow]);
    let (cloud, rx) = unbounded();
    let (tab, image) = view.update(cx, |app, cx| {
        let source = repo_editor(app, base);
        let tab = app.active_tab;
        let image = app.attach.pending[0].id;
        app.pump(tab, rx, cx);
        app.waking_draft = Some(("empty-cloud".into(), DRAFT.into(), vec![image]));
        app.auto_send = Some("external Cloud request".into());
        app.start_in_computer(&source, SessionShortcut::Repo, cx);
        app.start_in_computer(&source, SessionShortcut::Repo, cx);
        assert_eq!(app.tab_order, [tab]);
        assert_eq!(app.session.computer_draft.as_deref(), Some("laptop"));
        assert!(app.auto_send.is_none() && app.waking_draft.is_none());
        assert!(app.session.session_id.is_none() && app.connection.is_none());
        assert!(!app.local_chat_ready(&app.session));
        app.send_draft(cx);
        app.reconnect(cx);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        (tab, image)
    });
    cx.dispatcher.run_until_parked();
    cloud.unbounded_send(ConnectionOutput::Event(ApiEvent::Attached {
        session: serde_json::from_value(json!({"session_id":"late-cloud","status":"idle"})).unwrap(),
    })).unwrap();
    cloud.unbounded_send(ConnectionOutput::Phase(ConnectionPhase::Connected)).unwrap();
    cx.dispatcher.run_until_parked();
    view.update(cx, |app, cx| {
        assert!(app.session.session_id.is_none() && app.is_local_chat());
        assert_eq!(app.attach.pending[0].id, image);
        app.composer.update(cx, |i, cx| i.set_text("edited while waiting", cx));
        app.synced.sessions[0].updated_at_ms = Some(100);
    });
    cx.executor().advance_clock(Duration::from_millis(150));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !view.read_with(cx, |app, _| app.has_local_history(tab)) {
        assert!(Instant::now() < deadline, "no new computer chat");
        cx.dispatcher.run_until_parked();
        std::thread::sleep(Duration::from_millis(1));
    }
    server.join().unwrap();
    view.update(cx, |app, cx| {
        app.offline = true;
        assert_eq!(app.active_tab, tab);
        assert_eq!(app.tab_order, [tab]);
        assert_eq!(app.session.session_id.as_deref(), Some("fresh"));
        assert_eq!(app.session.working_dir.as_deref(), Some("/on/computer"));
        assert!(app.session.transcript.is_empty() && app.connection.is_none());
        assert!(app.local_chat_ready(&app.session));
        assert_eq!(app.composer.read(cx).text(), "edited while waiting");
        assert_eq!(app.attach.pending[0].id, image);
        assert_eq!(app.debug_share_probe.submitted_count, 0);
    });
    cx.executor().forbid_parking();
}

#[gpui::test]
fn open_repo_source_keeps_its_chat_and_does_not_steal_focus(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let (base, server) = api("local_repo", "new-child", &[Running, Done, Live]);
    let parent = computer(&view, cx, base, true);
    view.update(cx, |app, cx| {
        let source = app.computer_session(parent).unwrap().clone();
        app.focus_tab(0, cx);
        app.session.transcript.clear();
        app.offline = false;
        app.start_in_computer(&source, SessionShortcut::Repo, cx);
    });
    cx.dispatcher.run_until_parked();
    cx.update(|window, cx| view.update(cx, |app, cx| {
        // The parked parent's hold shortcut must share the in-flight lock.
        let duplicate = app.tab_shortcut(parent, SessionShortcut::Repo);
        app.run_shortcut(&duplicate, window, cx);
        assert_eq!(app.tab_order, [0, parent]);
        app.offline = true;
        app.focus_tab(parent, cx);
        app.offline = false;
    }));
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.dispatcher.run_until_parked();
    server.join().unwrap();
    view.update(cx, |app, cx| {
        app.offline = true;
        assert_eq!(app.active_tab, parent);
        assert_eq!(app.session.transcript[0].text, ANSWER);
        assert_eq!(app.composer.read(cx).text(), "Source draft");
        assert_eq!(app.computer_session(0).unwrap().session_id, "new-child");
        app.focus_tab(0, cx);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        assert!(app.session.transcript.is_empty() && app.connection.is_none());
    });
}

#[gpui::test]
fn recalled_clip_cannot_be_replaced_by_a_computer_repo_start(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    view.update(cx, |app, cx| {
        let source = repo_editor(app, "http://127.0.0.1:1/v1".into());
        let clip = SessionImage::new("video/webm", vec![0x1a, 0x45, 0xdf, 0xa3]);
        assert!(app.session.stage_recalled_prompt(String::new(), vec![clip.clone()]));
        app.start_in_computer(&source, SessionShortcut::Repo, cx);
        app.offline = true;
        assert_eq!(app.session.session_id.as_deref(), Some("empty-cloud"));
        assert_eq!(app.session.take_recalled_prompt(), Some((String::new(), vec![clip])));
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        assert_eq!(app.attach.pending.len(), 1);
        assert_eq!(app.debug_share_probe.submitted_count, 0);
    });
}

#[gpui::test]
fn in_place_start_requires_a_current_named_source_and_empty_cloud_editor(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    view.update(cx, |app, cx| {
        let source = repo_editor(app, "http://127.0.0.1:1/v1".into());
        for case in ["missing", "host", "cwd", "revoked", "offline", "hostless", "no cwd", "conflict"] {
            let mut row = source.clone();
            match case {
                "missing" => row.session_id = "another".into(),
                "host" | "conflict" => row.host = Some("different".into()),
                "cwd" => row.cwd = Some("/moved".into()),
                "revoked" => row.context = None,
                "offline" => row.live = false,
                "hostless" => row.host = None,
                _ => row.cwd = Some("  ".into()),
            }
            app.synced.sessions = vec![row.clone()];
            if case == "conflict" {
                app.synced.sessions.insert(0, source.clone());
            }
            let choice = if matches!(case, "hostless" | "no cwd") { &row } else { &source };
            assert!(!app.computer_start_current(choice, SessionShortcut::Repo), "{case}");
            app.start_in_computer(choice, SessionShortcut::Repo, cx);
            let home_allowed = matches!(case, "cwd" | "no cwd");
            assert_eq!(app.computer_start_current(choice, SessionShortcut::Home), home_allowed, "{case}");
            if !home_allowed {
                app.start_in_computer(choice, SessionShortcut::Home, cx);
            }
            assert_eq!(app.session.session_id.as_deref(), Some("empty-cloud"), "{case}");
        }
        app.synced.sessions = vec![source.clone()];
        assert!(!app.computer_start_current(&source, SessionShortcut::Fork));
        app.start_in_computer(&source, SessionShortcut::Fork, cx);
        assert_eq!(app.session.session_id.as_deref(), Some("empty-cloud"));
        app.session.transcript.push(entry(1, Role::User, "Already sent"));
        app.start_in_computer(&source, SessionShortcut::Home, cx);
        app.start_in_computer(&source, SessionShortcut::Repo, cx);
        assert_eq!(app.session.transcript[0].text, "Already sent");
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        assert_eq!(app.attach.pending.len(), 1);
        app.offline = true;
    });
}

#[gpui::test]
fn stale_computer_start_cannot_bind_or_resend_a_draft(cx: &mut TestAppContext) {
    for case in [
        "moved", "host", "revoked", "home revoked", "gone", "wrong host", "not new", "known",
        "failed", "lost response", "replaced", "closed", "login",
    ] {
        let (view, cx) = setup(cx);
        let reads: &[Reply] = match case {
            "wrong host" => &[Running, Done, OtherHost],
            "not new" => &[Running, Done],
            "known" => &[Running, Done, LiveWindow],
            "failed" => &[Running, Failed],
            "lost response" => &[LostSubmit],
            _ => &[Running],
        };
        let child = if case == "not new" { "parent" } else { "fresh" };
        let home = case == "home revoked";
        let (base, server) = api(if home { "local_home" } else { "local_repo" }, child, reads);
        view.update(cx, |app, cx| {
            let mut source = repo_editor(app, base);
            if home {
                source.cwd = None;
                app.synced.sessions[0].cwd = None;
                app.start_in_computer(&source, SessionShortcut::Home, cx);
                assert_eq!(app.session.selected_repo.as_deref(), Some("~"));
                assert!(app.session.working_dir.is_none());
                return;
            }
            if case == "known" {
                let mut known = source.clone();
                known.session_id = child.into();
                app.synced.sessions.push(known);
            }
            app.start_in_computer(&source, SessionShortcut::Repo, cx);
        });
        cx.dispatcher.run_until_parked();
        view.update(cx, |app, cx| {
            assert_eq!(app.composer.read(cx).text(), DRAFT, "{case}");
            match case {
                "moved" => app.synced.sessions[0].cwd = Some("/other".into()),
                "host" => app.synced.sessions[0].host = Some("other".into()),
                "revoked" | "home revoked" => app.synced.sessions[0].context = None,
                "gone" => app.synced.sessions.clear(),
                "replaced" => {
                    app.session = Default::default();
                    app.session.session_id = Some("replacement".into());
                }
                "closed" => {
                    app.offline = true;
                    app.new_tab(cx);
                    app.close_tab(0, cx);
                    app.offline = false;
                }
                "login" => {
                    app.offline = true;
                    app.adopt_account(fixture_account(), cx);
                }
                _ => {}
            }
            app.composer.update(cx, |i, cx| i.set_text("latest draft", cx));
        });
        cx.executor().advance_clock(Duration::from_millis(150));
        cx.dispatcher.run_until_parked();
        server.join().unwrap();
        view.update(cx, |app, cx| {
            assert!(app.computer_session(0).is_none() && app.connection.is_none(), "{case}");
            match case {
                "closed" => assert!(!app.tab_order.contains(&0)),
                "replaced" => assert_eq!(app.session.session_id.as_deref(), Some("replacement")),
                "login" => assert!(app.waiting_for_layout()),
                _ => {
                    assert!(matches!(app.session.phase, ConnectionPhase::Failed { .. }), "{case}");
                    assert_eq!(app.attach.pending.len(), 1);
                    app.reconnect(cx);
                    app.send_draft(cx);
                    assert!(app.is_local_chat() && app.connection.is_none());
                }
            }
            assert_eq!(app.composer.read(cx).text(), "latest draft", "{case}");
            assert_eq!(app.debug_share_probe.submitted_count, 0);
            app.offline = true;
        });
    }
}

#[gpui::test]
fn fork_receives_history_on_first_live_probe_then_polls_conditionally(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (view, cx) = setup(cx);
    let (base, server) = api("local_fork", "forked", &[Done, Missing, NotLive, LiveWindow, RefreshWindow]);
    let parent = computer(&view, cx, base, true);
    open_menu(&view, cx, 3);
    view.update(cx, |app, _| app.offline = false);
    tap(cx, "msg-fork");
    cx.dispatcher.run_until_parked();
    let tab = view.update(cx, |app, cx| {
        assert_ne!(app.active_tab, parent);
        assert!(!app.local_chat_ready(&app.session));
        app.composer.update(cx, |i, cx| i.set_text("child draft", cx));
        app.active_tab
    });
    for _ in 0..2 {
        cx.executor().advance_clock(Duration::from_millis(150));
        cx.dispatcher.run_until_parked();
    }
    view.read_with(cx, |app, cx| {
        assert!(app.has_local_history(tab) && app.local_chat_ready(&app.session));
        assert!(!app.session.is_processing);
        assert_eq!(app.session.session_id.as_deref(), Some("forked"));
        assert_eq!(app.session.transcript[0].text, ANSWER);
        assert_eq!(app.composer.read(cx).text(), "child draft");
    });
    // No second history GET in the same tick. On the next tick a conditional
    // hit can still update the child's live state without replacing its rows.
    cx.executor().advance_clock(Duration::from_millis(1999));
    cx.dispatcher.run_until_parked();
    assert!(!server.is_finished());
    cx.executor().advance_clock(Duration::from_millis(1));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !view.read_with(cx, |app, _| app.session.is_processing) {
        assert!(Instant::now() < deadline, "no conditional poll");
        cx.dispatcher.run_until_parked();
        std::thread::sleep(Duration::from_millis(1));
    }
    server.join().unwrap();
    view.update(cx, |app, cx| {
        app.offline = true;
        assert_eq!(app.session.transcript[0].text, ANSWER);
        assert_eq!(app.composer.read(cx).text(), "child draft");
        app.focus_tab(parent, cx);
        assert_eq!(app.composer.read(cx).text(), "Source draft");
    });
    cx.executor().forbid_parking();
}

#[gpui::test]
fn computer_shortcuts_hit_the_live_source_and_open_a_distinct_neighbor(cx: &mut TestAppContext) {
    // The real transcript poll completes on a separate HTTP thread.
    cx.executor().allow_parking();
    let (view, cx) = setup(cx);
    for (key, kind, child) in [
        ("msg-fork", "local_fork", "forked"),
        ("msg-new-home", "local_home", "fresh-home"),
        ("tm-new-repo", "local_repo", "fresh-repo"),
    ] {
        let (base, server) = api(kind, child, &[Done, Live, History]);
        let tab = computer(&view, cx, base, true);
        if key == "tm-new-repo" {
            view.update(cx, |app, cx| {
                app.focus_tab(0, cx);
                app.tab_menu = Some(tab);
                cx.notify();
            });
            draw(cx);
        } else {
            open_menu(&view, cx, 3);
        }
        view.update(cx, |app, _| app.offline = false);
        tap(cx, key);
        // Only a repo choice has a folder to announce before attachment.
        assert_eq!(cx.debug_bounds("pending-location").is_some(), kind == "local_repo");
        assert!(cx.debug_bounds("location").is_none());
        cx.dispatcher.run_until_parked();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !view.read_with(cx, |app, _| app.has_local_history(app.active_tab)) {
            assert!(Instant::now() < deadline, "missing {kind} transcript");
            std::thread::sleep(Duration::from_millis(1));
            cx.dispatcher.run_until_parked();
        }
        view.update(cx, |app, cx| {
            app.offline = true;
            assert!(app.connection.is_none());
            assert!(app.is_local_chat());
            assert_eq!(app.session.session_id.as_deref(), Some(child));
            assert_eq!(
                app.session
                    .transcript
                    .first()
                    .map(|entry| entry.text.as_str()),
                (kind == "local_fork").then_some(ANSWER)
            );
            let at = app.tab_order.iter().position(|&t| t == tab).unwrap();
            assert_eq!(app.tab_order[at + 1], app.active_tab);
            assert_eq!(app.composer.read(cx).text(), "");
            app.focus_tab(tab, cx);
            assert_eq!(app.session.session_id.as_deref(), Some("parent"));
            assert_eq!(app.session.transcript.len(), 1);
            assert_eq!(app.composer.read(cx).text(), "Source draft");
        });
        server.join().unwrap();
    }
    cx.executor().forbid_parking();
}

#[gpui::test]
fn transcript_hold_creates_an_independent_session_on_the_busy_laptop(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (view, cx) = setup(cx);
    let (base, server) = api("local_repo", "new-in-repo", &[Done, Live, History]);
    let tab = computer(&view, cx, base, true);
    view.update(cx, |app, cx| {
        let mut parent = app.computer_session(tab).unwrap().clone();
        parent.busy = true;
        app.apply_local_poll(tab, Ok(jcode_mobile_core::mobile_sync::SyncedTranscript {
            session: parent,
            messages: serde_json::from_value(json!([{"seq":3,"role":"assistant","text":ANSWER}])).unwrap(),
        }), None);
        assert!(app.computer_session(tab).unwrap().busy);
        let repo = app.tab_shortcut(tab, SessionShortcut::Repo);
        assert!(repo.targets_computer());
        assert_eq!(repo.label(false), "New in repo on laptop");
        assert_eq!(repo.label(true), "New on laptop");
        assert_eq!(app.tab_shortcut(tab, SessionShortcut::Home).label(false), "New in home on laptop");
        assert_eq!(app.tab_shortcut(tab, SessionShortcut::Fork).label(false), "Fork on laptop");
        cx.notify();
    });
    draw(cx);
    let position = cx.debug_bounds("entry-3").expect("busy source message").center();
    cx.simulate_event(LongPressEvent { phase: TouchPhase::Started, start_position: position, position });
    draw(cx);
    let repo = cx.debug_bounds("msg-new-repo").unwrap();
    assert!(repo.bottom() <= cx.debug_bounds("msg-fork").unwrap().top());
    view.update(cx, |app, _| app.offline = false);
    tap(cx, "msg-new-repo");
    cx.dispatcher.run_until_parked();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !view.read_with(cx, |app, _| app.active_tab != tab && app.has_local_history(app.active_tab)) {
        assert!(Instant::now() < deadline, "new laptop session did not arrive");
        std::thread::sleep(Duration::from_millis(1));
        cx.dispatcher.run_until_parked();
    }
    view.update(cx, |app, cx| {
        app.offline = true;
        let child = app.computer_session(app.active_tab).unwrap();
        assert_eq!(child.session_id, "new-in-repo");
        assert_eq!(child.host.as_deref(), Some("laptop"));
        assert!(app.connection.is_none() && app.synced.shortcut_sheet.is_none());
        assert!(app.session.transcript.is_empty() && app.composer.read(cx).text().is_empty());
        app.focus_tab(tab, cx);
        assert_eq!(app.composer.read(cx).text(), "Source draft");
        assert_eq!(app.session.transcript[0].text, ANSWER);
    });
    server.join().unwrap();
    cx.executor().forbid_parking();
}

#[gpui::test]
fn losing_session_actions_never_retargets_a_laptop_tap_to_cloud(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let tab = computer(&view, cx, "http://127.0.0.1:1/v1".into(), true);
    cx.update(|window, cx| view.update(cx, |app, cx| {
        let held = app.tab_shortcut(tab, SessionShortcut::Repo);
        assert!(held.targets_computer());
        let mut row = app.computer_session(tab).unwrap().clone();
        row.context = None;
        app.apply_local_poll(tab, Ok(jcode_mobile_core::mobile_sync::SyncedTranscript {
            session: row, messages: vec![],
        }), None);
        let fresh = app.tab_shortcut(tab, SessionShortcut::Repo);
        assert!(!fresh.targets_computer() && fresh.label(true).contains("Cloud"));
        app.run_shortcut(&held, window, cx);
        assert!(app.synced.shortcut_sheet.is_none() && app.connection.is_none());
        assert_eq!(app.active_tab, tab);
        assert_eq!(app.tab_order.len(), 2);
        assert_eq!(app.composer.read(cx).text(), "Source draft");
        assert!(app.feel.toast.as_ref().unwrap().0.contains("Session changed"));
    }));
}

#[gpui::test]
fn delayed_computer_shortcut_does_not_steal_focus(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let (base, server) = api("local_home", "other", &[Running, Done, Live]);
    computer(&view, cx, base, true);
    open_menu(&view, cx, 3);
    view.update(cx, |app, _| app.offline = false);
    tap(cx, "msg-new-home");
    cx.dispatcher.run_until_parked();
    view.update(cx, |app, cx| app.focus_tab(0, cx));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.dispatcher.run_until_parked();
    view.update(cx, |app, cx| {
        app.offline = true;
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        assert_eq!(app.tab_order.len(), 3);
        assert_eq!(
            app.computer_session(app.tab_order[2]).unwrap().session_id,
            "other"
        );
    });
    server.join().unwrap();
}

#[gpui::test]
fn cloud_shortcut_fields_and_actions_stay_above_the_keyboard(cx: &mut TestAppContext) {
    let _large_type = crate::system::settings_fixture(1.6, false, false);
    let (view, cx) = setup(cx);
    let source = computer(&view, cx, "http://127.0.0.1:1/v1".into(), false);
    for (width, height) in [(320., 568.), (390., 844.)] {
        cx.simulate_resize(size(px(width), px(height)));
        view.update(cx, |app, cx| {
            app.device = Some((width, height));
            cx.notify();
        });
        settle_keyboard(&view, cx);
        for (key, text) in [
            ("msg-fork", "First line\nSecond line"),
            ("msg-new-repo", "/cloud/demo"),
        ] {
            open_menu(&view, cx, 3);
            tap(cx, key);
            draw(cx);
            assert!(
                cx.debug_bounds("shortcut-input").is_some(),
                "{key} at {width}x{height}"
            );
            tap(cx, "shortcut-input");
            let editor = view.read_with(cx, |app, _| app.shortcut_input().unwrap().clone());
            cx.update(|window, cx| {
                editor.update(cx, |input, cx| {
                    assert!(input.is_focused(window));
                    input.sim_insert(text, window, cx);
                });
            });
            settle_keyboard(&view, cx);
            let bottom = view.read_with(cx, |app, cx| {
                assert_eq!(editor.read(cx).text(), text);
                assert!(!app.scene().menus);
                px(height - app.kb_lift)
            });
            let field = cx.debug_bounds("shortcut-input").unwrap();
            assert!(field.top() >= px(20.) && field.size.height > px(0.));
            for selector in ["shortcut-cancel", "shortcut-confirm"] {
                let bounds = cx.debug_bounds(selector).unwrap();
                assert!(bounds.left() >= px(0.) && bounds.right() <= px(width));
                assert!(bounds.size.height >= px(44.) && field.bottom() <= bounds.top());
                assert!(
                    bounds.bottom() <= bottom,
                    "{selector} {bounds:?} below {bottom:?}"
                );
            }
            tap(cx, "shortcut-cancel");
            settle_keyboard(&view, cx);
            view.read_with(cx, |app, cx| {
                assert!(app.synced.shortcut_sheet.is_none() && !app.git_info.open);
                assert_eq!(app.active_tab, source);
                assert_eq!(app.composer.read(cx).text(), "Source draft");
                assert_eq!(app.tab_order.len(), 2);
            });
        }
    }
}

#[gpui::test]
fn legacy_fork_needs_a_separate_message_and_keeps_identical_drafts(cx: &mut TestAppContext) {
    use crate::notify::PushEvent::NetworkUnavailable;
    let (view, cx) = setup(cx);
    let (base, server) = api("transfer", "unused", &[]);
    let tab = computer(&view, cx, base, false);
    open_menu(&view, cx, 3);
    tap(cx, "msg-fork");
    view.update(cx, |app, cx| {
        let input = app.shortcut_input().unwrap();
        assert!(input.read(cx).text().is_empty());
        input.update(cx, |input, cx| input.set_text("Source draft", cx));
        app.transfer_input
            .update(cx, |input, cx| input.set_text("Source draft", cx));
        app.offline = false;
        app.on_push(NetworkUnavailable(true), cx);
    });
    tap(cx, "shortcut-confirm");
    view.update(cx, |app, cx| {
        assert!(!app.local_transfer_in_flight("parent"));
        assert_eq!(app.shortcut_input().unwrap().read(cx).text(), "Source draft");
        app.on_push(NetworkUnavailable(false), cx);
        assert!(!app.local_transfer_in_flight("parent"));
    });
    tap(cx, "shortcut-confirm");
    cx.dispatcher.run_until_parked();
    view.update(cx, |app, cx| {
        app.offline = true;
        assert_eq!(app.active_tab, tab);
        assert!(app.synced.shortcut_sheet.is_none());
        assert!(app.local_transfer_in_flight("parent"));
        assert_eq!(app.composer.read(cx).text(), "Source draft");
        assert_eq!(app.transfer_input.read(cx).text(), "Source draft");
        assert_eq!(app.tab_order.len(), 2);
    });
    server.join().unwrap();
}
