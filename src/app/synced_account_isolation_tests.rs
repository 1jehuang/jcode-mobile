//! Same-credential reauthentication must not revive a previous login's requests.
//! Actual production completion handlers are injected, never HTTP or SSH.
use super::super::account_coverage::{account, draw, mount};
use super::*;
use gpui::TestAppContext;

fn command() -> Command {
    serde_json::from_value(serde_json::json!({
        "command_id": "same-poll", "kind": "transfer", "session_id": "local-work",
        "status": "done", "result_session_id": "old-login-destination"
    }))
    .unwrap()
}

#[gpui::test]
fn external_lookup_origin_rejects_manual_tab_or_session_navigation(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.adopt_account(account(), cx);
        app.session.session_id = Some("origin-session".into());
        let tab = app.active_tab;
        let session = app.session.session_id.clone();
        assert!(app.external_lookup_origin_current(tab, &session));
        app.new_tab_on_workspace(None, app.directory_workspace(), cx);
        assert!(!app.external_lookup_origin_current(tab, &session));
        app.focus_tab(tab, cx);
        app.session.session_id = Some("manually-opened".into());
        assert!(!app.external_lookup_origin_current(tab, &session));
    });
}

#[gpui::test]
fn catalog_and_receipt_timers_require_their_own_current_success(cx: &mut TestAppContext) {
    use mobile_sync::ReadFailure::{Server, Timeout, Unauthorized};
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let account = account();
        app.adopt_account(account.clone(), cx);
        app.synced = State::fixture();
        let auth = app.auth_generation;
        app.synced.refresh_epoch = 3;
        let inventory = app.synced.sessions.clone();
        assert!(!app.apply_synced_catalog(&account, auth, 3, false, Err(Timeout), cx));
        let start = std::time::SystemTime::UNIX_EPOCH;
        app.synced.catalog_outage.as_mut().unwrap().since = start;
        app.synced.refresh_epoch = 4;
        assert!(!app.apply_synced_catalog(&account, auth, 4, false, Err(Timeout), cx));
        assert!(!app.apply_synced_catalog(&account, auth, 3, false, Ok(vec![]), cx));
        assert_eq!(app.drawer_issue().unwrap().since, Some(start));
        assert!(app.synced.sessions.iter().map(|s| &s.session_id)
            .eq(inventory.iter().map(|s| &s.session_id)), "an outage is not an empty list");
        assert!(app.apply_synced_catalog(&account, auth, 4, false, Ok(inventory.clone()), cx));
        assert!(app.drawer_issue().is_none());
        app.complete_synced_commands(&account, auth, 4, Err(Unauthorized), cx);
        let commands = app.drawer_issue().unwrap();
        assert!(commands.title().starts_with("Sync needs sign-in · "));
        app.synced.refresh_epoch = 5;
        assert!(!app.apply_synced_catalog(&account, auth, 5, false, Err(Server), cx));
        assert!(app.drawer_issue().unwrap().title().starts_with("Sync service error · "));
        assert!(app.apply_synced_catalog(&account, auth, 5, false, Ok(inventory), cx));
        app.complete_synced_commands(&account, auth, 4, Ok(vec![]), cx);
        assert_eq!(app.drawer_issue(), Some(commands));
        app.complete_synced_commands(&account, auth, 5, Ok(vec![]), cx);
        assert!(app.drawer_issue().is_none());
        app.complete_synced_commands(&account, auth, 5, Err(Timeout), cx);
        app.sign_out(cx);
        app.adopt_account(account.clone(), cx);
        app.complete_synced_commands(&account, auth, 5, Err(Unauthorized), cx);
        assert!(app.drawer_issue().is_none(), "no evidence from a prior login");
    });
}

