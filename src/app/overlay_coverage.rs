//! Offline overlay semantic inventory. Raw touch and clipboard use GPUI's test platform only.
use super::*;
use crate::app::{SafeArea, init, lifecycle_coverage::fixture_account};
use gpui::{PlatformInput, TestAppContext, TouchEvent, TouchId, VisualTestContext, point, size};
use jcode_mobile_core::{Role, SessionImage, TranscriptEntry, Workspace};
use std::time::Duration;

#[path = "session_shortcut_tests.rs"]
pub(in crate::app) mod session_shortcut_tests;

const DRAFT: &str = "Preserve composer 👩🏽‍💻 e\u{301}";
const ANSWER: &str = "Answer 👩🏽‍💻 e\u{301}\nsecond line";

fn entry(id: u64, role: Role, text: &str) -> TranscriptEntry {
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
fn setup(cx: &mut TestAppContext) -> (Entity<MobileApp>, &mut VisualTestContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut app = MobileApp::new_offline(
            SafeArea {
                top: 20.,
                bottom: 0.,
            },
            window,
            cx,
        );
        app.screen = Screen::Chat;
        app.device = Some((390., 844.));
        app.session.transcript = vec![
            entry(1, Role::Assistant, "No prompt yet"),
            entry(2, Role::User, "First prompt"),
            entry(3, Role::Assistant, ANSWER),
            entry(4, Role::User, "Second prompt"),
        ];
        app.composer
            .update(cx, |input, cx| input.set_text(DRAFT, cx));
        app
    });
    cx.simulate_resize(size(px(390.), px(844.)));
    draw(cx);
    (view, cx)
}
fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
}
fn touch(cx: &mut VisualTestContext, phase: TouchPhase, at: Point<Pixels>) {
    cx.update(|window, cx| {
        window.dispatch_event(
            PlatformInput::Touch(TouchEvent {
                id: TouchId(72),
                phase,
                position: at,
                predicted_position: None,
                force: Some(0.5),
            }),
            cx,
        );
        window.draw(cx).clear(cx);
    });
}
fn tap(cx: &mut VisualTestContext, selector: &'static str) {
    let at = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"))
        .center();
    touch(cx, TouchPhase::Started, at);
    touch(cx, TouchPhase::Ended, at);
}
fn open_menu(view: &Entity<MobileApp>, cx: &mut VisualTestContext, id: u64) {
    view.update(cx, |app, cx| {
        app.feel.menu = Some(MsgMenu {
            tab: app.active_tab,
            entry: Some(id),
            at: point(px(160.), px(240.)),
            closing: false,
        });
        app.feel.menu_anim = 1.;
        cx.notify();
    });
    draw(cx);
}
fn settle_keyboard(view: &Entity<MobileApp>, cx: &mut VisualTestContext) {
    draw(cx);
    view.update(cx, |app, cx| {
        app.inset_anim = None;
        cx.notify();
    });
    draw(cx);
}

#[gpui::test]
fn transcript_menu_has_selection_fork_and_fresh_session_actions(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    open_menu(&view, cx, 3);
    for selector in ["msg-select", "msg-fork", "msg-map", "msg-new-repo", "msg-new-home"] {
        assert!(cx.debug_bounds(selector).is_some(), "missing {selector}");
    }
    for selector in ["msg-copy", "msg-retry", "msg-share"] {
        assert!(cx.debug_bounds(selector).is_none(), "obsolete action {selector}");
    }
    view.read_with(cx, |app, _| {
        assert_eq!(app.entry_text(3).as_deref(), Some(ANSWER));
        assert_eq!(app.entry_text(999), None);
    });
}

