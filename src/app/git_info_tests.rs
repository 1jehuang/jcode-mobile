use super::*;

#[test]
fn composer_git_summary_is_honest_about_clean_and_changed_worktrees() {
    let mut s = GitSnapshot { branch: "main".into(), ..Default::default() };
    assert_eq!(summary_label(&s), "main · clean");
    s.status = " M src/a.rs\n?? new.txt\nR  a -> b".into();
    s.ahead = 2;
    s.behind = 1;
    assert_eq!(summary_label(&s), "main · 3 changed ↑2 ↓1");
}

#[gpui::test]
fn composer_git_badge_fits_next_to_repo_and_opens_only_git(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount, tap};
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.git_info.context = Some(app.git_context());
        app.git_info.snapshot = Some(GitSnapshot {
            branch: "feature/a-long-branch-name-that-must-truncate".into(),
            status: " M file.rs".into(), ..Default::default()
        });
        cx.notify();
    });
    draw(cx);
    let badge = cx.debug_bounds("composer-git-status").expect("Git summary beside the repo");
    assert!(badge.left() >= px(0.) && badge.right() <= px(390.));
    assert!(badge.size.width > px(0.) && badge.size.width <= px(150.));
    tap(cx, "composer-git-status");
    view.read_with(cx, |app, _| {
        assert!(app.git_info.open);
        assert!(!app.dir_picker, "Git status tap also opened the directory picker");
    });
}

#[gpui::test]
fn composer_git_summary_discards_previous_directory(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount};
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.git_info.context = Some(app.git_context());
        app.git_info.snapshot = Some(GitSnapshot { branch: "old-repo".into(), ..Default::default() });
        app.session.working_dir = Some("/different/repo".into());
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("composer-git-status").is_none(), "showed another repo's Git state");
    view.read_with(cx, |app, _| assert!(app.git_info.snapshot.is_none()));
}
use gpui::{Modifiers, ScrollDelta, ScrollWheelEvent, TestAppContext, TouchPhase, point, size};

#[test]
fn git_rows_preserve_status_and_support_old_and_new_commit_formats() {
    assert_eq!(compact_age("15 minutes ago"), "15m");
    assert_eq!(compact_age("an hour ago"), "1h");
    assert_eq!(compact_age("2 months ago"), "2mo");
    assert_eq!(compact_age("just now"), "just now");
    assert_eq!(
        commit_columns("abc123\tSubject with spaces\t2 hours ago"),
        ("abc123", "Subject with spaces", "2 hours ago")
    );
    assert_eq!(
        commit_columns("abc123 Old subject"),
        ("abc123", "Old subject", "")
    );
    assert_eq!(
        status_columns(" M src/日本語.rs"),
        Some((" M", "src/日本語.rs"))
    );
    assert_eq!(status_columns("?? new file"), Some(("??", "new file")));
    assert_eq!(status_columns("日 file"), None);
    assert_eq!(
        file_stat("src/app.rs", "12\t3\tsrc/app.rs\n-\t-\timage.png"),
        Some(("12", "3"))
    );
    assert_eq!(file_stat("new file", "12\t3\tsrc/app.rs"), None);
}

