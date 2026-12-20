//! Desktop map insertions share the shortcut command and inventory paths.
use super::*;
use crate::app::SessionShortcut;
use crate::app::ios_feel::overlay_coverage::session_shortcut_tests::{Reply, Reply::*, api};
use crate::app::navigation_coverage::input;
use crate::system::settings_fixture;
use gpui::{Entity, MouseButton, PlatformInput, VisualTestContext, point, size};
use std::time::{Duration, Instant};

#[gpui::test]
fn stack_gap_drag_and_click_starts_a_real_computer_neighbor(cx: &mut TestAppContext) {
    let _settings = settings_fixture(1., false, false);
    cx.executor().allow_parking();
    let (view, cx) = mount(cx);
    cx.simulate_resize(size(px(1280.), px(800.)));
    cx.update(|window, _| window.set_emulate_touch_from_mouse(false));
    let (base, server) = api("local_repo", "stack-gap-result", &[Done, Live, History]);
    view.update(cx, |app, cx| {
        app.device = None;
        let account = app.account.as_mut().unwrap();
        account.api_key = "action-test".into();
        account.api_base = base;
        app.composer
            .update(cx, |i, cx| i.set_text("cloud draft", cx));
        let mut parent = tile("parent", "laptop", [1, 1, 1, 1], "focused");
        parent.context.get_or_insert_default().session_actions = true;
        app.seed_startup_local(&parent, cx);
        app.seed_startup_local(&tile("below", "laptop", [1, 1, 1, 2], ""), cx);
        app.seed_startup_local(&tile("right", "laptop", [1, 1, 2, 1], ""), cx);
        app.map.show_for_test();
        cx.notify();
    });
    draw(cx);
    let start = cx.debug_bounds("map-gap-1-2").unwrap().center();
    let top = cx.debug_bounds("map-card-1").unwrap();
    let below = cx.debug_bounds("map-card-2").unwrap();
    assert!(top.bottom() < start.y && start.y < below.top());
    assert!((start.x - top.center().x).abs() <= px(1.));
    let across = cx.debug_bounds("map-gap-2-3").unwrap().center();
    assert!(below.right() < across.x && across.x < cx.debug_bounds("map-card-3").unwrap().left());
    let end = start + point(px(33.), px(25.));
    input(
        cx,
        PlatformInput::MouseDown(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: start,
            ..Default::default()
        }),
    );
    input(
        cx,
        PlatformInput::MouseMove(gpui::MouseMoveEvent {
            pressed_button: Some(MouseButton::Left),
            position: end,
            ..Default::default()
        }),
    );
    input(
        cx,
        PlatformInput::MouseUp(gpui::MouseUpEvent {
            button: MouseButton::Left,
            position: end,
            ..Default::default()
        }),
    );
    assert_eq!(cx.debug_bounds("map-gap-1-2").unwrap().center(), end);
    view.update(cx, |app, _| {
        assert!(app.map.open() && app.synced.starting_sessions.is_empty());
        app.offline = false;
    });
    let started = Instant::now();
    tap(cx, "map-gap-1-2");
    // The tap itself commits focus, before advancing the test clock. Under
    // load, wall time may already have elapsed for the closing animation.
    view.read_with(cx, |app, _| {
        assert!(!app.map.open());
        assert_eq!(app.active_tab, 4);
    });
    draw(cx);
    view.read_with(cx, |app, _| {
        assert_eq!(app.active_tab, 4);
        assert_eq!(app.tab_neighbors(), (Some(1), Some(2)));
        assert!(app.is_local_chat() && app.connection.is_none());
    });
    let visible = started.elapsed();
    // The loopback fixture checks the sole POST has kind local_repo and the
    // parked source's ID, then serves the receipt, lookup and transcript. No
    // advancement of the test clock: a done receipt must not incur a timer.
    cx.dispatcher.run_until_parked();
    assert!(view.read_with(cx, |app, _| app.local_chat_ready(&app.session)));
    eprintln!(
        "gap loopback: first draw {visible:?}, ready {:?}, scheduler advance 0ms",
        started.elapsed()
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !view.read_with(cx, |app, _| app.has_local_history(4)) {
        assert!(Instant::now() < deadline, "missing computer result");
        cx.dispatcher.run_until_parked();
        std::thread::sleep(Duration::from_millis(1));
    }
    server.join().unwrap();
    view.update(cx, |app, cx| {
        app.offline = true;
        assert_eq!(app.active_tab, 4);
        assert_eq!(app.session.session_id.as_deref(), Some("stack-gap-result"));
        assert!(app.is_local_chat() && app.connection.is_none());
        assert!(app.laptop_tile(4).is_none());
        assert_eq!(app.tab_neighbors(), (Some(1), Some(2)));
        assert!(app.composer.read(cx).text().is_empty());
        app.focus_tab(0, cx);
        assert_eq!(app.composer.read(cx).text(), "cloud draft");
        app.map.show_for_test();
        cx.notify();
    });
    draw(cx);
    let top = cx.debug_bounds("map-card-1").unwrap();
    let inserted = cx.debug_bounds("map-card-4").unwrap();
    let below = cx.debug_bounds("map-card-2").unwrap();
    assert_eq!(
        (top.left(), below.left()),
        (inserted.left(), inserted.left())
    );
    assert!(top.bottom() < inserted.top() && inserted.bottom() < below.top());
    assert!(cx.debug_bounds("map-gap-1-4").is_some());
    assert!(cx.debug_bounds("map-gap-4-2").is_some());
    cx.executor().forbid_parking();
}

