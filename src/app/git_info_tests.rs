use super::*;

#[test]
fn composer_git_summary_is_honest_about_clean_and_changed_worktrees() {
    let mut s = GitSnapshot { branch: "main".into(), ..Default::default() };
    let clean = cloud_summary(&s);
    assert_eq!(summary_labels(&clean, 45).status, "✓ clean");
    assert_eq!(git_detail(&clean), "main · Working tree clean");
    s.status = " M src/a.rs\n?? new.txt\nR  a -> b".into();
    s.diff_stat = "10\t3\tsrc/a.rs\n4\t1\tb\n-\t-\timage".into();
    s.ahead = 2;
    s.behind = 1;
    s.branch = "feature/very-long-branch-name".into();
    let git = cloud_summary(&s);
    let labels = summary_labels(&git, 36);
    assert_eq!(labels.status, "~2 ?1");
    assert_eq!(labels.sync.as_deref(), Some("↑2 ↓1"));
    assert_eq!(labels.diff, Some(("+14".into(), "−4".into())));
    let small = summary_labels(&git, 10);
    assert_eq!(small.status, "±3");
    assert!(small.sync.is_none() && small.diff.is_none());
    assert_eq!(git_detail(&git), "feature/very-long-branch-name · 2 changed · 1 untracked · 2 ahead · 1 behind · 14 additions, 4 deletions");
}

#[gpui::test]
fn composer_git_row_above_editor_opens_only_git(cx: &mut TestAppContext) {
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
    let row = cx.debug_bounds("composer-git-status").expect("Git summary above the editor");
    let repo = cx.debug_bounds("location").expect("repository beside Git");
    assert_eq!(repo.left(), cx.debug_bounds("attach-photo").unwrap().left());
    assert!(repo.right() < row.left());
    assert_eq!(repo.center().y, row.center().y);
    assert_eq!(row.right(), cx.debug_bounds("send").unwrap().right());
    assert_eq!(row.bottom() + px(2.), cx.debug_bounds("send").unwrap().top());
    assert!(row.size.height <= px(26.));
    tap(cx, "composer-input");
    tap(cx, "composer-git-status");
    draw(cx);
    assert!(cx.debug_bounds("git-overview").is_some());
    assert!(cx.debug_bounds("git-commits").is_some());
    view.read_with(cx, |app, _| {
        assert!(app.git_info.open);
        assert!(!app.dir_picker, "Git status tap also opened the directory picker");
    });
}

#[gpui::test]
fn connection_feedback_leaves_git_and_the_reader_in_place(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount, tap};
    let _settings = crate::system::settings_fixture(1.6, true, true);
    let (view, cx) = mount(cx);
    cx.simulate_resize(gpui::size(px(320.), px(568.)));
    view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("existing".into());
        app.session.apply_synced_messages(serde_json::from_value(serde_json::json!([
            {"seq":1,"role":"assistant","text":"Existing answer"}
        ])).unwrap());
        app.git_info.snapshot = Some(GitSnapshot {
            branch: "feature/long-name-that-must-truncate".into(),
            status: " M file.rs".into(), ..Default::default()
        });
        cx.notify();
    });
    draw(cx);
    let reader = view.read_with(cx, |app, _| app.transcript_scroll.clone());
    let before = reader.bounds();
    let input = cx.debug_bounds("composer-input").unwrap();
    view.update(cx, |app, cx| {
        app.session.apply(ConnectionOutput::Phase(ConnectionPhase::Reconnecting { attempt: 1 }));
        cx.notify();
    });
    draw(cx);
    let repo = cx.debug_bounds("location").unwrap();
    let git = cx.debug_bounds("composer-git-status").unwrap();
    let pill = cx.debug_bounds("connection-status").unwrap();
    assert_eq!(reader.bounds(), before);
    assert_eq!(cx.debug_bounds("composer-input"), Some(input));
    assert!(repo.right() < git.left() && git.right() < pill.left());
    assert!(repo.size.width >= px(44.) && git.size.width >= px(44.));
    assert!(pill.right() <= px(308.) && pill.bottom() <= input.top());
    tap(cx, "connection-status");
    view.read_with(cx, |app, _| assert!(!app.git_info.open && !app.dir_picker));
    tap(cx, "composer-git-status");
    view.read_with(cx, |app, _| assert!(app.git_info.open && !app.dir_picker));
    tap(cx, "close-git");
    tap(cx, "location");
    view.read_with(cx, |app, _| assert!(!app.git_info.open && app.dir_picker));
}

