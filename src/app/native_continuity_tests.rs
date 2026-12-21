use super::*;
use crate::app::navigation_coverage::{draw, mount, tap};

/// Opt-in companion to the isolated Worker + gateway + synthetic desktop
/// fixture. The dev-only core hook pins both HTTP origins to numeric loopback.
#[cfg(all(debug_assertions, target_os = "linux"))]
#[gpui::test]
#[ignore = "requires the synthetic continuity gateway and relay loopback fixture"]
fn native_continuity_loopback(cx: &mut gpui::TestAppContext) {
    use std::io::Write as _;
    let account = continuity::install_test_loopback().expect("synthetic loopback account");
    let id = std::env::var("JCODE_CONTINUITY_SESSION_ID").unwrap();
    let expected_active = std::env::var("JCODE_CONTINUITY_ACTIVE_ID").ok();
    let prompt = std::env::var("JCODE_CONTINUITY_PROMPT").unwrap();
    assert!(continuity::eligible(&account));
    cx.executor().allow_parking();
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.account = Some(account);
        app.offline = false;
        app.open_external_session(id.clone(), None, cx);
    });
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut active = None;
    let mut original = None;
    let mut sent = false;
    loop {
        cx.dispatcher.run_until_parked();
        // GPUI's headless dispatcher has no display link. Render the closing
        // external-lookup drawer until its last input mask has gone away.
        if view.read_with(cx, |app, _| !app.drawer_open && app.drawer_t > 0.) {
            draw(cx);
        }
        let (status, turn, revision, posted, desktop_prompt, phone_prompt, answer) = view.read_with(cx, |app, _| {
            let session = &app.session;
            let chat = app.synced.chats.get(&app.active_tab);
            let native = chat.map(|chat| &chat.native);
            let snapshot = native.and_then(|n| n.snapshot.as_ref());
            if let Some(chat) = chat {
                assert_eq!(session.session_id.as_ref(), Some(&id));
                assert_eq!(*original.get_or_insert(app.active_tab), app.active_tab);
                assert!(app.connection.is_none() && app.auto_send.is_none());
                assert_eq!(app.tab_order.len(), 2);
                assert!(!app.local_chat_cloud_failover(session));
                assert!(!app.synced.submitting && !app.local_transfer_in_flight(&id));
                if chat.session.live && snapshot.is_some() {
                    assert!(!app.local_chat_ready(session));
                }
            }
            let has = |role, text: &str| {
                session
                    .transcript
                    .iter()
                    .any(|row| row.role == role && row.text.trim() == text)
            };
            (
                app.native_status_for(session),
                snapshot.and_then(|s| s.active_turn_id.clone()),
                snapshot.and_then(|s| s.revision.clone()),
                native.map(|n| n.posted.clone()).unwrap_or_default(),
                has(Role::User, "Inspect the workspace"),
                has(Role::User, prompt.trim()),
                session
                    .transcript
                    .last()
                    .is_some_and(|e| e.role == Role::Assistant && e.text.trim() == "done"),
            )
        });
        if active.is_none()
            && let Some(turn) = turn
            && desktop_prompt
        {
            if let Some(expected) = &expected_active {
                assert_eq!(&turn, expected);
            }
            assert_eq!(status, Some(Status::Working));
            draw(cx);
            assert!(cx.debug_bounds("composer-connection-status").is_some());
            active = Some(turn);
            println!("JCODE_CONTINUITY_ACTIVE");
            std::io::stdout().flush().unwrap();
        }
        assert!(posted.len() <= 1, "a tap cannot be retried");
        if !sent
            && active.is_some()
            && status == Some(Status::Ready)
            && revision == active
            && answer
            && view.read_with(cx, |app, _| !app.drawer_open && app.drawer_t == 0.)
        {
            view.update(cx, |app, cx| {
                assert!(app.computer_session(app.active_tab).unwrap().offline_for_native());
                assert!(app.local_chat_ready(&app.session));
                app.composer.update(cx, |input, cx| input.set_text(prompt.clone(), cx));
                cx.notify();
            });
            println!("JCODE_CONTINUITY_READY");
            std::io::stdout().flush().unwrap();
            tap(cx, "send");
            view.read_with(cx, |app, _| {
                let native = &app.synced.chats[&app.active_tab].native;
                assert!(
                    native.pending() || !native.posted.is_empty(),
                    "tap did not dispatch: status={:?}, drawer_open={}, drawer_t={}",
                    app.native_status_for(&app.session),
                    app.drawer_open,
                    app.drawer_t
                );
            });
            sent = true;
        } else if sent
            && status == Some(Status::Ready)
            && phone_prompt
            && desktop_prompt
            && answer
            && let [turn] = &posted[..]
            && revision.as_ref() == Some(turn)
        {
            draw(cx);
            view.update(cx, |app, cx| {
                assert!(app.composer.read(cx).text().is_empty());
                assert!(!app.pending_computer_delivery(app.active_tab));
                app.offline = true;
                app.auth_generation += 1;
            });
            println!("JCODE_CONTINUITY_COMMITTED {turn}");
            std::io::stdout().flush().unwrap();
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out: status={status:?}, active_seen={}, sent={sent}, posted={}, desktop_prompt={desktop_prompt}, phone_prompt={phone_prompt}, answer={answer}",
            active.is_some(),
            posted.len()
        );
        // The relay expires presence in wall time. Drive only GPUI's simulated
        // timer here, never the command or history reducers directly.
        let tick = Duration::from_millis(50);
        std::thread::sleep(tick);
        cx.executor().advance_clock(tick);
    }
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.dispatcher.run_until_parked();
    cx.executor().forbid_parking();
}
