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

fn receiver(id: &str, host: &str, path: &str, time: i64) -> SyncedSession {
    let mut row = computer(id, host, path, time, true);
    row.context.get_or_insert_default().session_actions = true;
    row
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
                    if i < 15 {
                        receiver(&format!("fixture-{i}"), "dev", &path, i)
                    } else {
                        computer(&format!("fixture-{i}"), "dev", &path, i, false)
                    }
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
    let computers = [
        receiver("source", "laptop", "/code/app", 9),
        computer("offline", "desk", "/saved", 12, false),
    ];
    let ranking = Ranking::default();
    let mut dirs = common_dirs(&rows, computer_dirs(&computers, &ranking, |_| true), &ranking);
    assert_eq!(promote_repos(&mut dirs), 5);
    assert_eq!(dirs.iter().map(|d| d.path).collect::<Vec<_>>(),
        ["/code/app", "/saved", "/code/app", "/code/ui", "/other/app", "/home/jcode"]);
    assert!(dirs[0].host.is_none());
    assert_eq!(dirs[1].host, Some("desk"));
    assert!(dirs[1].receiver.is_none());
    assert_eq!(dirs[2].receiver.unwrap().session_id, "source");
}

#[test]
fn recent_chats_beat_stale_volume_and_phone_prompts_stay_on_their_host() {
    let now = 1_800_000_000_000;
    let mut rows: Vec<_> = (0..20).map(|n| cloud(&format!("old-{n}"), "/old", now - 6 * WEEK_MS as i64)).collect();
    rows.extend([cloud("shared", "/cloud", now), cloud("new", "/cloud", now - 1)]);
    let computers = [
        receiver("shared", "desk", "/projects/mobile", now - 2),
        receiver("shared", "laptop", "/projects/mobile", now - 3),
        computer("saved", "laptop", "/saved", now, false),
    ];
    let mut history = TabHistory::default();
    let source = |id: &str| ReviewSession::Computer { host: Some("laptop".into()), id: id.into() };
    history.record_mobile_prompt(source("shared"), now as u64);
    history.record_mobile_prompt(source("saved"), now as u64);
    let ranking = Ranking::new(now as u64, &history, std::iter::empty());
    let dirs = common_dirs(&rows, computer_dirs(&computers, &ranking, |_| true), &ranking);
    assert_eq!(dirs.iter().map(|d| (d.path, d.host)).collect::<Vec<_>>(), [
        ("/saved", Some("laptop")), ("/projects/mobile", Some("laptop")), ("/cloud", None),
        ("/projects/mobile", Some("desk")), ("/old", None),
    ]);
    // A completed mobile message can help on upgrade, without counting both
    // an on-device handoff and its receipt or boosting a Cloud namesake.
    let with_receipts = Ranking::new(now as u64, &history, [("laptop", "shared"), ("desk", "other")].into_iter());
    for host in [Some("laptop"), Some("desk"), None] {
        assert_eq!(with_receipts.score(host, "shared", now as u64), ranking.score(host, "shared", now as u64));
    }
    assert!(with_receipts.score(Some("desk"), "other", now as u64) > ranking.score(Some("desk"), "other", now as u64));
}

#[gpui::test]
fn repeated_mobile_prompts_surface_a_repo_beyond_the_first_seven(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let now = crate::app::sidebar::now_ms() as i64;
        app.session.session_list = (0..48).map(|n| cloud(&format!("vm-{n}"), &format!("/code/{}", n % 8), now)).collect();
        app.session.session_list.push(cloud("phone", "/code/jcode-mobile", now - 1));
        app.session.session_id = Some("phone".into());
        app.session.working_dir = Some("/code/jcode-mobile".into());
        app.send_prompt("First change".into(), vec![]);
        app.send_prompt("Follow up".into(), vec![]);
        app.new_tab(cx);
    });
    tap(cx, "recent-dir-0");
    view.read_with(cx, |app, _| {
        assert_eq!(app.session.working_dir.as_deref(), Some("/code/jcode-mobile"));
        assert!(app.session.session_id.is_none());
    });
}

