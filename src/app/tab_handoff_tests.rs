//! Exercise the same accepted-catalog, foreground and tab lifecycle paths as
//! the phone. Small fake timestamps keep ordering deterministic without sleeps.
use super::*;
use jcode_mobile_core::startup_sessions::Tab;

fn window(id: &str, col: u16, at: u64) -> SyncedSession {
    serde_json::from_value(json!({
        "source":"local", "host":"laptop", "session_id":id, "live":true,
        "layout":{"output":1,"workspace":1,"column":col,"row":1,
            "active":true, "focused":false,"focused_at_ms":at}
    }))
    .unwrap()
}

fn closed(id: &str, at: u64) -> SyncedSession {
    serde_json::from_value(json!({
        "source":"local", "host":"laptop", "session_id":id,
        "live":false, "window_closed_at_ms":at
    }))
    .unwrap()
}

fn resume(app: &mut MobileApp, rows: Vec<SyncedSession>, cx: &mut Context<MobileApp>) {
    // The offline fixture suppresses the HTTP request, not the routing gate.
    app.refresh_foreground_layout(cx);
    catalog(app, rows, true, cx);
}

fn active(app: &MobileApp) -> &str {
    app.session.session_id.as_deref().unwrap_or("-")
}

#[gpui::test]
fn latest_focus_not_latest_message_survives_relaunch_and_return_to_same_window(
    cx: &mut TestAppContext,
) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        let a = window("a", 2, 100);
        let mut b = window("b", 1, 80);
        b.updated_at_ms = Some(900);
        catalog(app, vec![a.clone(), b.clone()], false, cx);
        assert_eq!(active(app), "a", "Niri is currently on a non-Jcode window");
        app.focus_tab(2, cx);
        assert_eq!(
            app.synced.layout.history.selected,
            Some(Tab::Computer("b".into()))
        );
        app.synced.layout.history.selected_at_ms = 120;
        let saved = app.synced.layout.history.clone();
        resume(app, vec![b.clone(), window("a", 4, 100)], cx);
        assert_eq!(active(app), "b", "a position change isn't a focus change");
        begin(app, cx);
        app.synced.layout.history = saved;
        catalog(app, vec![b.clone(), a], false, cx);
        assert_eq!(
            active(app),
            "b",
            "restore by identity, not the old tab number"
        );
        resume(app, vec![b.clone(), window("a", 4, 120)], cx);
        assert_eq!(active(app), "b", "phone wins ties");
        let newer = window("a", 4, 130);
        catalog(app, vec![b.clone(), newer.clone()], false, cx);
        assert_eq!(active(app), "b", "drawer refresh may not move the reader");
        resume(app, vec![b, newer], cx);
        assert_eq!(
            active(app),
            "a",
            "refocus of the same laptop window is still a move"
        );
        assert!(app.connection.is_none());
    });
}

#[gpui::test]
fn losing_the_refocused_window_never_replays_an_older_focus(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        catalog(
            app,
            vec![window("a", 1, 100), window("b", 2, 50)],
            false,
            cx,
        );
        resume(app, vec![window("a", 1, 150), window("b", 2, 125)], cx);
        assert_eq!(active(app), "a");
        assert_eq!(app.synced.layout.history.selected_at_ms, 150);
        resume(app, vec![window("b", 2, 125)], cx);
        assert_eq!(active(app), "a", "missing presence is not focus or closure");
        resume(app, vec![window("b", 2, 151)], cx);
        assert_eq!(active(app), "b");
    });
}

#[gpui::test]
fn fallback_after_close_does_not_replay_old_focus_from_a_sleeping_computer(
    cx: &mut TestAppContext,
) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        app.synced
            .layout
            .history
            .select(Tab::Computer("a".into()), 150);
        catalog(app, vec![closed("a", 160), window("b", 1, 90)], false, cx);
        assert_eq!(active(app), "b");
        assert_eq!(app.synced.layout.history.selected_at_ms, 150);
        resume(app, vec![window("b", 1, 90), window("c", 2, 120)], cx);
        assert_eq!(active(app), "b");
        resume(app, vec![window("b", 1, 90), window("c", 2, 170)], cx);
        assert_eq!(active(app), "c");
    });
}

#[gpui::test]
fn transfers_and_transient_surfaces_keep_ownership_until_the_next_open(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        catalog(
            app,
            vec![window("a", 1, 100), window("b", 2, 80)],
            false,
            cx,
        );
        let rows = || vec![closed("a", 110), window("b", 2, 120)];
        app.git_info.open = true;
        resume(app, rows(), cx);
        assert_eq!(active(app), "a");
        app.git_info.open = false;
        app.tab_hold = Some(app.active_tab);
        resume(app, rows(), cx);
        assert_eq!(active(app), "a");
        app.tab_hold = None;
        app.synced.uncertain_submission = true;
        app.synced.submitted_draft = Some(("a".into(), "pending".into()));
        resume(app, rows(), cx);
        assert_eq!(active(app), "a");
        app.synced.submitted_draft = None;
        app.synced.uncertain_command = Some(("receipt".into(), "a".into()));
        resume(app, rows(), cx);
        assert_eq!(active(app), "a");
        app.synced.uncertain_submission = false;
        app.synced.uncertain_command = None;
        resume(app, rows(), cx);
        assert_eq!(active(app), "b");
        assert!(!ids(app).contains(&"a"));
    });
}

