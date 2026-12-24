//! Offline directory suggestions exercise the real start panel and pickers.
use super::*;
use crate::app::navigation_coverage::{draw, mount, tap, touch_at};
use gpui::{ScrollDelta, ScrollWheelEvent, TestAppContext, TouchPhase, point, size};
use serde_json::json;

fn computer(id: &str, host: &str, path: &str, time: i64, live: bool) -> SyncedSession {
    serde_json::from_value(json!({
        "session_id": id, "source": "local", "host": host, "cwd": path,
        "updated_at_ms": time, "live": live, "message_count": 1,
    })).unwrap()
}

fn cloud(id: &str, path: &str, time: i64) -> SessionInfo {
    serde_json::from_value(json!({
        "session_id": id, "status": "idle", "working_dir": path, "updated_at_ms": time,
    })).unwrap()
}

#[gpui::test]
#[ignore = "opt-in offline GPUI draw timings, not device presentation times"]
fn benchmark_new_session_frame(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    draw(cx);
    for distinct in [0, 12, 100, 500] {
        view.update(cx, |app, cx| {
            app.synced.sessions = if distinct == 0 {
                vec![]
            } else {
                (0..500).map(|i| {
                    let path = format!("/home/alex/projects/studio-{:03}", i % distinct);
                    computer(&format!("fixture-{i}"), "dev", &path, i, i < 15)
                }).collect()
            };
            cx.notify();
        });
        let start = Instant::now();
        view.update(cx, |app, cx| app.new_tab(cx));
        draw(cx);
        let first = start.elapsed();
        let mut redraws = [std::time::Duration::ZERO; 9];
        for elapsed in &mut redraws {
            let start = Instant::now();
            view.update(cx, |_, cx| cx.notify());
            draw(cx);
            *elapsed = start.elapsed();
        }
        redraws.sort_unstable();
        let row = cx.debug_bounds("recent-dir-0").map(|b| b.top());
        eprintln!("distinct={distinct} first={first:?} redraw_p50={:?} first_row={row:?}", redraws[4]);
    }
}

#[test]
fn quick_starts_rank_real_projects_and_preserve_the_long_tail() {
    let mut archived = cloud("old", "/old", 11);
    archived.archived = true;
    let rows = [
        archived, cloud("home", "/home/jcode", 10), cloud("one", "/code/app", 1),
        cloud("two", "/code/app/", 2), cloud("other", "/other/app", 7), cloud("ui", "/code/ui", 8),
    ];
    let mut laptop = computer("source", "laptop", "/code/app", 9, true);
    laptop.context.get_or_insert_default().session_actions = true;
    let computers = [laptop, computer("offline", "desk", "/saved", 12, false)];
    let mut dirs = common_dirs(&rows, &computers);
    assert_eq!(promote_repos(&mut dirs), 4);
    assert_eq!(dirs.iter().map(|d| d.path).collect::<Vec<_>>(),
        ["/code/app", "/code/app", "/code/ui", "/other/app", "/saved", "/home/jcode"]);
    assert!(dirs[0].resume.is_none());
    assert_eq!(dirs[1].start.unwrap().session_id, "source");
}