#[gpui::test]
fn a_transfer_receipt_problem_belongs_to_its_source_not_the_cloud_tab(cx: &mut TestAppContext) {
    use super::super::navigation_coverage::mount;
    use mobile_sync::ReadFailure::Timeout;
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let account = app.account.clone().unwrap();
        let auth = app.auth_generation;
        let cloud = app.active_tab;
        app.synced = State::fixture();
        let source = app.synced.sessions[1].clone();
        app.open_local_chat(source, Some("Do not resubmit".into()), cx);
        let local = app.active_tab;
        let pending = app.synced.commands[0].clone();
        app.synced.polling = Some(pending.command_id.clone());
        assert!(!app.complete_transfer_poll(&account, auth, "pending", "local-pending", Err(Timeout), cx));
        let issue = app.drawer_issue().unwrap();
        assert!(issue.title().starts_with("Receipt check timed out · "));
        assert_eq!(app.link_notice(local, &app.session), Some(issue));
        assert!(app.pending_computer_delivery(local));
        assert!(app.synced.error.is_none());
        app.focus_tab(cloud, cx);
        assert_eq!(app.receipt_outage(cloud), None);
        assert!(!app.complete_transfer_poll(&account, auth, "pending", "local-pending", Ok(pending), cx));
        assert_eq!(app.active_tab, cloud);
        assert!(app.drawer_issue().is_none() && app.receipt_outage(local).is_none());
        assert!(app.pending_computer_delivery(local), "a running receipt isn't completion");
        app.focus_tab(local, cx);
        assert_eq!(app.composer.read(cx).text(), "Do not resubmit");
    });
}

#[gpui::test]
fn drawer_retry_is_inert_during_lookup_and_phone_loss_then_opens_only_a_draft(cx: &mut TestAppContext) {
    use super::super::navigation_coverage::{draw, mount, tap};
    use crate::notify::PushEvent::NetworkUnavailable;
    let _settings = crate::system::settings_fixture(1.6, true, true);
    let (view, cx) = mount(cx);
    cx.simulate_resize(gpui::size(px(320.), px(568.)));
    let cloud = view.update(cx, |app, cx| {
        app.device = Some((320., 568.));
        app.synced = State::fixture();
        app.drawer_open = true;
        app.drawer_t = 1.;
        app.synced.external_retry = Some(("local-work".into(), Some("Reply for review".into())));
        ReadOutage::record(&mut app.synced.lookup_outage, mobile_sync::ReadFailure::Missing);
        app.synced.external_loading = true;
        cx.notify();
        app.active_tab
    });
    draw(cx);
    tap(cx, "drawer-local-status");
    let issue = view.update(cx, |app, cx| {
        assert_eq!(app.active_tab, cloud);
        let issue = app.drawer_issue().unwrap();
        app.synced.external_loading = false;
        app.on_push(NetworkUnavailable(true), cx);
        assert_eq!(app.drawer_issue(), app.phone_notice());
        issue
    });
    draw(cx);
    tap(cx, "drawer-local-status");
    view.update(cx, |app, cx| {
        assert_eq!(app.active_tab, cloud);
        app.on_push(NetworkUnavailable(false), cx);
        assert_eq!(app.drawer_issue(), Some(issue));
    });
    draw(cx);
    let target = cx.debug_bounds("drawer-local-status").unwrap();
    assert!(target.size.height >= px(44.) && target.right() <= px(320.) && target.bottom() <= px(568.), "{target:?}");
    tap(cx, "drawer-local-status");
    view.read_with(cx, |app, cx| {
        assert_ne!(app.active_tab, cloud);
        assert!(app.synced.external_retry.is_none() && app.synced.lookup_outage.is_none());
        assert_eq!(app.composer.read(cx).text(), "Reply for review");
        assert!(app.is_local_chat() && app.connection.is_none() && app.auto_send.is_none());
    });
}

#[gpui::test]
fn drawer_retry_of_cloud_notification_only_recovers_the_reply_for_review(cx: &mut TestAppContext) {
    use super::super::navigation_coverage::{draw, mount, tap};
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.session_id = Some("cloud-now-open".into());
        app.session.phase = crate::app::ConnectionPhase::Connected;
        app.drawer_open = true;
        app.drawer_t = 1.;
        app.synced.external_retry = Some(("cloud-now-open".into(), Some("reply".into())));
        ReadOutage::record(&mut app.synced.lookup_outage, mobile_sync::ReadFailure::Timeout);
        cx.notify();
    });
    draw(cx);
    tap(cx, "drawer-local-status");
    view.update(cx, |app, cx| {
        app.flush_pending_send(cx);
        assert!(!app.drawer_open && app.synced.external_retry.is_none());
        assert!(app.session.transcript.is_empty() && app.auto_send.is_none());
        assert_eq!(app.composer.read(cx).text(), "reply");
    });
}

