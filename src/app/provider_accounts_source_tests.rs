//! Offline quota fixtures only. Neither Cloud nor a computer is contacted.
use super::*;
use crate::app::navigation_coverage::{draw, drawer, mount, tap};
use gpui::{Modifiers, ScrollDelta, ScrollWheelEvent, TestAppContext, TouchPhase, point, size};
use jcode_mobile_core::mobile_sync::SyncedSession;
use serde_json::{Value, json};

fn usage(session_id: &str, accounts: Value) -> ConnectionOutput {
    ConnectionOutput::Event(
        serde_json::from_value(json!({
            "ev":"runtime_command_result", "session_id":session_id, "command":"usage",
            "message":"", "data":{"openai":accounts}
        }))
        .unwrap(),
    )
}

fn computer(id: &str, host: &str, context: Value) -> SyncedSession {
    serde_json::from_value(json!({
        "session_id":id, "source":"local", "live":true, "message_count":0,
        "host":host, "context":context,
    }))
    .unwrap()
}

fn forecast(mask: &str) -> ConnectionOutput {
    ConnectionOutput::ServingRoute {
        session_id: "session_exec-new".into(),
        route: jcode_mobile_core::ServingRoute {
            provider: Some("openai"),
            model: Some("gpt-test".into()),
            selected_auth_method: Some("oauth"),
            selected_account_masked_email: Some(mask.into()),
            ..Default::default()
        },
    }
}

fn inventory(id: &str, host: &str) -> SyncedSession {
    computer(
        id,
        host,
        json!({"account_usage":[
            {"provider":"openai","auth_method":"oauth","email":"w***k@work.test",
                "windows":[{"label":"5h","left_pct":95}]},
            {"provider":"openai","auth_method":"oauth","email":"p***l@example.test",
                "windows":[{"label":"5h","left_pct":27}]},
            {"provider":"anthropic","auth_method":"oauth","email":"p***l@example.test",
                "windows":[{"label":"5h","left_pct":88}]}
        ]}),
    )
}

#[gpui::test]
fn fresh_home_shows_the_first_attempt_not_the_first_or_fullest_login(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("vm".into());
        app.session.apply(usage(
            "vm",
            json!([{
                "label":"elsewhere", "email":"p***l@example.test", "five_hour_ratio":0.01
            }]),
        ));
        app.new_tab(cx);
        app.session.session_id = Some("session_exec-new".into());
        app.session.phase = ConnectionPhase::Connected;
        app.session.apply(forecast("p***l@example.test"));
        app.synced.replace_sessions(vec![inventory("a", "desk")]);
        let now = sidebar::now_ms();
        let mut groups = app.provider_groups(&app.session, now);
        assert_eq!(compact_home(&mut groups), Some(4));
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].source, "Computer · desk");
        assert!(groups[0].next);
        assert_eq!(groups[0].active, None, "a prediction is not a receipt");
        assert_eq!(groups[0].accounts.len(), 1);
        let row = &groups[0].accounts[0];
        assert_eq!(row.name, "p***l@example.test");
        assert_eq!(row.windows[0].left_pct, 27);
        assert!(app.session.account_label.is_none() && app.session.account_usage.is_empty());
        assert!(
            app.composer_limits(&app.session, app.active_tab, now)
                .is_none()
        );
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("home-account-0").is_some());
    assert!(cx.debug_bounds("home-account-1").is_none());
    tap(cx, "home-all-accounts");
    view.read_with(cx, |app, _| {
        assert!(app.drawer_open && app.synced.accounts_expanded);
        let groups = app.provider_groups(&app.session, sidebar::now_ms());
        assert_eq!(groups[0].accounts.len(), 3);
        assert!(groups[0].next);
        assert_eq!(groups[0].accounts[0].name, "p***l@example.test");
        assert_eq!(groups[0].accounts[1].name, "w***k@work.test");
        assert_eq!(groups[1].source, "Cloud VM");
        // The original report stays in server order, even after opening the drawer.
        let report = app.synced.sessions[0].context.as_ref().unwrap();
        assert_eq!(report.account_usage[0].name, "w***k@work.test");
        assert!(groups.iter().all(|g| g.active.is_none()));
    });
}