#[gpui::test]
fn both_hold_menus_open_workspace_map_without_switching_or_losing_a_draft(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    view.update(cx, |app, _| app.account = Some(fixture_account()));
    open_menu(&view, cx, 3);
    tap(cx, "msg-map");
    view.update(cx, |app, cx| {
        assert!(app.map.open() && app.feel.menu.is_none());
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        app.map = Default::default();
        app.new_tab(cx);
        app.tab_menu = Some(0);
        cx.notify();
    });
    draw(cx);
    tap(cx, "tm-map");
    view.update(cx, |app, cx| {
        assert!(app.tab_menu.is_none() && app.map.open());
        assert_eq!(app.active_tab, 1);
        assert_eq!(app.tab_order, [0, 1]);
        app.map.show_for_test();
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("session-map").is_some());
    tap(cx, "map-card-0");
    view.read_with(cx, |app, cx| {
        assert!(!app.map.open());
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
    });
}

#[gpui::test]
fn message_shortcuts_start_fresh_and_preserve_the_source(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let photo = SessionImage::new("image/jpeg", vec![1, 2, 3]);
    let source = view.update(cx, |app, _| {
        app.account = Some(fixture_account());
        app.prefs.set_default_dir(Some("/saved"));
        app.session.session_id = Some("original".into());
        app.session.working_dir = Some("/work/project/src".into());
        app.session.repo_root = Some("/work/project".into());
        app.attach.pending.push(photo.clone());
        app.follow = false;
        app.active_tab
    });
    for (selector, dir) in [("msg-new-repo", Some("/work/project")), ("msg-new-home", None)] {
        open_menu(&view, cx, 3);
        tap(cx, selector);
        view.update(cx, |app, cx| {
            assert!(app.feel.menu.as_ref().is_none_or(|m| m.closing));
            assert_ne!(app.active_tab, source);
            assert_eq!(app.tab_order[1], app.active_tab);
            assert_eq!(app.session.cloud_workspace(), Workspace::Persistent);
            assert_eq!(app.session.working_dir.as_deref(), dir);
            assert_eq!(app.session.requested_home, dir.is_none());
            assert!(app.session.session_id.is_none() && app.session.transcript.is_empty());
            assert!(app.follow && app.attach.pending.is_empty());
            assert_eq!(app.composer.read(cx).text(), "");
            app.reconnect(cx);
            let retry = app.new_session_dir(None, app.session.working_dir.clone(), None);
            assert_eq!(retry.as_deref(), dir);
            assert!(app.connection.is_none());
            app.focus_tab(source, cx);
            assert_eq!(app.session.session_id.as_deref(), Some("original"));
            assert_eq!(app.session.transcript.len(), 4);
            assert_eq!(app.composer.read(cx).text(), DRAFT);
            assert_eq!(app.attach.pending, [photo.clone()]);
            assert!(!app.follow);
            assert_eq!(app.new_session_dir(None, None, None).as_deref(), Some("/saved"));
        });
    }
}

#[gpui::test]
fn tab_shortcuts_use_the_held_workspace_not_the_active_tab(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    cx.simulate_resize(size(px(320.), px(568.)));
    view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        app.account = Some(fixture_account());
        app.session.session_id = Some("session_exec-source".into());
        app.session.working_dir = Some("/held/repo/".into());
        app.map.set_row(0, 1);
        app.new_tab(cx);
        app.map.set_row(1, 0);
        app.session.session_id = Some("other".into());
        app.session.working_dir = Some("/wrong".into());
        app.composer.update(cx, |input, cx| input.set_text("Other draft", cx));
    });
    for (selector, dir) in [("tm-new-repo", Some("/held/repo")), ("tm-new-home", None)] {
        view.update(cx, |app, cx| {
            app.tab_menu = Some(0);
            cx.notify();
        });
        draw(cx);
        for key in ["tm-open", "tm-fork", "tm-new-repo", "tm-new-home", "tm-close"] {
            let b = cx.debug_bounds(key).unwrap();
            assert!(b.size.height >= px(44.) && b.top() >= px(0.) && b.bottom() <= px(568.), "{key}: {b:?}");
        }
        tap(cx, selector);
        view.update(cx, |app, cx| {
            assert!(app.tab_menu.is_none());
            assert_eq!(app.tab_order[1], app.active_tab);
            assert_eq!(app.map.row(app.active_tab), 1);
            assert_eq!(app.session.cloud_workspace(), Workspace::Execution);
            assert_eq!(app.session.working_dir.as_deref(), dir);
            assert_eq!(app.session.requested_home, dir.is_none());
            assert!(app.session.session_id.is_none() && app.session.transcript.is_empty());
            assert_eq!(app.composer.read(cx).text(), "");
            app.focus_tab(1, cx);
            assert_eq!(app.composer.read(cx).text(), "Other draft");
            assert_eq!(app.tab_session(0).unwrap().transcript.len(), 4);
        });
    }
    view.update(cx, |app, cx| {
        app.focus_tab(0, cx);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
    });
}