#[gpui::test]
fn new_tab_shows_repos_before_connecting_and_pages_only_on_request(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.session_list = (0..80).map(|n| cloud(&format!("vm-{n}"), &format!("/code/{n}"), n)).collect();
        app.synced.sessions = vec![computer("saved", "desk", "/desk", 1, false)];
        app.new_tab(cx);
        assert!(app.session.session_id.is_none());
    });
    draw(cx);
    let list = cx.debug_bounds("start-suggestions").unwrap();
    let first = cx.debug_bounds("recent-dir-0").unwrap();
    assert!(cx.debug_bounds("common-repos").unwrap().bottom() <= first.top());
    assert!(first.top() >= list.top() && first.bottom() <= list.bottom());
    let button = cx.debug_bounds("more-folders").unwrap();
    assert!(cx.debug_bounds("recent-dir-6").unwrap().bottom() <= button.top());
    assert!(button.bottom() <= cx.debug_bounds("cloud-home").unwrap().top());
    assert!(cx.debug_bounds("home-login").unwrap().bottom() <= list.top());
    assert!(cx.debug_bounds("local-session-0").is_none());
    assert!(cx.debug_bounds("recent-dir-7").is_none());
    assert!(button.size.height >= px(44.));
    for (last, next) in [("recent-dir-18", "recent-dir-19"), ("recent-dir-30", "recent-dir-31")] {
        view.update(cx, |app, cx| {
            let max = app.suggestions_scroll.max_offset().y;
            app.suggestions_scroll.set_offset(point(px(0.), -max));
            cx.notify();
        });
        tap(cx, "more-folders");
        draw(cx);
        assert!(cx.debug_bounds(last).is_some());
        assert!(cx.debug_bounds(next).is_none());
        assert!(cx.debug_bounds("more-folders").unwrap().size.height >= px(44.));
    }
    view.update(cx, |app, cx| {
        app.new_tab(cx);
        app.composer.update(cx, |input, cx| input.set_text("ready to go", cx));
    });
    draw(cx);
    assert_eq!(cx.debug_bounds("recent-dir-0").unwrap().top(), first.top());
    assert!(cx.debug_bounds("recent-dir-7").is_none());
    tap(cx, "recent-dir-0");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.session.working_dir.as_deref(), Some("/code/79"));
        assert_eq!(app.composer.read(cx).text(), "ready to go");
        assert!(app.connection.is_none() && app.auto_send.is_none());
    });
}

#[gpui::test]
fn saved_repo_stays_on_new_tab_and_opens_only_its_chats_without_sending(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let fresh = view.update(cx, |app, cx| {
        let now = crate::app::sidebar::now_ms() as i64;
        // The laptop is online in another folder. None of this repo's 88
        // sessions is live, but 85 contain history and should count.
        app.synced.sessions = (0..88).map(|i| {
            let mut s = computer(&format!("saved-{i}"), " laptop ", "/projects/jcode-mobile/", now - i, false);
            if i >= 85 { s.message_count = Some(0); }
            s
        }).collect();
        app.synced.sessions.extend([
            receiver("other", "laptop", "/projects/jcode-mobile-tools", now),
            receiver("same-name", "desktop", "/projects/jcode-mobile", now),
            receiver("unnamed", " ", "/unnamed", now),
            computer("home", "other", "/home/alex", now, false),
        ]);
        app.session.session_list = vec![cloud("vm", "/projects/jcode-mobile", now)];
        app.new_tab(cx);
        app.composer.update(cx, |input, cx| input.set_text("My new prompt", cx));
        app.active_tab
    });
    draw(cx);
    assert!(cx.debug_bounds("common-repos").is_some());
    assert!(cx.debug_bounds("recent-dir-3").is_some());
    assert!(cx.debug_bounds("recent-dir-4").is_none());
    assert!(cx.debug_bounds("local-session-0").is_none());
    tap(cx, "recent-dir-0");
    draw(cx);
    assert!(cx.debug_bounds("drawer-all-chats").is_some());
    assert!(cx.debug_bounds("drawer-local-session-saved-0").is_some());
    view.read_with(cx, |app, cx| {
        assert_eq!(app.synced.folder_scope, Some(("laptop".into(), "/projects/jcode-mobile".into())));
        assert_eq!(app.active_tab, fresh);
        assert!(app.session.session_id.is_none() && app.session.selected_repo.is_none());
        assert_eq!(app.composer.read(cx).text(), "My new prompt");
        assert!(!app.is_local_chat() && app.connection.is_none() && app.auto_send.is_none());
        assert_eq!(app.debug_share_probe.submitted_count, 0);
    });
}