#[gpui::test]
fn plus_fits_the_repo_and_git_beside_actions_with_the_keyboard_up(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount, tap};
    let _settings = crate::system::settings_fixture(1.4, true, false);
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("compact".into());
        app.session.working_dir = Some("/projects/very-long-repo-name-that-does-not-fit".into());
        app.git_info.snapshot = Some(GitSnapshot {
            branch: "feature/another-long-name".into(),
            status: " M file.rs".into(),
            ..Default::default()
        });
        cx.notify();
    });
    cx.simulate_resize(gpui::size(px(320.), px(568.)));
    tap(cx, "attach-photo");
    draw(cx);
    let initial = cx.debug_bounds("attach-preview").unwrap();
    tap(cx, "composer-input");
    draw(cx);
    let camera = cx.debug_bounds("attach-preview").unwrap();
    let repo = cx.debug_bounds("location").unwrap();
    let git = cx.debug_bounds("composer-git-status").unwrap();
    let actions = cx.debug_bounds("attachment-menu").unwrap();
    let editor = cx.debug_bounds("composer-input").unwrap();
    assert!(camera.top() >= px(20.) && camera.bottom() <= actions.top(), "{camera:?}");
    assert!(camera.size.height < initial.size.height && camera.size.height >= px(60.));
    assert!(repo.right() < git.left() && git.right() < actions.left());
    assert_eq!(repo.center().y, actions.center().y);
    assert_eq!(git.center().y, actions.center().y);
    assert!(actions.bottom() <= editor.top());
    assert!(editor.bottom() <= px(568. - crate::sim_keyboard::height_for_viewport(320., 568.)));
    tap(cx, "composer-git-status");
    draw(cx);
    view.read_with(cx, |app, _| {
        assert!(app.git_info.open && !app.dir_picker);
        assert!(!app.attach.menu);
    });
}