fn waiting_gap<'a>(
    cx: &'a mut TestAppContext,
    reads: &[Reply],
) -> (
    Entity<MobileApp>,
    &'a mut VisualTestContext,
    std::thread::JoinHandle<()>,
) {
    let (view, cx) = mount(cx);
    let (base, server) = api("local_repo", "neighbor", reads);
    view.update(cx, |app, cx| {
        let account = app.account.as_mut().unwrap();
        account.api_key = "action-test".into();
        account.api_base = base;
        app.composer.update(cx, |i, cx| i.set_text("original", cx));
        let mut parent = tile("parent", "laptop", [1, 1, 1, 1], "focused");
        parent.context.get_or_insert_default().session_actions = true;
        app.seed_startup_local(&parent, cx);
        app.seed_startup_local(&tile("next", "laptop", [1, 1, 2, 1], ""), cx);
        app.map.show_for_test();
        app.offline = false;
        cx.notify();
    });
    tap(cx, "map-gap-1-2");
    cx.dispatcher.run_until_parked();
    draw(cx);
    assert!(cx.debug_bounds("chat-composer").is_some());
    assert!(cx.debug_bounds("location").is_none());
    tap(cx, "composer-input");
    let editor = view.read_with(cx, |app, _| app.composer.clone());
    cx.update(|window, cx| {
        editor.update(cx, |input, cx| {
            assert!(input.is_focused(window));
            input.sim_insert("still typing", window, cx);
        });
    });
    view.update(cx, |app, cx| {
        assert_eq!(app.active_tab, 3);
        assert_eq!(app.tab_neighbors(), (Some(1), Some(2)));
        assert_eq!(app.session.computer_draft.as_deref(), Some("laptop"));
        assert!(app.session.session_id.is_none() && app.computer_session(3).is_none());
        assert!(app.is_local_chat() && !app.local_chat_ready(&app.session));
        assert!(!app.tab_shortcut(3, SessionShortcut::Repo).available());
        app.send_draft(cx);
        app.reconnect(cx);
        assert_eq!(app.composer.read(cx).text(), "still typing");
        assert!(app.connection.is_none() && app.auto_send.is_none());
    });
    (view, cx, server)
}

