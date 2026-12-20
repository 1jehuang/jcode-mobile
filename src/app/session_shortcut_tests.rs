use super::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::time::Instant;

const RECEIPT: &str = "12345678-1234-1234-1234-123456789abc";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) enum Reply {
    Submit, Running, Done, Failed, Missing, NotLive, OtherHost, Live, History,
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
    let mut script = vec![Submit];
    script.extend_from_slice(reads);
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
                Submit => {
                    assert!(headers.starts_with("POST /v1/mobile/commands HTTP/"));
                    let n = headers.lines().find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length").then(|| value.trim().parse().unwrap())
                    }).unwrap();
                    let mut body = vec![0; n];
                    input.read_exact(&mut body).unwrap();
                    let mut expected = json!({"kind":kind,"session_id":"parent"});
                    if kind == "transfer" { expected["text"] = json!("Source draft"); }
                    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), expected);
                    json!({"command":{"command_id":RECEIPT,"session_id":"parent","kind":kind,"status":"queued"}})
                }
                Running | Done | Failed => {
                    assert!(headers.starts_with(&format!("GET /v1/mobile/commands/{RECEIPT}?receipt=1 ")));
                    let status = if step == Running { "running" } else if step == Done { "done" } else { "failed" };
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
                History => {
                    assert!(headers.starts_with(&format!("GET /v1/mobile/sessions/{child}?after_seq=-1")));
                    let messages = if kind == "local_fork" {
                        json!([{"seq":0,"role":"assistant","text":ANSWER}])
                    } else { json!([]) };
                    json!({"session":{"session_id":child,"source":"local","host":"laptop","live":true,"cwd":"/on/computer"},"messages":messages,"more":false})
                }
            }.to_string();
            let status = if step == Missing { "404 Not Found" } else { "200 OK" };
            write!(socket, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).unwrap();
        }
    });
    (url, server)
}

fn computer(
    view: &Entity<MobileApp>,
    cx: &mut VisualTestContext,
    base: String,
    supported: bool,
) -> u64 {
    view.update(cx, |app, cx| {
        let mut account = fixture_account();
        account.api_key = "action-test".into();
        account.api_base = base;
        app.account = Some(account);
        let source = serde_json::from_value(json!({
            "session_id":"parent", "source":"local", "live":true,"host":"laptop", "cwd":"/private/repo",
            "context":{"session_actions":supported}
        })).unwrap();
        app.open_local_chat(source, Some("Source draft".into()), cx);
        app.session.transcript = vec![entry(3, Role::Assistant, ANSWER)];
        app.active_tab
    })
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