#[gpui::test]
fn shortcuts_never_substitute_a_different_machine_or_missing_directory(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    open_menu(&view, cx, 3);
    tap(cx, "msg-new-home");
    view.update(cx, |app, _| {
        assert_eq!(app.tab_order.len(), 1);
        app.account = Some(fixture_account());
        app.session.working_dir = Some("relative".into());
    });
    open_menu(&view, cx, 3);
    tap(cx, "msg-new-repo");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.tab_order.len(), 1);
        assert!(app.shortcut_input().unwrap().read(cx).text().is_empty());
    });
    tap(cx, "shortcut-confirm");
    assert!(cx.debug_bounds("shortcut-cancel").is_some());
    tap(cx, "shortcut-cancel");
    view.update(cx, |app, cx| {
        assert_eq!(app.tab_order.len(), 1);
        app.feel.menu = None;
        let local = serde_json::from_value(serde_json::json!({
            "session_id":"computer", "source":"local", "live":true, "host":"laptop", "cwd":"/not-on-cloud"
        })).unwrap();
        app.open_local_chat(local, Some("Laptop draft".into()), cx);
        assert!(app.is_local_chat());
    });
    for key in ["tm-new-repo", "tm-new-home", "tm-fork"] {
        view.update(cx, |app, cx| {
            app.tab_menu = Some(app.active_tab);
            cx.notify();
        });
        draw(cx);
        tap(cx, key);
        view.read_with(cx, |app, cx| {
            assert!(app.tab_menu.is_none() && app.synced.shortcut_sheet.is_some());
            if key != "tm-new-home" {
                assert!(app.shortcut_input().unwrap().read(cx).text().is_empty());
            }
        });
        tap(cx, "shortcut-cancel");
    }
    view.read_with(cx, |app, cx| {
        assert!(app.is_local_chat() && app.connection.is_none());
        assert!(app.synced.shortcut_sheet.is_none());
        assert_eq!(app.composer.read(cx).text(), "Laptop draft");
        assert_eq!(app.tab_order.len(), 2);
    });
}

#[gpui::test]
fn transcript_cloud_alternatives_require_confirmation_and_preserve_the_computer(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let local = view.update(cx, |app, cx| {
        app.account = Some(fixture_account());
        app.prefs.set_default_dir(Some("/not-home"));
        let local = serde_json::from_value(serde_json::json!({
            "session_id":"computer", "source":"local", "host":"laptop", "cwd":"/not-on-cloud"
        })).unwrap();
        app.open_local_chat(local, Some("Keep this".into()), cx);
        app.session.transcript.push(entry(3, Role::Assistant, ANSWER));
        app.active_tab
    });
    for (key, dir) in [("msg-new-repo", Some("/cloud/project")), ("msg-new-home", None)] {
        open_menu(&view, cx, 3);
        tap(cx, key);
        view.update(cx, |app, cx| {
            assert_eq!(app.active_tab, local);
            assert!(app.is_local_chat());
            if let Some(dir) = dir {
                app.shortcut_input().unwrap().update(cx, |input, cx| input.set_text(dir, cx));
            }
        });
        tap(cx, "shortcut-confirm");
        view.update(cx, |app, cx| {
            assert!(!app.is_local_chat());
            assert_eq!(app.session.working_dir.as_deref(), dir);
            assert_eq!(app.session.requested_home, dir.is_none());
            assert!(app.session.transcript.is_empty());
            app.focus_tab(local, cx);
            assert_eq!(app.composer.read(cx).text(), "Keep this");
        });
    }
    open_menu(&view, cx, 3);
    tap(cx, "msg-fork");
    tap(cx, "shortcut-confirm");
    view.read_with(cx, |app, _| {
        assert!(app.is_local_chat() && app.connection.is_none());
        assert!(app.synced.shortcut_sheet.is_some());
        assert_eq!(app.tab_order.len(), 4);
    });
    tap(cx, "shortcut-cancel");
}