#[gpui::test]
fn slow_gap_preserves_editor_and_merges_inventory_without_replaying(cx: &mut TestAppContext) {
    let _settings = settings_fixture(1., true, false);
    cx.executor().allow_parking();
    let (view, cx, server) = waiting_gap(cx, &[Queued, Running, Running, Done, Missing, NotLive, NotLive, Live, History]);
    cx.update(|window, cx| {
        view.update(cx, |app, cx| {
            let duplicate = app.tab_shortcut(1, SessionShortcut::Repo);
            app.run_shortcut(&duplicate, window, cx);
            assert_eq!(app.tab_order.len(), 4);
            app.attach
                .pending
                .push(SessionImage::new("image/jpeg", vec![1]));
            app.focus_tab(0, cx);
            assert_eq!(app.composer.read(cx).text(), "original");
            app.focus_tab(3, cx);
            app.send_draft(cx);
            assert!(app.connection.is_none() && app.session.session_id.is_none());
            assert_eq!(app.composer.read(cx).text(), "still typing");
            app.focus_tab(0, cx);
            app.close_tab(2, cx); // Closing an unrelated neighbor cannot cancel the launch.
        })
    });
    // Both first progress signals restore the 150ms check. Seeing the same
    // stage twice must still back off. Done switches to metadata immediately.
    for ms in [150, 150, 300, 150, 150, 299] {
        cx.executor().advance_clock(Duration::from_millis(ms));
        cx.dispatcher.run_until_parked();
        view.read_with(cx, |app, _| {
            assert!(app.tab_session(3).unwrap().session_id.is_none())
        });
    }
    view.update(cx, |app, cx| {
        let discovered = tile("neighbor", "laptop", [1, 2, 1, 1], "");
        let parent = app.computer_session(1).unwrap().clone();
        catalog(app, vec![parent, discovered], false, cx);
        assert!(app.computer_session(4).is_some());
    });
    cx.executor().advance_clock(Duration::from_millis(1));
    cx.dispatcher.run_until_parked();
    view.update(cx, |app, cx| {
        assert_eq!(app.active_tab, 0, "late receipt stole focus");
        assert_eq!(app.composer.read(cx).text(), "original");
        assert_eq!(app.tab_order, [0, 1, 3]);
        assert_eq!(app.computer_session(3).unwrap().session_id, "neighbor");
        assert_eq!(app.laptop_tile(3).unwrap().workspace(), ("laptop", 1, 2));
        assert!(app.computer_session(4).is_none());
        app.focus_tab(3, cx);
        assert!(app.session.computer_draft.is_none());
        assert!(app.is_local_chat() && app.local_chat_ready(&app.session));
        assert!(app.connection.is_none() && app.auto_send.is_none());
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !view.read_with(cx, |app, _| app.has_local_history(3)) {
        assert!(Instant::now() < deadline, "parked result did not activate");
        cx.dispatcher.run_until_parked();
        std::thread::sleep(Duration::from_millis(1));
    }
    server.join().unwrap();
    view.update(cx, |app, cx| {
        app.offline = true;
        assert_eq!(app.composer.read(cx).text(), "still typing");
        assert_eq!(app.attach.pending.len(), 1);
        assert_eq!(app.debug_share_probe.submitted_count, 0);
    });
    cx.executor().forbid_parking();
}

#[gpui::test]
fn failed_or_stale_gap_never_attaches_or_retargets_a_draft(cx: &mut TestAppContext) {
    let _settings = settings_fixture(1., true, false);
    for case in [
        "failed",
        "wrong host",
        "revoked",
        "asleep",
        "Cloud collision",
        "source closed",
        "closed",
        "replaced",
        "logout",
    ] {
        let replies: &[Reply] = match case {
            "failed" => &[Running, Failed],
            "wrong host" => &[Running, Done, OtherHost],
            "Cloud collision" => &[Running, Done, Live],
            _ => &[Running],
        };
        let (view, cx, server) = waiting_gap(cx, replies);
        view.update(cx, |app, cx| match case {
            "revoked" => {
                let mut source = app.computer_session(1).unwrap().clone();
                source.context = None;
                app.apply_local_poll(
                    1,
                    Ok(mobile_sync::SyncedTranscript {
                        session: source,
                        messages: vec![],
                    }),
                    None,
                );
            }
            "asleep" => {
                let mut source = app.computer_session(1).unwrap().clone();
                source.live = false;
                source.updated_at_ms = Some(100);
                catalog(app, vec![source], false, cx);
            }
            "Cloud collision" => {
                let mut cloud = SessionState::default();
                cloud.session_id = Some("neighbor".into());
                assert_eq!(app.seed_startup_tab(cloud, cx), Some(4));
            }
            "source closed" => app.close_tab(1, cx),
            "closed" => {
                app.focus_tab(0, cx);
                app.close_tab(3, cx);
            }
            "replaced" => {
                app.session = SessionState::default();
                app.session.session_id = Some("replacement".into());
            }
            "logout" => {
                let account = app.account.clone().unwrap();
                app.offline = true;
                app.sign_out(cx);
                app.adopt_account(account, cx);
            }
            _ => {}
        });
        cx.executor().advance_clock(Duration::from_millis(150));
        cx.dispatcher.run_until_parked();
        server.join().unwrap();
        view.update(cx, |app, cx| {
            assert!(app.synced.starting_sessions.is_empty(), "{case}");
            assert!(app.computer_session(3).is_none() && app.connection.is_none());
            if case == "Cloud collision" {
                assert!(app.tab_session(4).is_some() && app.computer_session(4).is_none());
            }
            match case {
                "closed" => assert_eq!(app.composer.read(cx).text(), "original"),
                "replaced" => assert_eq!(app.session.session_id.as_deref(), Some("replacement")),
                "logout" => {
                    assert!(app.waiting_for_layout() && app.composer.read(cx).text().is_empty())
                }
                _ => {
                    assert!(
                        matches!(app.session.phase, ConnectionPhase::Failed { .. }),
                        "{case}"
                    );
                    assert!(app.session.error_banner.is_some());
                    app.reconnect(cx);
                    app.send_draft(cx);
                    assert!(app.is_local_chat() && app.connection.is_none());
                    assert_eq!(app.composer.read(cx).text(), "still typing");
                }
            }
            assert_eq!(app.debug_share_probe.submitted_count, 0);
            app.offline = true;
        });
    }
}

#[gpui::test]
fn gap_placement_follows_real_windows_but_never_provides_focus(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let left = tile("left", "alpha", [1, 1, 1, 1], "focused");
    let right = tile("right", "alpha", [1, 1, 2, 1], "");
    let mut child = legacy();
    child.session_id = "child".into();
    child.host = Some("alpha".into());
    view.update(cx, |app, cx| {
        for session in [&left, &right] {
            app.seed_startup_local(session, cx);
        }
        assert!(app.insert_workspace_tab_after(1, cx));
        app.bind_computer_draft(3, child.clone().into(), cx).unwrap();
        app.composer
            .update(cx, |i, cx| i.set_text("headless draft", cx));
        app.refresh_laptop_tiles(&[right.clone(), left.clone(), child.clone()]);
        assert_eq!(app.tab_neighbors(), (Some(1), Some(2)));
        assert!(app.laptop_tile(3).is_none());
        app.map.show_for_test();
        cx.notify();
    });
    draw(cx);
    let a = cx.debug_bounds("map-card-1").unwrap();
    let b = cx.debug_bounds("map-card-3").unwrap();
    let c = cx.debug_bounds("map-card-2").unwrap();
    assert!(a.right() < b.left() && b.right() < c.left());
    assert_eq!((a.top(), c.top()), (b.top(), b.top()));
    view.update(cx, |app, cx| {
        let below = tile("right", "alpha", [1, 1, 1, 2], "");
        app.refresh_laptop_tiles(&[left.clone(), below, child.clone()]);
        assert_eq!(app.tab_neighbors(), (Some(1), Some(2)));
        cx.notify();
    });
    draw(cx);
    let a = cx.debug_bounds("map-card-1").unwrap();
    let b = cx.debug_bounds("map-card-3").unwrap();
    let c = cx.debug_bounds("map-card-2").unwrap();
    assert!(a.bottom() < b.top() && b.bottom() < c.top());
    view.update(cx, |app, cx| {
        let moved = tile("left", "alpha", [1, 2, 1, 1], "focused");
        app.refresh_laptop_tiles(&[moved, right.clone(), child.clone()]);
        assert_eq!(app.tab_neighbors(), (Some(1), None));
        app.map.set_open(false);
        app.swipe.touch_phase(gpui::TouchPhase::Started);
        assert!(app.swipe.feed(-280., 0., Instant::now()));
        app.finish_panel_lift(cx);
        assert_eq!(app.tab_order.len(), 4, "desktop edge opened a Cloud tab");
        assert_eq!(app.active_tab, 3);
        // The child acquires a real window elsewhere. Its subsequent loss
        // must not resurrect the old placement or transfer a focus signal.
        let real = tile("child", "alpha", [2, 3, 3, 1], "");
        app.refresh_laptop_tiles(&[left.clone(), right.clone(), real]);
        assert_eq!(app.tab_neighbors(), (None, None));
        assert_eq!(app.laptop_tile(3).unwrap().workspace(), ("alpha", 2, 3));
        app.refresh_laptop_tiles(&[left, right, child]);
        assert!(app.workspace_anchor(3).is_none());
        assert_eq!(app.tab_neighbors(), (Some(0), None));
        assert!(app.can_overscroll_to_new_session());
        assert_eq!(app.active_tab, 3);
        assert_eq!(app.composer.read(cx).text(), "headless draft");
    });
}

#[gpui::test]
fn unsupported_gaps_do_not_cross_workspaces_or_fall_back_to_cloud(cx: &mut TestAppContext) {
    let _settings = settings_fixture(1., true, false);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        catalog(app, desktop(), false, cx);
        app.composer
            .update(cx, |i, cx| i.set_text("still local", cx));
    });
    for selector in ["map-gap-5-3", "map-gap-3-4", "map-gap-7-0"] {
        view.update(cx, |app, cx| app.show_session_map(cx));
        draw(cx);
        for boundary in ["map-gap-4-6", "map-gap-6-2", "map-gap-2-1", "map-gap-1-7"] {
            assert!(cx.debug_bounds(boundary).is_none(), "{boundary}");
        }
        tap(cx, selector);
        draw(cx);
        view.read_with(cx, |app, cx| {
            assert_eq!(app.tab_order, [5, 3, 4, 6, 2, 1, 7, 0]);
            assert_eq!(app.active_tab, 5);
            assert!(app.synced.starting_sessions.is_empty());
            assert!(app.synced.shortcut_sheet.is_none());
            assert_eq!(app.composer.read(cx).text(), "still local");
        });
    }
    // The opposite direction has a real Cloud source. A parked Cloud tab
    // between two computer sessions should still insert beside itself.
    cx.simulate_resize(size(px(320.), px(568.)));
    view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        let mut another = legacy();
        another.session_id = "unpositioned".into();
        app.seed_startup_local(&another, cx);
        app.map.show_for_test();
        cx.notify();
    });
    tap(cx, "map-gap-0-8");
    view.update(cx, |app, cx| {
        assert!(!app.is_local_chat());
        assert_eq!(app.active_tab, 9);
        assert_eq!(app.tab_neighbors(), (Some(0), Some(8)));
        assert!(app.synced.shortcut_sheet.is_none());
        app.focus_tab(5, cx);
        assert_eq!(app.composer.read(cx).text(), "still local");
    });
}