#[gpui::test]
fn git_cards_fit_phone_widths_and_expand_without_touching_the_composer(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut app = MobileApp::new_offline(SafeArea { top: 20., bottom: 0. }, window, cx);
        app.screen = Screen::Chat;
        app.git_info.open = true;
        app.git_info.snapshot = Some(GitSnapshot {
            root: "/fixture".into(),
            branch: "a-very-long-branch-name-that-must-not-push-stats-off-screen".into(),
            status: (0..8).map(|i| format!(" M src/a-very-long-file-name-{i}.rs")).collect::<Vec<_>>().join("\n"),
            recent_commits: (0..8).map(|i| format!("abc123{i}\tA long commit subject that should truncate instead of wrapping\t2h")).collect::<Vec<_>>().join("\n"),
            diff_stat: "12\t3\tsrc/a-very-long-file-name-0.rs".into(),
            ahead: 15,
            behind: 2,
        });
        app.composer.update(cx, |input, cx| input.set_text("Keep my draft", cx));
        app
    });
    for width in [320., 390., 430.] {
        view.update(cx, |app, cx| {
            app.device = Some((width, 844.));
            cx.notify();
        });
        cx.simulate_resize(size(px(width), px(844.)));
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        for name in ["git-commits", "git-overview"] {
            let bounds = cx.debug_bounds(name).unwrap();
            assert!(bounds.left() >= px(0.));
            assert!(bounds.right() <= px(width));
            assert!(bounds.size.height > px(100.));
        }
    }
    for selector in ["git-more-commits", "git-more-files"] {
        // Debug bounds include offscreen children. At accessibility text sizes,
        // expanding commits pushes the file control below the scroll clip.
        // Exercise real scrolling instead of clicking an invisible coordinate.
        for _ in 0..30 {
            let viewport = cx.debug_bounds("git-info-panel").unwrap();
            let target = cx.debug_bounds(selector).unwrap();
            if target.top() >= viewport.top() + px(8.)
                && target.bottom() <= viewport.bottom() - px(8.)
            {
                break;
            }
            cx.simulate_event(ScrollWheelEvent {
                position: viewport.center(),
                delta: ScrollDelta::Pixels(point(
                    px(0.),
                    px(if target.top() < viewport.top() + px(8.) {
                        60.
                    } else {
                        -60.
                    }),
                )),
                touch_phase: TouchPhase::Moved,
                modifiers: Modifiers::default(),
            });
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
        }
        let bounds = cx.debug_bounds(selector).unwrap();
        let viewport = cx.debug_bounds("git-info-panel").unwrap();
        assert!(
            bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom(),
            "{selector} must be visible before tapping"
        );
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }
    view.read_with(cx, |app, cx| {
        assert!(app.git_info.show_all_commits && app.git_info.show_all_files);
        assert!(app.git_info.open);
        assert_eq!(app.composer.read(cx).text(), "Keep my draft");
    });
    view.update(cx, |app, cx| {
        app.git_info.snapshot = Some(GitSnapshot {
            root: "/fixture".into(),
            branch: "main".into(),
            ..Default::default()
        });
        cx.notify();
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    assert!(cx.debug_bounds("git-commits").is_some());
    assert!(cx.debug_bounds("git-overview").is_some());
    assert!(cx.debug_bounds("git-more-files").is_none());
}

#[gpui::test]
fn raw_touch_pull_opens_git_without_reconnecting_or_recording(cx: &mut TestAppContext) {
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
        app
    });
    cx.simulate_resize(size(px(390.), px(844.)));
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let start = cx.debug_bounds("git-pull-handle").unwrap().center();
    for (phase, dy) in [
        (gpui::TouchPhase::Started, 0.),
        (gpui::TouchPhase::Moved, 60.),
        (gpui::TouchPhase::Ended, 70.),
    ] {
        cx.update(|window, cx| {
            window.dispatch_event(
                gpui::PlatformInput::Touch(gpui::TouchEvent {
                    id: gpui::TouchId(1),
                    phase,
                    position: start - point(px(dy), px(0.)),
                    predicted_position: None,
                    force: None,
                }),
                cx,
            );
            window.draw(cx).clear(cx);
        });
    }
    view.read_with(cx, |app, _| {
        assert!(app.git_info.open);
        assert!(app.feel.g.refreshing.is_none());
        assert!(!app.voice.starting && !app.voice.busy && app.voice.recording.is_none());
    });
    assert!(cx.debug_bounds("git-info-panel").is_some());
}