#[gpui::test]
fn new_tab_shows_repos_before_connecting_and_pages_only_on_request(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.session_list = (0..80).map(|n| cloud(&format!("vm-{n}"), &format!("/code/{n}"), n)).collect();
        app.synced.sessions = (0..5).map(|n| computer(&format!("live-{n}"), "desk", "/desk", n, true)).collect();
        app.new_tab(cx);
        assert!(app.session.session_id.is_none());
    });
    draw(cx);
    let list = cx.debug_bounds("start-suggestions").unwrap();
    let first = cx.debug_bounds("recent-dir-0").unwrap();
    assert!(cx.debug_bounds("common-repos").unwrap().bottom() <= first.top());
    assert!(first.top() >= list.top() && first.bottom() <= list.bottom());
    assert!(cx.debug_bounds("recent-dir-3").unwrap().bottom() <= cx.debug_bounds("local-session-0").unwrap().top());
    assert!(cx.debug_bounds("recent-dir-11").is_some());
    assert!(cx.debug_bounds("recent-dir-12").is_none());
    assert!(cx.debug_bounds("more-folders").unwrap().size.height >= px(44.));
    view.update(cx, |app, cx| {
        let max = app.suggestions_scroll.max_offset().y;
        app.suggestions_scroll.set_offset(point(px(0.), -max));
        cx.notify();
    });
    tap(cx, "more-folders");
    draw(cx);
    assert!(cx.debug_bounds("recent-dir-23").is_some());
    assert!(cx.debug_bounds("more-folders").unwrap().size.height >= px(44.));
    view.update(cx, |app, cx| {
        app.new_tab(cx);
        app.composer.update(cx, |input, cx| input.set_text("ready to go", cx));
    });
    draw(cx);
    assert_eq!(cx.debug_bounds("recent-dir-0").unwrap().top(), first.top());
    assert!(cx.debug_bounds("recent-dir-12").is_none());
    tap(cx, "recent-dir-0");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.session.working_dir.as_deref(), Some("/code/79"));
        assert_eq!(app.composer.read(cx).text(), "ready to go");
        assert!(app.connection.is_none() && app.auto_send.is_none());
    });
}

#[gpui::test]
fn tap_live_repo_in_new_tab_starts_instead_of_resuming(cx: &mut TestAppContext) {
    use crate::app::ios_feel::overlay_coverage::session_shortcut_tests::{Reply::*, api};
    // Compare the two composer layouts with the keyboard fully up.
    let _settings = crate::system::settings_fixture(1., true, false);
    cx.executor().allow_parking();
    let (view, cx) = mount(cx);
    let (base, server) = api("local_repo", "child", &[Running, Done, Live, History]);
    let tab = view.update(cx, |app, cx| {
        let mut source = computer("parent", "laptop", "/projects/app", 10, true);
        source.context.get_or_insert_default().session_actions = true;
        app.synced.sessions = vec![source];
        app.new_tab(cx);
        app.composer.update(cx, |input, cx| input.set_text("keep this", cx));
        let account = app.account.as_mut().unwrap();
        account.api_base = base;
        account.api_key = "action-test".into();
        app.offline = false;
        app.active_tab
    });
    tap(cx, "recent-dir-0");
    // The receipt is still running. No child ID, heartbeat or history has
    // arrived, but the first frame must already be the target editor.
    draw(cx);
    assert!(cx.debug_bounds("version-label").is_none());
    assert!(cx.debug_bounds("start-suggestions").is_none());
    assert!(cx.debug_bounds("loading-screen").is_none());
    assert!(cx.debug_bounds("pending-location").is_some());
    assert!(cx.debug_bounds("location").is_none());
    assert!(cx.debug_bounds("pill-model").is_none());
    assert!(cx.debug_bounds("pill-runtime").is_none());
    assert!(cx.debug_bounds("pill-machine").is_some());
    assert!(cx.debug_bounds("connection-status").is_some());
    cx.simulate_input(" and this");
    draw(cx);
    let input = cx.debug_bounds("composer-input").unwrap();
    tap(cx, "send");
    cx.dispatcher.run_until_parked();
    view.read_with(cx, |app, cx| {
        assert!(app.session.session_id.is_none() && app.session.working_dir.is_none());
        assert_eq!(app.session.selected_repo.as_deref(), Some("/app"));
        assert_eq!(app.composer.read(cx).text(), "keep this and this");
        assert_eq!(app.debug_share_probe.submitted_count, 0);
    });
    cx.executor().advance_clock(std::time::Duration::from_millis(150));
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    while !view.read_with(cx, |app, _| app.has_local_history(tab)) {
        assert!(Instant::now() < deadline, "laptop session never attached");
        cx.dispatcher.run_until_parked();
        std::thread::yield_now();
    }
    server.join().unwrap();
    draw(cx);
    assert_eq!(cx.debug_bounds("composer-input"), Some(input));
    assert!(cx.debug_bounds("location").is_some());
    assert!(cx.debug_bounds("pending-location").is_none());
    assert!(cx.debug_bounds("version-label").is_none());
    assert!(cx.debug_bounds("connection-status").is_none());
    view.update(cx, |app, cx| {
        app.offline = true;
        assert_eq!(app.active_tab, tab);
        assert_eq!(app.tab_order.len(), 2);
        assert_eq!(app.session.session_id.as_deref(), Some("child"));
        assert_eq!(app.composer.read(cx).text(), "keep this and this");
        assert_eq!(app.debug_share_probe.submitted_count, 0);
        assert!(app.is_local_chat() && app.connection.is_none() && app.auto_send.is_none());
    });
    cx.executor().forbid_parking();
}