fn hold_answer(view: &Entity<MobileApp>, cx: &mut VisualTestContext) -> Point<Pixels> {
    draw(cx);
    let at = view.read_with(cx, |app, _| {
        app.feel
            .rec
            .borrow()
            .hits
            .iter()
            .find(|(target, _)| *target == Target::Transcript(Some(3)))
            .expect("message hit")
            .1
            .center()
    });
    hold(cx, at);
    view.read_with(cx, |app, _| {
        assert_eq!(app.feel.menu.as_ref().unwrap().entry, Some(3))
    });
    at
}

fn hold(cx: &mut VisualTestContext, at: Point<Pixels>) {
    touch(cx, TouchPhase::Started, at);
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(501));
    cx.run_until_parked();
    draw(cx);
    touch(cx, TouchPhase::Ended, at);
}

#[gpui::test]
fn blank_chat_hold_opens_session_actions_without_selecting_a_message(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    view.update(cx, |app, _| app.account = Some(fixture_account()));
    let at = view.read_with(cx, |app, _| {
        let rec = app.feel.rec.borrow();
        let area = rec.transcript.unwrap();
        let at = point(area.center().x, area.bottom() - px(24.));
        assert!(!rec.hits.iter().any(|(_, b)| b.contains(&at)));
        at
    });
    hold(cx, at);
    assert!(cx.debug_bounds("msg-select").is_none());
    for key in ["msg-new-repo", "msg-new-home", "msg-fork", "msg-doom-scroll", "msg-map"] {
        let b = cx.debug_bounds(key).unwrap_or_else(|| panic!("missing {key}"));
        assert!(b.size.height >= px(44.) && b.top() >= px(0.) && b.bottom() <= px(844.));
    }
    tap(cx, "msg-map");
    view.update(cx, |app, cx| {
        assert!(app.map.open());
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        app.map = Default::default();
        app.new_tab(cx);
    });
    draw(cx);
    let blank = view.read_with(cx, |app, _| {
        assert!(app.session.transcript.is_empty());
        app.feel.rec.borrow().transcript.unwrap().center()
    });
    hold(cx, blank);
    assert!(cx.debug_bounds("msg-select").is_none());
    tap(cx, "msg-close");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.tab_order, [0]);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
    });
}

#[gpui::test]
fn transcript_hold_closes_only_its_tab_and_restores_the_neighbor(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    cx.simulate_resize(size(px(320.), px(568.)));
    view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        app.account = Some(fixture_account());
        app.new_tab(cx);
        app.session.transcript.push(entry(3, Role::Assistant, ANSWER));
    });
    hold_answer(&view, cx);
    let bounds = cx.debug_bounds("msg-close").expect("Close tab");
    assert!(bounds.size.height >= px(44.) && bounds.bottom() <= px(568.));
    tap(cx, "msg-close");
    view.read_with(cx, |app, cx| {
        assert!(app.feel.menu.is_none());
        assert_eq!(app.tab_order, [0]);
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        assert_eq!(app.session.transcript.len(), 4);
    });
    open_menu(&view, cx, 3);
    assert!(cx.debug_bounds("msg-close").is_none());
}

#[gpui::test]
fn stale_transcript_close_cannot_remove_either_tab(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    view.update(cx, |app, cx| {
        app.account = Some(fixture_account());
        app.new_tab(cx);
        app.focus_tab(0, cx);
    });
    open_menu(&view, cx, 3);
    view.update(cx, |app, cx| app.focus_tab(1, cx));
    tap(cx, "msg-close");
    view.read_with(cx, |app, _| {
        assert_eq!(app.active_tab, 1);
        assert_eq!(app.tab_order, [0, 1]);
    });
}

#[gpui::test]
fn raw_message_hold_copy_and_cancel_preserve_transcript_and_draft(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    let at = hold_answer(&view, cx);
    tap(cx, "msg-select");
    tap(cx, "selection-copy");
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some(ANSWER.into())
        )
    });
    view.read_with(cx, |app, cx| {
        assert!(app.feel.menu.as_ref().unwrap().closing);
        assert_eq!(app.session.transcript.len(), 4);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
    });
    tap(cx, "selection-done");
    view.update(cx, |app, cx| {
        app.feel.menu = None;
        app.feel.menu_anim = 0.;
        cx.notify();
    });
    draw(cx);
    touch(cx, TouchPhase::Started, at);
    touch(cx, TouchPhase::Cancelled, at);
    view.read_with(cx, |app, _| {
        assert!(app.feel.menu.is_none());
        assert_eq!(app.session.transcript.len(), 4);
        assert!(!app.session.is_processing);
    });
}