#[gpui::test]
fn git_pull_threshold_cancel_and_session_invalidation(cx: &mut TestAppContext) {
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
        app.session.working_dir = Some("/project".into());
        app.device = Some((390., 844.));
        app
    });
    cx.simulate_resize(size(px(390.), px(844.)));
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let handle = cx.debug_bounds("git-pull-handle").unwrap();
    let start = handle.center();
    view.update(cx, |app, cx| {
        app.composer
            .update(cx, |input, cx| input.set_text("Keep my draft", cx));
        assert!(!app.git_down(point(px(10.), start.y)));
        assert!(app.git_down(start));
        app.git_move(start - point(px(25.), px(0.)), cx);
        app.git_up(false, cx);
        assert!(!app.git_info.open, "short pulls must not open");
        assert!(app.git_down(start));
        app.git_move(start - point(px(70.), px(0.)), cx);
        app.git_up(true, cx);
        assert!(!app.git_info.open, "cancelled pulls must not open");
        assert!(app.git_down(start));
        app.git_move(start + point(px(-20.), px(80.)), cx);
        app.git_up(false, cx);
        assert!(!app.git_info.open, "vertical drags must not open");
        assert!(app.git_down(start));
        app.git_move(start - point(px(70.), px(0.)), cx);
        app.git_up(false, cx);
        assert!(app.git_info.open);
        assert!(
            !app.git_info.loading,
            "offline preview must never reach cloud"
        );
        assert_eq!(app.composer.read(cx).text(), "Keep my draft");
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    assert!(cx.debug_bounds("git-info-panel").is_some());
    let close = cx.debug_bounds("close-git").unwrap();
    cx.simulate_click(close.center(), Modifiers::default());
    view.read_with(cx, |app, _| assert!(!app.git_info.open));
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.simulate_click(start, Modifiers::default());
    view.read_with(cx, |app, _| {
        assert!(app.git_info.open, "tap alternative should work")
    });
    view.update(cx, |app, cx| {
        app.session.working_dir = Some("/different-project".into());
        cx.notify();
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    view.read_with(cx, |app, _| {
        assert!(
            !app.git_info.open,
            "session changes must dismiss stale Git details"
        );
        assert!(app.git_info.snapshot.is_none());
    });
}

#[gpui::test]
fn git_card_states_float_below_header_and_keep_composer_visible(cx: &mut TestAppContext) {
    cx.update(init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut app = MobileApp::new_offline(SafeArea { top: 20., bottom: 0. }, window, cx);
        app.screen = Screen::Chat;
        app
    });
    // (demo, sections present, skeleton present)
    let states = [
        ("git", true, false),
        ("git-expanded", true, false),
        ("git-clean", true, false),
        ("git-loading", false, true),
        ("git-error", false, false),
    ];
    for width in [320., 390., 430.] {
        cx.simulate_resize(size(px(width), px(844.)));
        for (demo, sections, skeleton) in states {
            view.update(cx, |app, cx| {
                app.device = Some((width, 844.));
                app.git_info = GitState::default();
                app.seed_git_demo(demo);
                cx.notify();
            });
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
            let card = cx.debug_bounds("git-overlay").unwrap();
            let scrim = cx.debug_bounds("git-dismiss").unwrap();
            let composer = cx.debug_bounds("chat-composer").unwrap();
            assert!(card.left() >= px(8.) && card.right() <= px(width - 8.), "{demo}@{width}: card inset");
            assert!(card.size.width <= px(420.), "{demo}@{width}: card max width");
            assert!(card.top() >= px(54.), "{demo}@{width}: card sits below the header");
            assert!(card.bottom() < composer.top(), "{demo}@{width}: composer stays visible");
            assert!(scrim.contains(&card.center()) && scrim.size.width >= card.size.width);
            for control in ["refresh-git", "close-git"] {
                let bounds = cx.debug_bounds(control).unwrap();
                assert!(card.contains(&bounds.center()), "{demo}: {control} in card");
                assert!(bounds.size.width >= px(44.) && bounds.size.height >= px(44.));
            }
            assert_eq!(cx.debug_bounds("git-overview").is_some(), sections, "{demo}: changes");
            assert_eq!(cx.debug_bounds("git-commits").is_some(), sections, "{demo}: commits");
            assert_eq!(cx.debug_bounds("git-loading").is_some(), skeleton, "{demo}: skeleton");
            if sections {
                let changes = cx.debug_bounds("git-overview").unwrap();
                assert!(changes.left() >= card.left() && changes.right() <= card.right());
            }
            let expanded = demo == "git-expanded";
            // 8 files and 7 commits exceed the fold of 5 unless expanded.
            assert_eq!(
                cx.debug_bounds("git-more-files").is_some(),
                demo == "git" || expanded,
                "{demo}: files toggle"
            );
            assert_eq!(
                cx.debug_bounds("git-more-commits").is_some(),
                sections,
                "{demo}: commits toggle"
            );
        }
    }
}

#[gpui::test]
fn git_handle_stays_top_right_and_composer_has_no_microphone(cx: &mut TestAppContext) {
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
        app
    });
    for width in [320., 390., 430.] {
        view.update(cx, |app, cx| {
            app.device = Some((width, 844.));
            cx.notify();
        });
        cx.simulate_resize(size(px(width), px(844.)));
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        let handle = cx.debug_bounds("git-pull-handle").unwrap();
        let composer = cx.debug_bounds("chat-composer").unwrap();
        assert!(handle.left() > px(width / 2.));
        assert!(handle.right() <= px(width));
        assert!(handle.size.height >= px(44.));
        assert!(handle.bottom() < composer.top());
        assert!(cx.debug_bounds("microphone").is_none());
    }
}