#[gpui::test]
fn confirmed_last_close_preserves_a_launcher_and_history(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        catalog(app, vec![window("a", 1, 100)], false, cx);
        app.close_tab(0, cx);
        assert_eq!(ids(app), ["a"]);
        resume(app, vec![closed("a", 110)], cx);
        assert_eq!(ids(app), ["-"]);
        assert!(!app.is_local_chat());
        assert!(app.synced.layout.history.selected.is_none());
        assert!(!app.synced.layout.history.dismissed("a"));
        assert!(app.synced.sessions.iter().any(|s| s.session_id == "a"));
    });
}

#[gpui::test]
fn legacy_focus_changes_only_on_an_actual_new_session_and_a_late_list_loses(
    cx: &mut TestAppContext,
) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        let rows = |focus| {
            ["a", "b", "c"]
                .into_iter()
                .enumerate()
                .map(|(i, id)| {
                    tile(
                        id,
                        "host",
                        [1, 1, i as u16 + 1, 1],
                        if id == focus { "focused" } else { "active" },
                    )
                })
                .collect()
        };
        catalog(app, rows("a"), false, cx);
        app.focus_tab(2, cx);
        for same in ["a", "", "a"] {
            resume(app, rows(same), cx);
            assert_eq!(active(app), "b");
        }
        resume(app, rows("c"), cx);
        assert_eq!(active(app), "c");
        app.refresh_foreground_layout(cx);
        app.focus_tab(2, cx);
        catalog(app, rows("a"), true, cx);
        assert_eq!(active(app), "b", "manual switch won the in-flight race");
        resume(app, rows("a"), cx);
        assert_eq!(active(app), "b");
        resume(app, rows("c"), cx);
        assert_eq!(
            active(app),
            "c",
            "a previous tap must not disable all future handoffs"
        );
    });
}

#[gpui::test]
fn phone_only_setting_is_hit_tested_and_newer_niri_cannot_override_it(cx: &mut TestAppContext) {
    use crate::app::account_coverage::{settle_settings_fixture, tap};
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        catalog(app, vec![window("a", 1, 10), window("b", 2, 20)], false, cx);
        app.screen = Screen::Settings;
        cx.notify();
    });
    settle_settings_fixture(&view, cx);
    tap(cx, "opening-tab");
    view.update(cx, |app, cx| {
        assert!(app.prefs.mobile_tab_only);
        app.screen = Screen::Chat;
        resume(app, vec![window("a", 1, 30), window("b", 2, 20)], cx);
        assert_eq!(active(app), "b");
        let saved = app.synced.layout.history.clone();
        begin(app, cx);
        app.synced.layout.history = saved;
        catalog(app, vec![window("a", 1, 40), window("b", 2, 20)], false, cx);
        assert_eq!(active(app), "b");
    });
}

#[gpui::test]
fn cloud_choice_and_sleeping_laptop_restore_but_closed_or_cached_targets_do_not(
    cx: &mut TestAppContext,
) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        app.synced
            .layout
            .history
            .select(Tab::Cloud("cloud".into()), 120);
        catalog(app, vec![window("a", 1, 110)], false, cx);
        assert!(!app.is_local_chat());
        assert!(!app.waiting_for_layout());
        app.session.session_id = Some("cloud".into());
        resume(app, vec![window("a", 1, 130)], cx);
        assert_eq!(active(app), "a");
        for (event, expected) in [(0, "b"), (80, "b"), (125, "a")] {
            begin(app, cx);
            app.synced
                .layout
                .history
                .select(Tab::Computer("b".into()), 120);
            catalog(
                app,
                vec![window("a", 1, 110), closed("b", event)],
                false,
                cx,
            );
            assert_eq!(active(app), expected);
        }
        begin(app, cx);
        app.synced
            .layout
            .history
            .select(Tab::Computer("gone".into()), 150);
        catalog(app, vec![window("a", 1, 110)], false, cx);
        assert_eq!(active(app), "a");
    });
}