#[gpui::test]
fn uncertain_submission_needs_positive_reconciliation(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let expected = account();
        app.adopt_account(expected.clone(), cx);
        app.synced = State::fixture();
        app.synced.uncertain_submission = true;
        app.synced.submitted_draft = Some(("local-work".into(), "draft".into()));
        app.complete_synced_refresh(&expected, app.auth_generation, Ok((vec![], Ok(vec![]))), cx);
        assert!(app.synced.uncertain_submission);
        app.complete_synced_refresh(&expected, app.auth_generation, Err("offline".into()), cx);
        assert!(app.synced.uncertain_submission);
        app.complete_synced_refresh(
            &expected,
            app.auth_generation,
            Ok((vec![], Ok(vec![command()]))),
            cx,
        );
        assert!(
            app.synced.uncertain_submission,
            "a same-source command from another client cannot identify our lost POST"
        );
        app.synced.uncertain_command = Some(("same-poll".into(), "local-work".into()));
        app.complete_synced_refresh(
            &expected,
            app.auth_generation,
            Ok((vec![], Ok(vec![command()]))),
            cx,
        );
        assert!(!app.synced.uncertain_submission);
    });
}

#[gpui::test]
fn invalid_poll_stays_blocked_until_valid_matching_refresh(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let expected = account();
        app.adopt_account(expected.clone(), cx);
        for status in ["unknown", "done"] {
            app.synced = State::fixture();
            app.synced.polling = Some("same-poll".into());
            let mut invalid = command();
            invalid.status = status.into();
            invalid.result_session_id = None;
            assert!(app.complete_transfer_poll(
                &expected,
                app.auth_generation,
                "same-poll",
                "local-work",
                Ok(invalid),
                cx
            ));
            assert!(app.synced.uncertain_submission);
            app.complete_synced_refresh(
                &expected,
                app.auth_generation,
                Ok((vec![], Ok(vec![]))),
                cx,
            );
            assert!(app.synced.uncertain_submission);
            app.complete_synced_refresh(
                &expected,
                app.auth_generation,
                Ok((vec![], Ok(vec![command()]))),
                cx,
            );
            assert!(!app.synced.uncertain_submission);
        }
    });
}

#[gpui::test]
fn same_account_aba_refresh_cannot_replace_new_login_inventory(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let expected = account();
        app.adopt_account(expected.clone(), cx);
        let old = app.auth_generation;
        app.sign_out(cx);
        app.adopt_account(expected.clone(), cx);
        app.synced = State::fixture();
        app.synced.loading = true;
        app.synced.uncertain_submission = true;
        app.complete_synced_refresh(&expected, old, Ok((vec![], Ok(vec![]))), cx);
        assert!(
            app.synced.loading,
            "old refresh cleared replacement login's pending request"
        );
        assert!(
            !app.synced.sessions.is_empty(),
            "old refresh replaced new login inventory"
        );
        assert!(app.synced.uncertain_submission);
        app.complete_synced_refresh(&expected, old, Err("old refresh error".into()), cx);
        assert!(app.synced.error.is_none());
        app.complete_synced_refresh(&expected, app.auth_generation, Ok((vec![], Ok(vec![]))), cx);
        assert!(!app.synced.loading && app.synced.uncertain_submission);
        assert!(app.synced.sessions.is_empty());
    });
    draw(cx);
}