#[gpui::test]
fn machine_homes_start_in_place_without_history_or_cwd(cx: &mut TestAppContext) {
    use crate::app::ios_feel::overlay_coverage::session_shortcut_tests::{Reply::*, api};
    let _settings = crate::system::settings_fixture(1.6, true, true);
    let (view, cx) = mount(cx);
    cx.simulate_resize(size(px(320.), px(700.)));
    let (base, server) = api("local_home", "fresh-home", &[Running, Done, LiveWindow]);
    let tab = view.update(cx, |app, cx| {
        app.device = Some((320., 700.));
        let mut blank = receiver("parent", "laptop", "", 20);
        blank.message_count = Some(0);
        blank.cwd = None;
        app.synced.sessions = vec![
            receiver("work", "workstation-with-a-very-long-host-name", "", 99),
            receiver("ambiguous", "laptop", "", 50),
            computer("ambiguous", "laptop", "", 50, false),
            receiver("older", "laptop", "", 10), blank,
            computer("legacy", "desktop", "/home/alex", 80, true),
            computer("saved", "other", "/home/alex", 90, false),
        ];
        app.new_tab(cx);
        app.composer.update(cx, |input, cx| input.set_text("Keep this draft", cx));
        let account = app.account.as_mut().unwrap();
        account.email = Some("an-extra-long-account-name-for-this-narrow-screen@example.test".into());
        account.api_base = base;
        account.api_key = "action-test".into();
        app.offline = false;
        app.active_tab
    });
    draw(cx);
    assert!(cx.debug_bounds("recent-dir-0").is_none());
    assert!(cx.debug_bounds("local-session-0").is_none());
    assert!(cx.debug_bounds("computer-home-2").is_none());
    let login = cx.debug_bounds("home-login").unwrap();
    assert!(login.left() >= px(16.) && login.right() <= px(304.));
    let first = cx.debug_bounds("computer-home-0").unwrap();
    let next = cx.debug_bounds("computer-home-1").unwrap();
    assert!(first.size.height >= px(44.) && first.bottom() < next.top());
    assert!(next.left() >= px(16.) && next.right() <= px(304.));
    tap(cx, "computer-home-0");
    draw(cx);
    assert!(cx.debug_bounds("start-suggestions").is_none());
    assert!(cx.debug_bounds("home-login").is_none());
    assert!(cx.debug_bounds("pending-location").is_some());
    cx.simulate_input("!");
    view.read_with(cx, |app, _| {
        assert_eq!(app.session.selected_repo.as_deref(), Some("~"));
        assert!(app.session.working_dir.is_none() && app.session.session_id.is_none());
    });
    cx.executor().advance_clock(std::time::Duration::from_millis(150));
    cx.dispatcher.run_until_parked();
    server.join().unwrap();
    view.update(cx, |app, cx| {
        app.offline = true;
        assert_eq!(app.active_tab, tab);
        assert_eq!(app.tab_order.len(), 2);
        assert_eq!(app.session.session_id.as_deref(), Some("fresh-home"));
        assert_eq!(app.local_chat_host(), Some("laptop"));
        assert_eq!(app.composer.read(cx).text(), "Keep this draft!");
        assert!(app.session.transcript.is_empty() && app.auto_send.is_none());
    });
}

#[gpui::test]
fn held_home_tap_cannot_switch_computers(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.synced.sessions = vec![receiver("one", "desk", "", 1)];
        app.new_tab(cx);
    });
    draw(cx);
    let position = cx.debug_bounds("computer-home-0").unwrap().center();
    touch_at(cx, 93, TouchPhase::Started, position);
    view.update(cx, |app, cx| {
        app.synced.sessions = vec![receiver("two", "laptop", "", 2)];
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("computer-home-0").unwrap().contains(&position));
    touch_at(cx, 93, TouchPhase::Ended, position);
    view.read_with(cx, |app, _| {
        assert!(!app.is_local_chat() && app.session.selected_repo.is_none());
        assert!(app.test_toast().is_none(), "the replacement must not receive the tap");
    });
}