#[gpui::test]
fn failed_repo_start_keeps_parked_typing_without_retargeting(cx: &mut TestAppContext) {
    use crate::app::ios_feel::overlay_coverage::session_shortcut_tests::{Reply::*, api};
    let _settings = crate::system::settings_fixture(1.6, true, true);
    let (view, cx) = mount(cx);
    let (base, server) = api("local_repo", "unused", &[Running, Failed]);
    let (original, draft) = view.update(cx, |app, cx| {
        let original = app.active_tab;
        app.composer.update(cx, |i, cx| i.set_text("other tab", cx));
        let mut source = computer("parent", "laptop", "/projects/app", 10, true);
        source.context.get_or_insert_default().session_actions = true;
        app.synced.sessions = vec![source];
        app.new_tab(cx);
        let account = app.account.as_mut().unwrap();
        account.api_base = base;
        account.api_key = "action-test".into();
        app.offline = false;
        (original, app.active_tab)
    });
    tap(cx, "recent-dir-0");
    draw(cx);
    cx.simulate_input("unsent");
    cx.dispatcher.run_until_parked();
    view.update(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "unsent");
        // Focus an offline fixture tab without opening an unrelated connection.
        app.offline = true;
        app.focus_tab(original, cx);
        app.offline = false;
    });
    cx.executor().advance_clock(std::time::Duration::from_millis(150));
    cx.dispatcher.run_until_parked();
    server.join().unwrap();
    view.update(cx, |app, cx| {
        assert_eq!(app.active_tab, original);
        assert_eq!(app.composer.read(cx).text(), "other tab");
        app.focus_tab(draft, cx);
        assert!(matches!(app.session.phase, jcode_mobile_core::ConnectionPhase::Failed { .. }));
        assert_eq!(app.composer.read(cx).text(), "unsent");
    });
    draw(cx);
    assert!(cx.debug_bounds("pending-location").is_some());
    assert!(cx.debug_bounds("err").is_some());
    assert!(cx.debug_bounds("start-suggestions").is_none());
    assert!(cx.debug_bounds("loading-screen").is_none());
    tap(cx, "composer-input");
    cx.simulate_input(" draft");
    tap(cx, "send");
    view.update(cx, |app, cx| {
        app.offline = true;
        assert!(app.is_local_chat() && app.session.session_id.is_none());
        assert!(app.connection.is_none() && app.auto_send.is_none());
        assert_eq!(app.debug_share_probe.submitted_count, 0);
        assert_eq!(app.composer.read(cx).text(), "unsent draft");
    });
}