#[gpui::test]
fn preview_follows_fallback_but_missing_or_ambiguous_usage_stays_unattributed(
    cx: &mut TestAppContext,
) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, _| {
        let now = sidebar::now_ms();
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("session_exec-new".into());
        app.session.apply(forecast("w***k@work.test"));
        let home = |app: &MobileApp, at| {
            let mut groups = app.provider_groups(&app.session, at);
            compact_home(&mut groups);
            assert_eq!(groups.len(), 1);
            assert_eq!(groups[0].accounts.len(), 1);
            groups.remove(0).accounts.remove(0)
        };
        app.synced.replace_sessions(vec![inventory("a", "desk")]);
        assert_eq!(home(app, now).windows[0].left_pct, 95);
        app.session.apply(forecast("p***l@example.test"));
        assert_eq!(home(app, now).windows[0].left_pct, 27);
        assert!(home(app, now + LIVE_FOR_MS + 1000).windows.is_empty());
        app.synced
            .replace_sessions(vec![inventory("a", "desk"), inventory("b", "second")]);
        let row = home(app, now);
        assert_eq!(row.name, "p***l@example.test");
        assert!(row.windows.is_empty());
        app.session
            .serving_route
            .as_mut()
            .unwrap()
            .selected_auth_method = Some("api_key");
        assert_eq!(home(app, now).name, "API key");
        app.session.serving_route.as_mut().unwrap().auth_method = Some("oauth");
        assert!(next_account(&app.session).is_none());
        app.session.apply(forecast("unmasked@example.test"));
        let row = home(app, now);
        assert_eq!(row.name, "OAuth");
        assert!(row.windows.is_empty());
        app.session
            .serving_route
            .as_mut()
            .unwrap()
            .selected_account_masked_email = None;
        app.synced.replace_sessions(vec![inventory("a", "desk")]);
        assert_eq!(home(app, now), row, "a missing mask is not a match");
        app.session.apply(forecast("p***l@example.test"));
        app.session.is_processing = true;
        assert!(next_account(&app.session).is_none());
        app.session.is_processing = false;
        app.session.phase = ConnectionPhase::Sleeping;
        assert!(next_account(&app.session).is_none());
    });
}

#[gpui::test]
fn two_vm_accounts_collapse_to_the_attached_login_even_when_work_is_pinned(
    cx: &mut TestAppContext,
) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, _| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("vm".into());
        app.session.provider_name = Some("OpenAI".into());
        app.session.account_label = Some("work".into());
        app.session.apply(usage(
            "vm",
            json!([
                {"label":"personal", "email":"p***l@example.test", "five_hour_ratio":0.01},
                {"label":"work", "email":"w***k@work.test", "five_hour_ratio":0.36}
            ]),
        ));
        let mut groups = app.provider_groups(&app.session, sidebar::now_ms());
        assert_eq!(compact_home(&mut groups), Some(2));
        assert_eq!(groups[0].active, Some(0));
        assert_eq!(groups[0].accounts[0].name, "w***k@work.test");
        assert_eq!(groups[0].accounts[0].windows[0].left_pct, 64);
        app.session.auth_method = Some("oauth".into());
        app.session.account_masked_email = Some("a***b@other.test".into());
        let mut changed = app.provider_groups(&app.session, sidebar::now_ms());
        compact_home(&mut changed);
        assert_eq!(changed[0].accounts[0].name, "a***b@other.test");
        assert!(changed[0].accounts[0].windows.is_empty());
    });
}

#[gpui::test]
fn late_usage_on_an_attached_tab_reaches_fresh_home_without_retargeting_it(
    cx: &mut TestAppContext,
) {
    let (view, cx) = mount(cx);
    let (tx, rx) = unbounded();
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("attached".into());
        app.session.provider_name = Some("OpenAI".into());
        app.session.account_label = Some("work".into());
        app.pump(app.active_tab, rx, cx);
        app.new_tab(cx);
    });
    tx.unbounded_send(usage(
        "attached",
        json!([{
            "label":"work", "email":"a***z@example.test", "five_hour_ratio":0.33
        }]),
    ))
    .unwrap();
    cx.run_until_parked();
    draw(cx);
    assert!(cx.debug_bounds("home-account-0").is_some());
    drawer(&view, cx);
    tap(cx, "drawer-accounts");
    draw(cx);
    assert!(cx.debug_bounds("drawer-account-0").is_some());
    view.update(cx, |app, cx| {
        let now = sidebar::now_ms();
        let groups = app.provider_groups(&app.session, now);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].source, "Cloud VM");
        assert_eq!(groups[0].accounts[0].windows[0].left_pct, 67);
        assert_eq!(groups[0].active, None);
        assert!(app.session.session_id.is_none() && app.session.account_usage.is_empty());
        assert!(app.session.transcript.is_empty() && app.connection.is_none());
        app.parked[0].session.account_usage_received =
            Some(std::time::Instant::now() - RUNTIME_FRESH);
        assert!(app.provider_groups(&app.session, now).is_empty());
        app.parked[0].session.account_usage_received = Some(std::time::Instant::now());
        app.parked[0].lazy_startup = true;
        assert!(app.provider_groups(&app.session, now).is_empty());
        app.parked[0].lazy_startup = false;
        app.parked[0].session.phase = ConnectionPhase::Sleeping;
        assert!(app.provider_groups(&app.session, now).is_empty());
        app.parked[0].session.phase = ConnectionPhase::Connected;
        app.synced.replace_sessions(vec![computer(
            "new",
            "laptop",
            json!({
                "auth_method":"oauth", "account_masked_email":"b***y@example.test"
            }),
        )]);
        assert_eq!(app.provider_groups(&app.session, now).len(), 2);
        let account = app.account.take();
        assert!(app.provider_groups(&app.session, now).is_empty());
        app.discard_account_workspace(cx);
        app.account = account;
        assert!(app.provider_groups(&app.session, now).is_empty());
    });
}