#[gpui::test]
fn same_account_aba_transfer_cannot_clear_new_login_draft_or_install_old_command(
    cx: &mut TestAppContext,
) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let expected = account();
        app.adopt_account(expected.clone(), cx);
        let old = app.auth_generation;
        app.sign_out(cx);
        app.adopt_account(expected.clone(), cx);
        app.synced = State::fixture();
        app.synced.submitting = true;
        app.synced.submitted_draft =
            Some(("local-work".into(), "new login continuation draft".into()));
        app.transfer_input.update(cx, |input, cx| {
            input.set_text("new login continuation draft", cx)
        });
        app.complete_synced_transfer(&expected, old, Ok(command()), cx);
        assert_eq!(
            app.transfer_input.read(cx).text(),
            "new login continuation draft",
            "old transfer erased new login draft"
        );
        assert!(app.synced.submitting);
        assert!(
            !app.synced
                .commands
                .iter()
                .any(|c| c.command_id == "same-poll")
        );
        let (_, feedback) = haptics::capture(|| {
            app.complete_synced_transfer(&expected, old, Err("old transfer failure".into()), cx);
        });
        assert!(feedback.is_empty());
        assert!(!app.synced.uncertain_submission && app.synced.error.is_none());
        app.complete_synced_transfer(&expected, app.auth_generation, Ok(command()), cx);
        assert!(!app.synced.submitting);
        assert!(app.transfer_input.read(cx).text().is_empty());
        assert!(
            app.synced
                .commands
                .iter()
                .any(|c| c.command_id == "same-poll")
        );
    });
    draw(cx);
}

#[gpui::test]
fn continuation_restores_only_its_computer_at_handoff_not_receipt(cx: &mut TestAppContext) {
    use jcode_mobile_core::startup_sessions::ReviewSession;

    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let expected = account();
        app.adopt_account(expected.clone(), cx);
        app.synced = State::fixture();
        let source = app.synced.sessions[0].clone();
        let id = MobileApp::computer_review_id(&source);
        let cloud = ReviewSession::Cloud(source.session_id.clone());
        let other = ReviewSession::Computer {
            host: Some("other".into()),
            id: source.session_id.clone(),
        };
        let cloud_tab = app.active_tab;
        app.session.session_id = Some(source.session_id.clone());
        app.composer
            .update(cx, |input, cx| input.set_text("same", cx));
        app.open_local_chat(source.clone(), None, cx);
        let tab = app.active_tab;
        assert_ne!(tab, cloud_tab);
        for key in [&id, &cloud, &other] {
            app.synced.layout.history.set_backlog(key.clone(), true);
        }
        for park in [false, true] {
            app.focus_tab(tab, cx);
            app.composer
                .update(cx, |input, cx| input.set_text("same", cx));
            app.synced.submitted_chat = Some((tab, source.host.clone()));
            app.record_cloud_transfer(&source, "same");
            assert!(!app.synced.layout.history.in_backlog(&id));
            app.composer
                .update(cx, |input, cx| input.set_text("edited", cx));
            if park {
                app.focus_tab(cloud_tab, cx);
            }
            app.synced.layout.history.set_backlog(id.clone(), true);
            app.complete_synced_transfer(&expected, app.auth_generation, Ok(command()), cx);
            assert_eq!(
                app.composer.read(cx).text(),
                if park { "same" } else { "edited" }
            );
            for key in [&id, &cloud, &other] {
                assert!(app.synced.layout.history.in_backlog(key));
            }
        }
        // Starting a separate fork does not send to the original session.
        app.synced.fork_editor = Some(app.transfer_input.entity_id());
        app.record_cloud_transfer(&source, "first prompt in new chat");
        assert!(app.synced.layout.history.in_backlog(&id));
        app.complete_synced_transfer(&expected, app.auth_generation, Ok(command()), cx);
        // A drawer continuation still identifies a parked source exactly.
        app.record_cloud_transfer(&source, "same");
        assert!(!app.synced.layout.history.in_backlog(&id));
        assert!(app.synced.layout.history.in_backlog(&cloud));
        assert!(app.synced.layout.history.in_backlog(&other));
        app.complete_synced_transfer(&expected, app.auth_generation, Ok(command()), cx);
        assert_eq!(app.composer.read(cx).text(), "same");
    });
}