#[gpui::test]
fn cloud_repo_tap_leaves_home_before_attach_and_empty_history(cx: &mut TestAppContext) {
    use jcode_mobile_core::{ApiEvent, ConnectionOutput, ConnectionPhase};
    let _settings = crate::system::settings_fixture(1.6, true, true);
    let (view, cx) = mount(cx);
    cx.simulate_resize(size(px(320.), px(568.)));
    view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        app.session.session_list = vec![cloud("project", "/code/studio", 5), cloud("other", "/code/other", 2)];
        app.new_tab(cx);
    });
    tap(cx, "recent-dir-0");
    let (tx, rx) = futures::channel::mpsc::unbounded();
    view.update(cx, |app, cx| {
        assert_eq!(app.session.working_dir.as_deref(), Some("/code/studio"));
        assert!(app.session.session_id.is_none());
        app.session.phase = ConnectionPhase::Connecting;
        app.pump(app.active_tab, rx, cx);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("start-suggestions").is_none());
    assert!(cx.debug_bounds("version-label").is_none());
    assert!(cx.debug_bounds("loading-screen").is_none());
    assert!(cx.debug_bounds("connection-status").is_some());
    assert!(cx.debug_bounds("location").is_some());
    cx.simulate_input("before attach");
    draw(cx);
    let input = cx.debug_bounds("composer-input").unwrap();
    let send = cx.debug_bounds("send").unwrap().center();
    touch_at(cx, 31, TouchPhase::Started, send);
    tx.unbounded_send(ConnectionOutput::Event(ApiEvent::Attached {
        session: cloud("new", "/code/studio", 6),
    })).unwrap();
    tx.unbounded_send(ConnectionOutput::Phase(ConnectionPhase::Connected)).unwrap();
    tx.unbounded_send(ConnectionOutput::Event(ApiEvent::History {
        session_id: "new".into(), messages: vec![], images: vec![],
    })).unwrap();
    cx.dispatcher.run_until_parked();
    draw(cx);
    // Lifting on a button that was disabled at touch-down is not a send.
    touch_at(cx, 31, TouchPhase::Ended, send);
    view.read_with(cx, |app, cx| {
        assert_eq!(app.debug_share_probe.submitted_count, 0, "press predates readiness");
        assert_eq!(app.composer.read(cx).text(), "before attach");
    });
    assert_eq!(cx.debug_bounds("composer-input"), Some(input));
    assert!(cx.debug_bounds("connection-status").is_none());
    assert!(cx.debug_bounds("start-suggestions").is_none());
    assert!(cx.debug_bounds("version-label").is_none());
    cx.simulate_input(" and after");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.session.session_id.as_deref(), Some("new"));
        assert_eq!(app.composer.read(cx).text(), "before attach and after");
        assert_eq!(app.debug_share_probe.submitted_count, 0);
    });
    // A fresh press on the now-enabled control still works exactly once.
    let send = cx.debug_bounds("send").unwrap().center();
    touch_at(cx, 32, TouchPhase::Started, send);
    touch_at(cx, 32, TouchPhase::Ended, send);
    view.read_with(cx, |app, cx| {
        assert!(app.composer.read(cx).text().is_empty());
        assert_eq!(app.debug_share_probe.submitted_count, 1);
    });
}

#[test]
fn directories_count_distinct_chats_per_host_and_rank_by_usage_then_activity() {
    let mut computers = vec![
        computer("saved", "desk", "/repo/", 50, false),
        computer("old", "desk", "/repo", 1, true),
        computer("live", "desk", "/repo", 2, true),
        computer("other", "laptop", "/repo", 80, false),
        computer("other", "laptop", "/repo", 80, false),
        computer("", "laptop", "/missing-id", 9, true),
        computer("no-path", "desk", "  ", 9, false),
    ];
    computers.extend(serde_json::from_value::<Vec<SyncedSession>>(json!([
        {"session_id":"metadata", "source":"local", "cwd":"/empty", "message_count":0, "live":true},
        {"session_id":"foreign", "source":"cloud", "cwd":"/not-local", "message_count":3},
        {"session_id":"legacy", "source":"local", "cwd":"/", "transcript_bytes":90},
    ])).unwrap());
    let mut cloud = vec![cloud("vm", "/repo", 70), cloud("child", "/child", 99)];
    cloud[1].parent_session_id = Some("vm".into());
    let dirs = common_dirs(&cloud, &computers);
    let rows: Vec<_> = dirs.iter().map(|d| {
        (d.path, d.uses, d.latest, d.resume.map(|s| s.session_id.as_str()))
    }).collect();
    assert_eq!(rows, [
        ("/repo", 3, 50, Some("live")),
        ("/repo", 1, 80, Some("other")),
        ("/repo", 1, 70, None),
        ("/", 1, 0, Some("legacy")),
    ]);
    assert_eq!(dirs[3].location(), ("/".into(), None));
}