#[gpui::test]
fn newest_workspace_report_wins_and_mask_collisions_never_select_a_quota(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let now = sidebar::now_ms();
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("vm".into());
        app.session.apply(usage(
            "vm",
            json!([{
                "label":"work", "email":"a***z@example.test", "five_hour_ratio":0.9
            }]),
        ));
        app.new_tab(cx);
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("session_exec-sandbox".into());
        app.session.provider_name = Some("OpenAI OAuth".into());
        app.session.auth_method = Some("oauth".into());
        app.session.account_masked_email = Some("a***z@example.test".into());
        app.session.apply(usage(
            "session_exec-sandbox",
            json!([
                {"label":"home", "email":"a***z@example.test", "five_hour_ratio":0.5},
                {"label":"work", "email":"a***z@example.test", "five_hour_ratio":0.75}
            ]),
        ));
        let groups = app.provider_groups(&app.session, now);
        assert_eq!(groups.len(), 2);
        assert!(groups.iter().all(|g| g.active.is_none()));
        app.session.account_label = Some("work".into());
        let groups = app.provider_groups(&app.session, now);
        assert_eq!(groups[0].source, "Cloud VM");
        assert_eq!(groups[0].active, None);
        assert_eq!(groups[1].source, "Cloud chat");
        assert_eq!(groups[1].active, Some(1));
        assert_eq!(groups[1].accounts[1].windows[0].left_pct, 25);
        app.synced.replace_sessions(vec![computer(
            "session_exec-sandbox",
            "unrelated",
            json!({
                "auth_method":"oauth", "account_masked_email":"a***z@example.test"
            }),
        )]);
        assert!(app.provider_groups(&app.session, now)[2].active.is_none());
        app.synced.replace_sessions(vec![]);
        app.new_tab(cx);
        app.session.session_id = Some("new-vm".into());
        app.session.phase = ConnectionPhase::Connected;
        app.session.apply(usage("new-vm", json!([])));
        let groups = app.provider_groups(&app.session, now);
        assert_eq!(
            groups.len(),
            1,
            "a newer empty inventory revokes the older VM report"
        );
        assert_eq!(groups[0].source, "Cloud chat");
        assert_eq!(groups[0].active, None);
    });
}

#[gpui::test]
fn refresh_is_once_per_connected_workspace_and_skips_fresh_or_offline_tabs(
    cx: &mut TestAppContext,
) {
    use jcode_mobile_core::jcode_sdk::{Error, ErrorKind};
    let (view, cx) = mount(cx);
    // A real command queue with no transport. Request IDs measure enqueues
    // without ever touching credentials, opening a socket or waking a host.
    let connection = Connection::start(
        Config::custom(std::sync::Arc::new(|| {
            Err(Error::new(ErrorKind::Cancelled, "offline"))
        })),
        None,
        |_| {},
    );
    let probe = || connection.send(|id| Request::Ping { id });
    view.update(cx, |app, cx| {
        for sid in ["vm-one", "vm-two", "session_exec-fixture"] {
            if app.session.session_id.is_some() {
                app.new_tab(cx);
            }
            app.connection = Some(connection.clone());
            app.session.phase = ConnectionPhase::Connected;
            app.session.session_id = Some(sid.into());
        }
        let initial = probe();
        app.refresh_connected_limits();
        assert_eq!(probe(), initial + 1);
        app.offline = false;
        app.refresh_connected_limits();
        assert_eq!(probe(), initial + 4, "two workspaces, not three chats");
        app.session.account_usage_received = Some(std::time::Instant::now());
        app.refresh_connected_limits();
        assert_eq!(probe(), initial + 6, "only the VM is due");
        app.offline = true;
        connection.stop();
    });
}