#[gpui::test]
fn computer_git_tracks_live_session_and_never_inspects_cloud(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount, tap};
    use jcode_mobile_core::mobile_sync::SyncedTranscript;
    use serde_json::json;
    let (view, cx) = mount(cx);
    let session = |live, changed| -> SyncedSession {
        serde_json::from_value(json!({
            "source":"local", "session_id":"desktop", "host":"xps14", "live":live,
            "cwd":"/computer/project", "context":{
                "runtime":"serverless", "execution_machine":"xps14", "repo":"project",
                "git":{"branch":"main", "changed":changed, "untracked":1, "ahead":82,
                       "behind":0, "added":811, "removed":404, "head":"a1373c0abc",
                       "commits":[{"hash":"a1373c0abc","subject":"From another tab","timestamp":1770000000},
                                  {"hash":"abc1234def","subject":"This session","timestamp":1760000000,"session":true}]}
            }
        })).unwrap()
    };
    let poll = |app: &mut MobileApp, session| {
        app.apply_local_poll(app.active_tab, Ok(SyncedTranscript { session, messages: vec![] }), None);
    };
    view.update(cx, |app, cx| {
        app.open_local_chat(session(true, 18), Some("my draft".into()), cx);
        poll(app, session(true, 18));
        cx.notify();
    });
    tap(cx, "composer-git-status");
    draw(cx);
    assert!(cx.debug_bounds("git-computer").is_some());
    assert!(cx.debug_bounds("git-commits").is_some());
    assert!(cx.debug_bounds("git-commit-1").is_some());
    assert!(
        cx.debug_bounds("git-session-dot-0").is_none(),
        "unpushed is not session provenance"
    );
    assert!(cx.debug_bounds("git-session-dot-1").is_some());
    assert!(cx.debug_bounds("git-overview").is_none());
    assert!(cx.debug_bounds("refresh-git").is_none());
    view.update(cx, |app, cx| {
        assert_eq!(app.computer_git().unwrap().changed, 18);
        assert_eq!(app.git_info.generation, 0);
        assert!(app.git_info.snapshot.is_none());
        poll(app, session(true, 3));
        assert_eq!(app.computer_git().unwrap().changed, 3);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("git-computer").is_some());
    view.update(cx, |app, cx| {
        poll(app, session(false, 3));
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("composer-git-status").is_none());
    assert!(cx.debug_bounds("git-overlay").is_none());
    view.read_with(cx, |app, cx| assert_eq!(app.composer.read(cx).text(), "my draft"));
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

#[gpui::test]
fn git_session_dots_follow_creation_receipts_not_log_output_or_push_state(cx: &mut TestAppContext) {
    use crate::app::navigation_coverage::{draw, mount, tap};
    use jcode_mobile_core::git_info::RecentCommit;
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.git_info.context = Some(app.git_context());
        app.git_info.snapshot = Some(GitSnapshot {
            branch: "main".into(),
            ahead: 0,
            commits: Some(
                ["a1c2222ffe", "ba0babe123", "f1ff1ff222"]
                    .into_iter()
                    .map(|hash| RecentCommit {
                        hash: hash.into(),
                        subject: "Widen the prompt at narrow phone widths".into(),
                        timestamp: 1790000000,
                        added: Some(16),
                        removed: Some(2),
                        session: false,
                    })
                    .collect(),
            ),
            ..Default::default()
        });
        let tool = |id: &str, command: &str, status| jcode_mobile_core::ToolCall {
            id: id.into(),
            name: "bash".into(),
            preview_intent: None,
            input: serde_json::json!({"command":command}).to_string(),
            output: format!("[main {id}] Widen the prompt at narrow phone widths"),
            status,
        };
        app.session.transcript.push(TranscriptEntry {
            id: 101,
            role: Role::Assistant,
            text: String::new(),
            reasoning: String::new(),
            tool_calls: vec![
                tool("a1c2222", "git log", ToolStatus::Succeeded),
                tool(
                    "ba0babe",
                    "git add . && git commit -m layout",
                    ToolStatus::Succeeded,
                ),
                tool(
                    "f1ff1ff",
                    "git commit",
                    ToolStatus::Failed("rejected".into()),
                ),
            ],
            is_streaming: false,
            is_queued: false,
        });
        cx.notify();
    });
    tap(cx, "composer-git-status");
    for (width, scale) in [(430., 1.), (320., 1.6)] {
        let _settings = crate::system::settings_fixture(scale, false, false);
        cx.simulate_resize(size(px(width), px(844.)));
        view.update(cx, |app, cx| {
            app.device = Some((width, 844.));
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("git-session-dot-0").is_none());
        assert!(cx.debug_bounds("git-session-dot-2").is_none());
        assert!(cx.debug_bounds("git-unpushed").is_none());
        let marker = cx
            .debug_bounds("git-session-dot-1")
            .expect("pushed session commit");
        let row = cx.debug_bounds("git-commit-1").unwrap();
        let subject = cx.debug_bounds("git-subject-1").unwrap();
        assert!(row.contains(&marker.center()) && marker.right() < subject.left());
        assert!(subject.size.width > px(100.) && subject.right() <= row.right());
        assert_eq!(cx.debug_bounds("git-added-1").is_some(), scale == 1.);
        if let Some(age) = cx.debug_bounds("git-age-1") {
            assert!(age.left() >= subject.right() && age.right() <= row.right());
        }
    }
    // On the narrow screen, both provenance and upstream status must
    // remain legible even though they no longer fit their full-size layout.
    let _settings = crate::system::settings_fixture(1.6, false, false);
    view.update(cx, |app, cx| {
        app.git_info.snapshot.as_mut().unwrap().ahead = 2;
        cx.notify();
    });
    draw(cx);
    let session = cx.debug_bounds("git-session-count").unwrap();
    let upstream = cx.debug_bounds("git-unpushed").unwrap();
    let panel = cx.debug_bounds("git-commits").unwrap();
    assert!(session.size.width >= mono_width(9, 10.5) - px(2.));
    assert!(upstream.size.width >= mono_width(11, 10.5) - px(2.));
    assert!(session.right() <= upstream.left() || session.bottom() <= upstream.top());
    assert!(session.left() >= panel.left() && upstream.right() <= panel.right());
}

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
            commits: None,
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
            assert!(bounds.size.height >= px(44.));
        }
        let commits = cx.debug_bounds("git-commits").unwrap();
        assert!(commits.size.height > px(100.));
        assert!(commits.bottom() <= cx.debug_bounds("git-overview").unwrap().top());
        assert!(cx.debug_bounds("git-session-dot-0").is_none());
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
            // Files are secondary. Never put a file list above the commits.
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
fn git_handle_is_absent_and_composer_has_no_microphone(cx: &mut TestAppContext) {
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
        assert!(cx.debug_bounds("git-pull-handle").is_none());
        assert!(cx.debug_bounds("microphone").is_none());
    }
}