#[gpui::test]
fn selection_is_read_only_copyable_and_done_releases_focus(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    open_menu(&view, cx, 3);
    tap(cx, "msg-select");
    let input = view.read_with(cx, |app, cx| {
        let input = app.feel.selection.clone().expect("selection overlay");
        assert!(input.read(cx).read_only);
        assert_eq!(input.read(cx).selected_text(), ANSWER);
        assert!(!app.scene().menus);
        input
    });
    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.sim_insert("must not replace", window, cx);
            input.sim_backspace(window, cx);
        })
    });
    assert_eq!(
        input.read_with(cx, |input, _| input.text().to_owned()),
        ANSWER
    );
    tap(cx, "selection-all");
    tap(cx, "selection-copy");
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some(ANSWER.into())
        )
    });
    tap(cx, "selection-done");
    cx.update(|window, cx| {
        view.read_with(cx, |app, cx| {
            assert!(app.feel.selection.is_none());
            assert!(
                !app.git_info.open,
                "selection Done must not activate Git behind it"
            );
            assert!(!input.read(cx).is_focused(window));
            assert_eq!(app.composer.read(cx).text(), DRAFT);
            assert_eq!(app.session.transcript[2].text, ANSWER);
        })
    });
    assert!(cx.debug_bounds("selection-done").is_none());
}

#[gpui::test]
fn unavailable_fork_is_inert_and_eligibility_requires_cloud_session(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    open_menu(&view, cx, 3);
    tap(cx, "msg-fork");
    view.update(cx, |app, cx| {
        assert_eq!(app.tab_order.len(), 1);
        assert_eq!(app.session.transcript.len(), 4);
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        let can_fork = |app: &MobileApp| app.tab_shortcut(app.active_tab, SessionShortcut::Fork).available();
        assert!(!can_fork(app));
        app.account = Some(jcode_mobile_core::Account {
            given_name: None, name: None,
            api_key: "offline-fixture".into(),
            api_base: "https://offline.invalid".into(), email: None,
        });
        app.session.session_id = Some("source-session".into());
        assert!(!can_fork(app), "offline campaigns never fork");
        app.offline = false;
        assert!(can_fork(app));
        app.session.session_id = None;
        assert!(!can_fork(app), "no server conversation to fork yet");
        app.offline = true;
        cx.notify();
    });
}

#[gpui::test]
fn rename_save_cancel_empty_unicode_and_settled_keyboard_viewports(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    for (width, height) in [(320., 568.), (430., 700.), (390., 844.)] {
        view.update(cx, |app, cx| {
            app.device = Some((width, height));
            app.session.session_title = Some("Original".into());
            cx.notify();
        });
        cx.simulate_resize(size(px(width), px(height)));
        for (text, save) in [
            ("Not saved", false),
            ("  工作 👩🏽‍💻 e\u{301}  ", true),
            (" \n\t ", true),
        ] {
            view.update(cx, |app, cx| {
                app.feel_rename_tab(app.active_tab, cx);
                app.feel
                    .rename
                    .as_ref()
                    .unwrap()
                    .1
                    .update(cx, |input, cx| input.set_text(text, cx));
            });
            settle_keyboard(&view, cx);
            let before = view.read_with(cx, |app, _| app.session.session_title.clone());
            let visible_bottom = cx.update(|window, _| window.viewport_size().height)
                - if std::env::var("JCODE_MOBILE_KEYBOARD").ok().as_deref() == Some("0") {
                    px(0.)
                } else {
                    px(crate::sim_keyboard::HEIGHT)
                };
            for selector in ["rename-save", "rename-cancel"] {
                let bounds = cx.debug_bounds(selector).expect("rename action");
                assert!(bounds.left() >= px(0.) && bounds.right() <= px(width));
                assert!(
                    bounds.top() >= px(0.) && bounds.bottom() <= visible_bottom,
                    "{selector} clipped at {width}x{height}: {bounds:?}, bottom={visible_bottom:?}"
                );
            }
            tap(cx, if save { "rename-save" } else { "rename-cancel" });
            view.read_with(cx, |app, cx| {
                assert!(app.feel.rename.is_none());
                assert!(!app.feel.focus_rename);
                let expected = if save {
                    (!text.trim().is_empty()).then(|| text.trim().to_string())
                } else {
                    before
                };
                assert_eq!(app.session.session_title, expected);
                assert_eq!(app.composer.read(cx).text(), DRAFT);
            });
            assert!(cx.debug_bounds("rename-card").is_none());
        }
    }
}