#[gpui::test]
fn cloud_home_bypasses_saved_default_and_running_chat(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let tab = view.update(cx, |app, cx| {
        app.prefs.default_dir = Some("/preferred".into());
        let mut running = cloud("prior", "/home/ec2-user/", 42);
        running.status = "running".into();
        app.session.session_list = vec![running];
        app.new_tab(cx);
        app.composer.update(cx, |input, cx| input.set_text("Start fresh", cx));
        app.active_tab
    });
    draw(cx);
    assert!(cx.debug_bounds("recent-dir-0").is_none());
    assert!(cx.debug_bounds("suggested-session-0").is_none());
    tap(cx, "cloud-home");
    draw(cx);
    assert!(cx.debug_bounds("start-suggestions").is_none());
    view.read_with(cx, |app, cx| {
        assert_eq!(app.active_tab, tab);
        assert_eq!(app.directory_workspace(), Workspace::Persistent);
        assert!(app.session.requested_home && app.session.session_id.is_none());
        assert!(app.new_session_dir(None, None, None).is_none());
        assert!(app.session.working_dir.is_none() && app.auto_send.is_none());
        assert_eq!(app.composer.read(cx).text(), "Start fresh");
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
        // The newest receiver has conflicting presence. Use the other
        // verified source in this folder, not a saved or ambiguous chat.
        app.synced.sessions = vec![
            computer("saved", "laptop", "/projects/app", 30, false),
            receiver("ambiguous", "laptop", "/projects/app", 20),
            computer("ambiguous", "laptop", "/projects/app", 20, false),
            receiver("parent", "laptop", "/projects/app", 10),
        ];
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
        app.synced.sessions = vec![receiver("parent", "laptop", "/projects/app", 10)];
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
        receiver("old", "desk", "/repo", 1),
        receiver("live", "desk", "/repo", 2),
        receiver("other", "laptop", "/repo", 80),
        receiver("other", "laptop", "/repo", 80),
        receiver("", "laptop", "/missing-id", 9),
        receiver("no-path", "desk", "  ", 9),
        receiver("root", "laptop", "/", 1),
    ];
    computers.extend(serde_json::from_value::<Vec<SyncedSession>>(json!([
        {"session_id":"metadata", "source":"local", "cwd":"/empty", "message_count":0, "live":true},
        {"session_id":"foreign", "source":"cloud", "cwd":"/not-local", "message_count":3},
        {"session_id":"legacy", "source":"local", "cwd":"/", "transcript_bytes":90},
    ])).unwrap());
    let mut cloud = vec![cloud("vm", "/repo", 70), cloud("child", "/child", 99)];
    cloud[1].parent_session_id = Some("vm".into());
    let ranking = Ranking::default();
    let dirs = common_dirs(&cloud, computer_dirs(&computers, &ranking, |_| true), &ranking);
    let rows: Vec<_> = dirs.iter().map(|d| {
        (d.path, d.uses, d.latest, d.receiver.map(|s| s.session_id.as_str()))
    }).collect();
    assert_eq!(rows, [
        ("/repo", 3, 50, Some("live")),
        ("/repo", 1, 80, Some("other")),
        ("/repo", 1, 70, None),
        ("/", 1, 1, Some("root")),
    ]);
    assert_eq!(dirs[3].location(), ("/".into(), None));
}

#[gpui::test]
fn losing_start_support_during_a_tap_cannot_open_the_chat(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let home = view.update(cx, |app, cx| {
        app.composer.update(cx, |input, cx| input.set_text("Cloud draft", cx));
        // The current Cloud folder is hidden. Only the laptop can start here.
        app.session.session_list = vec![cloud("vm", "/repo/", 100)];
        app.synced.sessions = vec![
            computer("other", "desktop", "/repo", 1, false),
            receiver("live", "laptop", "/repo/", 2),
        ];
        cx.notify();
        app.active_tab
    });
    draw(cx);
    assert!(cx.debug_bounds("recent-dir-1").is_some());
    assert!(cx.debug_bounds("recent-dir-2").is_none());
    let position = cx.debug_bounds("recent-dir-0").unwrap().center();
    touch_at(cx, 991, TouchPhase::Started, position);
    view.update(cx, |app, cx| {
        app.synced.sessions[1].context = None;
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("recent-dir-0").unwrap().contains(&position));
    assert!(cx.debug_bounds("computer-home-0").is_none());
    assert!(cx.debug_bounds("local-session-0").is_none());
    touch_at(cx, 991, TouchPhase::Ended, position);
    view.read_with(cx, |app, cx| {
        assert_eq!(app.tab_order, [home]);
        assert!(app.synced.folder_scope.is_none());
        assert!(!app.is_local_chat() && app.session.selected_repo.is_none());
        assert_eq!(app.composer.read(cx).text(), "Cloud draft");
        assert!(app.test_toast().is_none());
    });
    tap(cx, "recent-dir-0");
    view.read_with(cx, |app, _| {
        assert_eq!(app.synced.folder_scope, Some(("laptop".into(), "/repo".into())));
    });
}

#[gpui::test]
fn scroll_to_last_synced_folder_on_narrow_phone_with_large_text(cx: &mut TestAppContext) {
    use crate::app::ios_feel::overlay_coverage::session_shortcut_tests::{Reply::*, api};
    let _settings = crate::system::settings_fixture(1.6, true, true);
    let (view, cx) = mount(cx);
    cx.simulate_resize(size(px(320.), px(700.)));
    let path = "/Users/alex/projects/a-very-long-folder-name-that-must-not-push-start-offscreen";
    let (base, server) = api("local_repo", "new", &[Done, LiveWindow]);
    view.update(cx, |app, cx| {
        app.device = Some((320., 700.));
        app.session.session_list = (0..6).map(|n| cloud(&format!("vm-{n}"), "/home/jcode", n)).collect();
        app.synced.sessions = (0..426).map(|n| {
            computer(&format!("s-{n}"), "desk", &format!("/projects/{}", n % 9), n, false)
        }).collect();
        for n in 0..9 {
            app.synced.sessions.push(receiver(&format!("live-{n}"), "desk", &format!("/projects/{n}"), n));
        }
        // A live but empty receiver can start here. The saved conversations
        // count for ranking, but neither one is a destination for this tap.
        let mut blank = receiver("parent", "laptop", path, 3);
        blank.message_count = Some(0);
        app.synced.sessions.extend([blank, computer("older", "laptop", path, 1, false),
            computer("latest", "laptop", path, 2, false)]);
        let account = app.account.as_mut().unwrap();
        account.api_base = base;
        account.api_key = "action-test".into();
        app.offline = false;
        cx.notify();
    });
    draw(cx);
    let list = cx.debug_bounds("start-suggestions").unwrap();
    assert!(cx.debug_bounds("recent-dir-7").is_none());
    let scroll_to = |cx: &mut gpui::VisualTestContext, target: &'static str| {
        for _ in 0..15 {
            if cx.debug_bounds(target).unwrap().bottom() <= list.bottom() { break; }
            cx.simulate_event(ScrollWheelEvent {
                position: list.center(),
                delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
                touch_phase: TouchPhase::Moved,
                modifiers: Default::default(),
            });
            draw(cx);
        }
    };
    scroll_to(cx, "more-folders");
    tap(cx, "more-folders");
    draw(cx);
    assert!(cx.debug_bounds("more-folders").is_none());
    assert!(cx.debug_bounds("recent-dir-9").unwrap().top() > list.bottom());
    assert!(cx.debug_bounds("recent-dir-10").is_some(), "the non-project home stays in More folders");
    assert!(cx.debug_bounds("recent-dir-11").is_none());
    scroll_to(cx, "recent-dir-9");
    let last = cx.debug_bounds("recent-dir-9").unwrap();
    assert!(last.left() >= list.left() && last.right() <= list.right());
    assert!(last.top() >= list.top() && last.bottom() <= list.bottom());
    assert!(last.size.height > px(52.) && last.top() > cx.debug_bounds("recent-dir-8").unwrap().bottom());
    touch_at(cx, 99, TouchPhase::Started, last.center());
    touch_at(cx, 99, TouchPhase::Ended, last.center());
    cx.dispatcher.run_until_parked();
    server.join().unwrap();
    view.update(cx, |app, _| {
        app.offline = true;
        assert!(app.is_local_chat() && app.connection.is_none() && app.auto_send.is_none());
        assert_eq!(app.session.session_id.as_deref(), Some("new"));
        assert_eq!(app.local_chat_host(), Some("laptop"));
        assert!(app.session.transcript.is_empty() && app.parked.is_empty());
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
        app.synced.sessions = vec![receiver("local", "laptop", "/project", 1)];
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
fn refresh_during_touch_does_not_turn_computer_start_into_cloud_start(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.session_list = vec![cloud("vm", "/shared", 1)];
        app.synced.sessions = vec![receiver("local", "desk", "/shared", 2)];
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
        app.synced.sessions = vec![receiver("original", "laptop", "/shared", 1)];
        cx.notify();
    });
    draw(cx);
    let position = cx.debug_bounds("recent-dir-0").unwrap().center();
    touch_at(cx, 111, TouchPhase::Started, position);
    view.update(cx, |app, cx| {
        app.synced.sessions.push(receiver("other", "desk", "/shared", 2));
        cx.notify();
    });
    draw(cx);
    // The new computer's folder, not the live chat, now takes the first slot.
    assert!(cx.debug_bounds("recent-dir-0").unwrap().contains(&position));
    assert!(cx.debug_bounds("computer-home-0").unwrap().top() > position.y);
    touch_at(cx, 111, TouchPhase::Ended, position);
    view.read_with(cx, |app, _| {
        assert_eq!(app.tab_order.len(), 1);
        assert!(app.test_toast().is_none());
    });

    let position = cx.debug_bounds("recent-dir-1").unwrap().center();
    touch_at(cx, 112, TouchPhase::Started, position);
    view.update(cx, |app, cx| {
        app.invalidate_auth();
        cx.notify();
    });
    draw(cx);
    touch_at(cx, 112, TouchPhase::Ended, position);
    view.read_with(cx, |app, _| {
        assert_eq!(app.tab_order.len(), 1);
        assert!(app.test_toast().is_none());
    });
}