#[gpui::test]
fn tapping_a_computer_folder_resumes_live_then_reuses_an_unlisted_tab_and_its_draft(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let home = view.update(cx, |app, cx| {
        app.composer.update(cx, |input, cx| input.set_text("Cloud draft", cx));
        // The current Cloud folder is hidden. Both computers still own /repo.
        app.session.session_list = vec![cloud("vm", "/repo/", 100)];
        app.synced.sessions = vec![
            computer("other", "desktop", "/repo", 99, false),
            computer("live-old", "laptop", "/repo", 1, true),
            computer("saved", "laptop", "/repo", 90, false),
            computer("live-new", "laptop", "/repo/", 2, true),
        ];
        cx.notify();
        app.active_tab
    });
    draw(cx);
    assert!(cx.debug_bounds("recent-dir-1").is_some());
    assert!(cx.debug_bounds("recent-dir-2").is_none());
    let position = cx.debug_bounds("recent-dir-0").unwrap().center();
    touch_at(cx, 991, TouchPhase::Started, position);
    touch_at(cx, 991, TouchPhase::Ended, position);
    let laptop = view.update(cx, |app, cx| {
        assert!(app.is_local_chat());
        assert_eq!(app.local_chat_host(), Some("laptop"));
        assert_eq!(app.session.session_id.as_deref(), Some("live-new"));
        assert!(app.composer.read(cx).text().is_empty());
        assert!(app.connection.is_none() && app.auto_send.is_none());
        app.composer.update(cx, |input, cx| input.set_text("Laptop draft", cx));
        let laptop = app.active_tab;
        app.focus_tab(home, cx);
        assert_eq!(app.composer.read(cx).text(), "Cloud draft");
        app.synced.sessions.clear();
        laptop
    });
    tap(cx, "recent-dir-0");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.active_tab, laptop);
        assert_eq!(app.tab_order.len(), 2);
        assert_eq!(app.composer.read(cx).text(), "Laptop draft");
        assert!(app.is_local_chat() && app.connection.is_none() && app.auto_send.is_none());
    });
}

#[gpui::test]
fn scroll_to_last_synced_folder_on_narrow_phone_with_large_text(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1.6, true, false);
    let (view, cx) = mount(cx);
    cx.simulate_resize(size(px(320.), px(700.)));
    let path = "/Users/alex/projects/a-very-long-folder-name-that-must-not-push-resume-offscreen";
    view.update(cx, |app, cx| {
        app.device = Some((320., 700.));
        app.session.session_list = (0..6).map(|n| cloud(&format!("vm-{n}"), "/home/jcode", n)).collect();
        app.synced.sessions = (0..426).map(|n| {
            computer(&format!("s-{n}"), "desk", &format!("/projects/{}", n % 9), n, false)
        }).collect();
        app.synced.sessions.push(computer("older", "travel-laptop", path, 1, false));
        app.synced.sessions.push(computer("latest", "travel-laptop", path, 2, false));
        cx.notify();
    });
    draw(cx);
    let list = cx.debug_bounds("start-suggestions").unwrap();
    assert!(cx.debug_bounds("recent-dir-10").unwrap().top() > list.bottom());
    assert!(cx.debug_bounds("recent-dir-11").is_none());
    for _ in 0..15 {
        if cx.debug_bounds("recent-dir-10").unwrap().bottom() <= list.bottom() { break; }
        cx.simulate_event(ScrollWheelEvent {
            position: list.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
            touch_phase: TouchPhase::Moved,
            modifiers: Default::default(),
        });
        draw(cx);
    }
    let last = cx.debug_bounds("recent-dir-10").unwrap();
    assert!(last.left() >= list.left() && last.right() <= list.right());
    assert!(last.top() >= list.top() && last.bottom() <= list.bottom());
    assert!(last.size.height > px(52.) && last.top() > cx.debug_bounds("recent-dir-9").unwrap().bottom());
    touch_at(cx, 99, TouchPhase::Started, last.center());
    touch_at(cx, 99, TouchPhase::Ended, last.center());
    view.read_with(cx, |app, _| {
        assert!(app.is_local_chat() && app.connection.is_none() && app.auto_send.is_none());
        assert_eq!(app.session.session_id.as_deref(), Some("latest"));
        assert_eq!(app.local_chat_host(), Some("travel-laptop"));
        assert_eq!(app.session.working_dir.as_deref(), Some(path));
        assert_eq!(app.parked[0].session.working_dir.as_deref(), Some("/repo"));
    });
}