#[gpui::test]
fn rename_transition_discards_selection_menu_and_pending_gesture(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    open_menu(&view, cx, 3);
    tap(cx, "msg-select");
    view.update(cx, |app, cx| {
        assert!(app.feel.selection.is_some());
        app.feel_rename_tab(app.active_tab, cx);
        assert!(app.feel.selection.is_none());
        assert!(app.feel.menu.is_none());
        assert!(app.tab_menu.is_none());
        assert!(!app.scene().menus);
    });
    settle_keyboard(&view, cx);
    tap(cx, "rename-cancel");
    view.read_with(cx, |app, _| assert!(app.scene().menus));
    open_menu(&view, cx, 3);
    let at = point(px(10.), px(100.));
    touch(cx, TouchPhase::Started, at);
    touch(cx, TouchPhase::Ended, at);
    view.read_with(cx, |app, _| {
        assert!(app.feel.menu.as_ref().unwrap().closing);
        assert_eq!(app.session.transcript.len(), 4);
    });
}

#[gpui::test]
fn rename_submit_commits_once_and_releases_editor_focus(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    view.update(cx, |app, cx| app.feel_rename_tab(app.active_tab, cx));
    settle_keyboard(&view, cx);
    let input = view.read_with(cx, |app, _| app.feel.rename.as_ref().unwrap().1.clone());
    input.update(cx, |input, cx| {
        input.set_text("  Submit 工作 👋  ", cx);
        input.sim_submit(cx);
    });
    cx.run_until_parked();
    draw(cx);
    draw(cx);
    cx.update(|window, cx| {
        view.read_with(cx, |app, cx| {
            assert_eq!(app.session.session_title.as_deref(), Some("Submit 工作 👋"));
            assert!(app.feel.rename.is_none());
            assert!(!input.read(cx).is_focused(window));
            assert_eq!(app.composer.read(cx).text(), DRAFT);
            assert!(!app.session.is_processing);
        })
    });
    // A queued duplicate event from the now detached editor is harmless.
    input.update(cx, |input, cx| input.sim_submit(cx));
    cx.run_until_parked();
    view.read_with(cx, |app, _| {
        assert_eq!(app.session.session_title.as_deref(), Some("Submit 工作 👋"))
    });
}

#[gpui::test]
fn stale_enabled_fork_handler_rechecks_eligibility_before_forking(cx: &mut TestAppContext) {
    let (view, cx) = setup(cx);
    view.update(cx, |app, _| {
        app.account = Some(jcode_mobile_core::Account {
            given_name: None, name: None,
            api_key: "offline-fixture".into(),
            api_base: "https://offline.invalid".into(), email: None,
        });
        app.session.session_id = Some("source-session".into());
        app.offline = false;
    });
    open_menu(&view, cx, 3);
    let at = cx.debug_bounds("msg-fork").unwrap().center();
    // Revoke eligibility without redrawing the enabled listener. No network
    // operation is allowed even if a previously rendered action is tapped.
    cx.update(|window, cx| {
        view.update(cx, |app, _| app.offline = true);
        for phase in [TouchPhase::Started, TouchPhase::Ended] {
            window.dispatch_event(
                PlatformInput::Touch(TouchEvent {
                    id: TouchId(73),
                    phase,
                    position: at,
                    predicted_position: None,
                    force: None,
                }),
                cx,
            );
        }
    });
    view.read_with(cx, |app, cx| {
        assert_eq!(app.session.transcript.len(), 4);
        assert_eq!(app.tab_order.len(), 1);
        assert!(app.connection.is_none());
        assert_eq!(app.composer.read(cx).text(), DRAFT);
        assert!(app.feel.menu.is_none());
    });
}