#[gpui::test]
fn transfer_response_preserves_edited_or_other_session_drafts(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let expected = account();
        app.adopt_account(expected.clone(), cx);
        for (selected, draft) in [
            ("local-work", "edited draft"),
            ("other-local", "original draft"),
        ] {
            app.synced = State::fixture();
            app.synced.submitting = true;
            app.synced.selected = Some(selected.into());
            app.synced.submitted_draft = Some(("local-work".into(), "original draft".into()));
            app.transfer_input
                .update(cx, |input, cx| input.set_text(draft, cx));
            app.complete_synced_transfer(&expected, app.auth_generation, Ok(command()), cx);
            assert_eq!(app.transfer_input.read(cx).text(), draft);
            assert!(!app.synced.submitting);
        }
    });
}

#[gpui::test]
fn transfer_poll_rejects_unrelated_response_and_never_hijacks_another_tab(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let expected = account();
        app.adopt_account(expected.clone(), cx);
        for mismatch in ["id", "kind", "source"] {
            app.synced = State::fixture();
            app.synced.polling = Some("same-poll".into());
            let mut response = command();
            match mismatch {
                "id" => response.command_id = "wrong-id".into(),
                "kind" => response.kind = "message".into(),
                _ => response.session_id = Some("other-source".into()),
            }
            assert!(app.complete_transfer_poll(
                &expected,
                app.auth_generation,
                "same-poll",
                "local-work",
                Ok(response),
                cx
            ));
            assert!(app.synced.polling.is_none());
            assert!(app.synced.error.is_some());
            assert!(
                !app.synced
                    .commands
                    .iter()
                    .any(|c| c.command_id == "same-poll" || c.command_id == "wrong-id")
            );
        }
        app.synced = State::fixture();
        app.synced.polling = Some("same-poll".into());
        app.drawer_open = true;
        app.session.session_id = Some("unrelated-cloud-tab".into());
        let tab = app.active_tab;
        assert!(app.complete_transfer_poll(
            &expected,
            app.auth_generation,
            "same-poll",
            "local-work",
            Ok(command()),
            cx
        ));
        assert_eq!(app.active_tab, tab);
        assert_eq!(
            app.session.session_id.as_deref(),
            Some("unrelated-cloud-tab")
        );
    });
}

#[gpui::test]
fn same_account_aba_poll_cannot_finish_or_navigate_replacement_login(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let expected = account();
        app.adopt_account(expected.clone(), cx);
        let old = app.auth_generation;
        app.sign_out(cx);
        app.adopt_account(expected.clone(), cx);
        app.synced = State::fixture();
        // Reusing the very same command id must not revive the previous loop.
        app.synced.polling = Some("same-poll".into());
        app.drawer_open = true;
        let tab = app.active_tab;
        let (_, feedback) = haptics::capture(|| {
            assert!(app.complete_transfer_poll(
                &expected,
                old,
                "same-poll",
                "local-work",
                Ok(command()),
                cx
            ));
        });
        assert_eq!(
            app.active_tab, tab,
            "old poll navigated to previous login's destination"
        );
        assert_eq!(app.synced.polling.as_deref(), Some("same-poll"));
        assert_eq!(app.synced.selected.as_deref(), Some("local-work"));
        assert!(feedback.is_empty());
        assert!(app.complete_transfer_poll(
            &expected,
            old,
            "same-poll",
            "local-work",
            Err(mobile_sync::ReadFailure::Timeout),
            cx
        ));
        assert!(app.synced.error.is_none());
        assert!(app.synced.transfer_outage.is_none());
        app.drawer_open = false;
        assert!(app.complete_transfer_poll(
            &expected,
            app.auth_generation,
            "retired-poll",
            "local-work",
            Ok(command()),
            cx
        ));
        assert_eq!(app.synced.polling.as_deref(), Some("same-poll"));
        assert!(app.complete_transfer_poll(
            &expected,
            app.auth_generation,
            "same-poll",
            "local-work",
            Ok(command()),
            cx
        ));
        assert!(app.synced.polling.is_none());
        assert!(
            app.synced
                .commands
                .iter()
                .any(|c| c.command_id == "same-poll")
        );
    });
    draw(cx);
}