#[gpui::test]
fn cloud_rows_and_picker_stay_on_their_own_workspace(cx: &mut TestAppContext) {
    // The preceding Start tap opens the keyboard. Settle its dismissal
    // before touching the other tab's placement-guarded picker row.
    let _settings = crate::system::settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    let original = view.update(cx, |app, cx| {
        let original = app.active_tab;
        app.session.requested_workspace = Workspace::Persistent;
        app.session.session_list = (0..8).map(|n| cloud(&format!("vm-{n}"), &format!("/vm/{n}"), n)).collect();
        app.new_cloud_tab(Workspace::Execution, cx);
        app.session.session_list = vec![cloud("session_exec-project", "/project", 100)];
        app.synced.sessions = vec![computer("local", "laptop", "/project", 1, false)];
        original
    });
    draw(cx);
    assert!(cx.debug_bounds("recent-dir-1").is_some());
    assert!(cx.debug_bounds("recent-dir-2").is_none());
    tap(cx, "location");
    draw(cx);
    assert!(cx.debug_bounds("dir-row-0").is_some());
    assert!(cx.debug_bounds("dir-row-1").is_none());
    tap(cx, "dir-dismiss");
    tap(cx, "recent-dir-0");
    view.update(cx, |app, cx| {
        assert!(!app.is_local_chat());
        assert_eq!(app.directory_workspace(), Workspace::Execution);
        assert_eq!(app.session.working_dir.as_deref(), Some("/project"));
        app.focus_tab(original, cx);
    });
    tap(cx, "location");
    draw(cx);
    assert!(cx.debug_bounds("dir-row-7").is_some());
    assert!(cx.debug_bounds("dir-row-8").is_none());
    let row = cx.debug_bounds("dir-row-0").unwrap().center();
    touch_at(cx, 101, TouchPhase::Started, row);
    touch_at(cx, 101, TouchPhase::Ended, row);
    view.read_with(cx, |app, _| {
        assert_eq!(app.directory_workspace(), Workspace::Persistent);
        assert_eq!(app.session.working_dir.as_deref(), Some("/vm/7"));
    });
}

#[gpui::test]
fn refresh_during_touch_does_not_turn_resume_into_cloud_start(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.session_list = vec![cloud("vm", "/shared", 1)];
        app.synced.sessions = vec![computer("local", "desk", "/shared", 2, false)];
        cx.notify();
    });
    draw(cx);
    let position = cx.debug_bounds("recent-dir-0").unwrap().center();
    touch_at(cx, 987, TouchPhase::Started, position);
    view.update(cx, |app, cx| {
        app.synced.sessions.clear();
        cx.notify();
    });
    draw(cx);
    touch_at(cx, 987, TouchPhase::Ended, position);
    view.read_with(cx, |app, _| {
        assert_eq!(app.tab_order.len(), 1);
        assert_eq!(app.session.working_dir.as_deref(), Some("/repo"));
    });
    touch_at(cx, 988, TouchPhase::Started, position);
    touch_at(cx, 988, TouchPhase::Ended, position);
    view.read_with(cx, |app, _| assert_eq!(app.session.working_dir.as_deref(), Some("/shared")));
}

#[gpui::test]
fn newly_live_session_or_account_cannot_inherit_a_held_folder_tap(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.synced.sessions = vec![computer("saved", "laptop", "/shared", 1, false)];
        cx.notify();
    });
    draw(cx);
    let position = cx.debug_bounds("recent-dir-0").unwrap().center();
    touch_at(cx, 111, TouchPhase::Started, position);
    view.update(cx, |app, cx| {
        app.synced.sessions.push(computer("other", "desk", "/shared", 2, true));
        cx.notify();
    });
    draw(cx);
    // The new computer's folder, not the live chat, now takes the first slot.
    assert!(cx.debug_bounds("recent-dir-0").unwrap().contains(&position));
    assert!(cx.debug_bounds("local-session-0").unwrap().top() > position.y);
    touch_at(cx, 111, TouchPhase::Ended, position);
    view.read_with(cx, |app, _| assert_eq!(app.tab_order.len(), 1));

    let position = cx.debug_bounds("recent-dir-1").unwrap().center();
    touch_at(cx, 112, TouchPhase::Started, position);
    view.update(cx, |app, cx| {
        app.invalidate_auth();
        cx.notify();
    });
    draw(cx);
    touch_at(cx, 112, TouchPhase::Ended, position);
    view.read_with(cx, |app, _| assert_eq!(app.tab_order.len(), 1));
}
