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
    assert!(cx.debug_bounds("local-session-0").unwrap().contains(&position));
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