#[gpui::test]
fn cold_heartbeat_is_identity_only_and_an_empty_report_is_not_a_home_card(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let context = json!({"auth_method":"oauth", "account_masked_email":"a***z@example.test"});
        app.synced.replace_sessions(vec![
            computer("zero", "laptop", context.clone()),
            computer("also-zero", "laptop", context),
            computer(
                "bad",
                "another",
                json!({"auth_method":"oauth", "account_masked_email":"private@example.test"}),
            ),
        ]);
        let now = sidebar::now_ms();
        let groups = app.provider_groups(&app.session, now);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].accounts.len(), 1);
        let row = &groups[0].accounts[0];
        assert_eq!(row.name, "a***z@example.test");
        assert_eq!(row.status(), AccountStatus::Unknown);
        assert!(row.windows.is_empty());
        assert_eq!(quota_note(row), Some("No limits reported"));
        assert!(
            app.provider_groups(&app.session, now + LIVE_FOR_MS)
                .is_empty()
        );
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("home-account-0").is_some());
    assert!(cx.debug_bounds("local-session-0").is_none());
    view.update(cx, |app, cx| {
        app.synced.replace_sessions(vec![]);
        app.session.account_usage_received = Some(std::time::Instant::now());
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("home-accounts").is_none());
    drawer(&view, cx);
    tap(cx, "drawer-accounts");
    draw(cx);
    assert!(cx.debug_bounds("drawer-limits-note").is_some());
    assert!(cx.debug_bounds("drawer-account-0").is_none());
}

#[gpui::test]
fn repeated_daemon_reports_deduplicate_and_large_inventories_scroll_on_a_phone(
    cx: &mut TestAppContext,
) {
    let (view, cx) = mount(cx);
    let context = json!({"account_usage":[{
        "provider":"openai", "auth_method":"oauth", "email":"a***z@example.test",
        "windows":[{"label":"5h", "left_pct":12},{"label":"7d", "left_pct":43},
            {"label":"Gemini", "left_pct":24},{"label":"Claude", "left_pct":21},
            {"label":"Sonnet", "left_pct":88},{"label":"Opus", "left_pct":19}]
    }]});
    view.update(cx, |app, cx| {
        app.synced.replace_sessions(
            (0..14)
                .map(|i| computer(&format!("r{i}"), "laptop", context.clone()))
                .collect(),
        );
        let now = sidebar::now_ms();
        let groups = app.provider_groups(&app.session, now);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].accounts[0].windows.len(), 6);
        let spoken = spoken_account(
            &groups[0].source,
            &groups[0].accounts[0],
            Some("current"),
            now,
        );
        assert!(spoken.contains("5h: 12% left") && spoken.contains("Opus: 19% left"));
        assert!(!spoken.contains("fixture"));
        app.synced.replace_sessions(
            (0..14)
                .map(|i| computer(&format!("r{i}"), &format!("computer-{i}"), context.clone()))
                .collect(),
        );
        cx.notify();
    });
    for width in [430., 390., 320.] {
        view.update(cx, |app, cx| {
            app.device = Some((width, 700.));
            cx.notify();
        });
        cx.simulate_resize(size(px(width), px(700.)));
        draw(cx);
        let card = cx.debug_bounds("home-accounts").unwrap();
        assert!(card.left() >= px(0.) && card.right() <= px(width));
        assert!(card.size.height < px(360.));
        // Without a route, picking a single one of fourteen hosts is misleading.
        assert!(cx.debug_bounds("home-account-0").is_none());
        assert!(cx.debug_bounds("home-account-1").is_none());
        assert!(cx.debug_bounds("home-all-accounts").unwrap().size.height >= px(44.));
    }
    tap(cx, "home-all-accounts");
    view.update(cx, |app, cx| {
        assert!(app.drawer_open && app.synced.accounts_expanded);
        assert!(app.session.session_id.is_none() && app.parked.is_empty());
        app.drawer_t = 1.;
        cx.notify();
    });
    draw(cx);
    let overview = cx.debug_bounds("drawer-overview").unwrap();
    assert!(cx.debug_bounds("drawer-account-0").unwrap().right() <= overview.right());
    assert!(cx.debug_bounds("drawer-account-14").is_none());
    for _ in 0..40 {
        if cx.debug_bounds("drawer-account-13").unwrap().bottom() <= overview.bottom() {
            break;
        }
        cx.simulate_event(ScrollWheelEvent {
            position: overview.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(-140.))),
            touch_phase: TouchPhase::Moved,
            modifiers: Modifiers::default(),
        });
        draw(cx);
    }
    let last = cx.debug_bounds("drawer-account-13").unwrap();
    assert!(last.bottom() <= overview.bottom() && last.top() >= overview.top());
}