#[gpui::test]
fn explicit_closes_mirror_once_and_reopens_are_not_tombstoned(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        let a = window("a", 1, 100);
        let b = window("b", 2, 50);
        let c = window("c", 3, 70);
        catalog(app, vec![a.clone(), b.clone(), c.clone()], false, cx);
        let mut expired = b.clone();
        expired.live = false;
        let mut wrong = closed("c", 125);
        wrong.host = Some("different computer".into());
        resume(app, vec![expired, wrong], cx);
        assert_eq!(ids(app), ["a", "b", "c", "-"]);
        catalog(
            app,
            vec![closed("a", 130), closed("b", 120), c.clone()],
            false,
            cx,
        );
        assert_eq!(
            active(app),
            "a",
            "ordinary refresh cannot move active editor"
        );
        assert!(!ids(app).contains(&"b"));
        resume(
            app,
            vec![closed("a", 130), closed("b", 120), window("c", 3, 140)],
            cx,
        );
        assert_eq!(active(app), "c");
        assert!(!ids(app).contains(&"a"));
        assert!(app.synced.sessions.iter().any(|s| s.session_id == "a"));
        app.open_local_chat(closed("b", 120), None, cx);
        resume(app, vec![closed("b", 120), c.clone()], cx);
        assert_eq!(
            active(app),
            "b",
            "a repeated close must not close reopened history"
        );
        resume(app, vec![window("a", 1, 170), c], cx);
        assert!(
            ids(app).contains(&"a"),
            "a reopened desktop session may be rediscovered"
        );
    });
}

#[gpui::test]
fn recalled_clip_prevents_automatic_close_in_foreground_and_while_parked(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        catalog(app, vec![window("a", 1, 100), window("b", 2, 90)], false, cx);
        let owner = app.active_tab;
        let clip = SessionImage::new("video/webm", vec![0x1a, 0x45, 0xdf, 0xa3]);
        assert!(app.session.stage_recalled_prompt("check".into(), vec![clip.clone()]));
        let rows = || vec![closed("a", 130), window("b", 2, 140)];
        resume(app, rows(), cx);
        assert_eq!(active(app), "a");
        app.focus_tab(2, cx);
        catalog(app, rows(), false, cx);
        assert_eq!(active(app), "b");
        assert!(app.attach.pending.is_empty() && app.composer.read(cx).text().is_empty());
        assert!(app.tab_session(owner).unwrap().has_recalled_prompt());
        app.focus_tab(owner, cx);
        assert_eq!(app.composer.read(cx).text(), "check");
        assert_eq!(app.attach.pending, [clip]);
        assert!(!app.session.has_recalled_prompt());
    });
}

#[gpui::test]
fn drafts_attachments_voice_and_explicit_navigation_survive_graceful_closes(
    cx: &mut TestAppContext,
) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        catalog(
            app,
            vec![window("a", 1, 100), window("b", 2, 90), window("c", 3, 70)],
            false,
            cx,
        );
        app.composer
            .update(cx, |i, cx| i.set_text("do not lose", cx));
        let rows = || vec![closed("a", 130), closed("b", 130), window("c", 3, 140)];
        resume(app, rows(), cx);
        assert_eq!(active(app), "a");
        assert_eq!(app.composer.read(cx).text(), "do not lose");
        // B's first close was confirmed. A new live report can open it again.
        resume(app, vec![window("b", 2, 160)], cx);
        assert_eq!(active(app), "a");
        app.attach
            .pending
            .push(SessionImage::new("image/jpeg", vec![42]));
        app.focus_tab(3, cx);
        app.voice.starting = true;
        resume(app, vec![closed("a", 135), window("b", 2, 170)], cx);
        assert!(app.voice.starting);
        assert!(ids(app).contains(&"a"));
        app.voice.starting = false;
        app.focus_tab(1, cx);
        assert_eq!(app.composer.read(cx).text(), "do not lose");
        assert_eq!(app.attach.pending.len(), 1);
        app.composer.update(cx, |i, cx| i.set_text("", cx));
        app.synced.layout.history.selected_at_ms = 100;
        resume(app, rows(), cx);
        assert_eq!(active(app), "a");
        assert_eq!(app.attach.pending.len(), 1);
    });
}

#[gpui::test]
fn phone_dismissal_survives_cold_open_until_a_new_focus_or_explicit_reopen(
    cx: &mut TestAppContext,
) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        begin(app, cx);
        let rows = || vec![window("a", 1, 100), window("b", 2, 90)];
        catalog(app, rows(), false, cx);
        app.close_tab(2, cx);
        let saved = app.synced.layout.history.clone();
        begin(app, cx);
        app.synced.layout.history = saved;
        catalog(app, rows(), false, cx);
        assert!(!ids(app).contains(&"b"));
        app.synced.layout.history.dismiss("b".into(), 110);
        resume(app, vec![window("a", 1, 100), window("b", 2, 120)], cx);
        assert_eq!(active(app), "b");
        app.close_tab(app.active_tab, cx);
        assert!(app.synced.layout.history.dismissed("b"));
        app.open_local_chat(window("b", 2, 120), None, cx);
        assert!(!app.synced.layout.history.dismissed("b"));
        assert_eq!(active(app), "b");
        app.sign_out(cx);
        assert_eq!(app.synced.layout.history, Default::default());
    });
}
