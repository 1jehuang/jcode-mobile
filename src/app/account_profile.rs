//! Background profile hydration for saved accounts. Names are display metadata,
//! never account identity, and refreshing them must not restart a conversation.
use super::*;

/// This is the Jcode sign-in, independent of any provider or computer login.
pub(super) fn login_label(account: &Account) -> String {
    let identity = [&account.email, &account.name, &account.given_name]
        .into_iter().find_map(|value| session_facts::clean(value.as_deref()));
    match identity {
        Some(name) => format!("Jcode account · {name}"),
        None => "Signed in to Jcode".into(),
    }
}

pub(super) fn same_account(current: Option<&Account>, expected: &Account) -> bool {
    current.is_some_and(|a| a.api_key == expected.api_key && a.api_base == expected.api_base)
}

impl MobileApp {
    /// Account transitions cannot retain a previous workspace, even when a
    /// completed sign-in replaces an account without visiting the sign-out UI.
    /// Device preferences and the APNs device token are intentionally retained.
    pub(super) fn discard_account_workspace(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "android")]
        crate::notify::keep_alive(false);
        self.auto_send = None;
        self.waking_draft = None;
        self.blur_on_render = true;
        self.focus_code = false;
        self.tab_hold = None;
        self.hold_fired = false;
        self.tab_menu = None;
        self.model_picker = false;
        self.dir_picker = false;
        self.drawer_open = false;
        self.drawer_t = 0.;
        self.drawer_drag = 0.;
        self.drawer_drag_last = None;
        self.drawer_finger = false;
        self.drawer_tab_swipe = None;
        self.queue_swipe = None;
        self.drawer_pull = None;
        self.drawer_pull_last = None;
        self.pan_origin = None;
        self.drawer_scroll = Default::default();
        self.feel = Default::default();
        self.swipe = Default::default();
        self.map = Default::default();
        self.expanded_notices.clear();
        self.recent_dirs_asked = None;
        self.delete_step = 0;
        self.settings_section = None;
        self.delete_error = None;
        self.drawer_search
            .update(cx, |input, cx| input.set_text("", cx));
        self.dir_input
            .update(cx, |input, cx| input.set_text("", cx));
        self.git_info = Default::default();
        self.cloud_machine = Default::default();
        self.github = Default::default();
        self.cancel_voice(cx);
        #[cfg(any(target_os = "ios", all(test, target_os = "linux")))]
        {
            self.voice.last_mic = None;
        }
        self.clear_attachments();
        if let Some(connection) = self.connection.take() {
            connection.stop();
        }
        for tab in self.parked.drain(..) {
            if let Some(connection) = tab.connection {
                connection.stop();
            }
        }
        self.tab_order = vec![self.active_tab];
        self.tab_motion = Default::default();
        self.startup_cloud_seeded = false;
        self.composer.update(cx, |input, cx| {
            input.restore_draft(InputDraft::default(), cx)
        });
        self.synced = Default::default();
        self.transfer_input
            .update(cx, |input, cx| input.set_text("", cx));
        self.apple_link = None;
        self.session = Default::default();
        self.account_profile_requested = false;
    }

    pub(super) fn ensure_account_profile(&mut self, cx: &mut Context<Self>) {
        if self.offline || self.account_profile_requested {
            return;
        }
        let Some(account) = self.account.clone() else {
            return;
        };
        self.account_profile_requested = true;
        let generation = self.auth_generation;
        let expected = account.clone();
        let task = cx.background_spawn(async move { cloud::refresh_account_profile(&account) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if let Ok(profile) = result {
                    this.complete_account_profile(&expected, generation, profile, cx);
                }
                // Missing profile support or an offline control plane must never
                // interrupt sign-in or an already connected session.
            })
            .ok();
        })
        .detach();
    }

    fn complete_account_profile(
        &mut self,
        expected: &Account,
        generation: u64,
        profile: Account,
        cx: &mut Context<Self>,
    ) {
        if generation != self.auth_generation || !same_account(self.account.as_ref(), expected) {
            return;
        }
        let Some(current) = self.account.as_mut() else {
            return;
        };
        if current.given_name == profile.given_name && current.name == profile.name {
            return;
        }
        // Do not overwrite credentials or email if a concurrent account-link
        // operation changed them while the profile request was in flight.
        current.given_name = profile.given_name;
        current.name = profile.name;
        if !self.offline {
            let _ = self.store.save(current);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_uses_the_current_profile_without_exposing_credentials() {
        let mut account = super::super::account_coverage::account();
        account.email = Some(" alex@example.test ".into());
        account.name = Some("Alex Parker".into());
        account.given_name = Some("Alex".into());
        assert_eq!(login_label(&account), "Jcode account · alex@example.test");
        account.email = None;
        assert_eq!(login_label(&account), "Jcode account · Alex Parker");
        account.name = Some("invalid\nname".into());
        assert_eq!(login_label(&account), "Jcode account · Alex");
        account.given_name = None;
        assert_eq!(login_label(&account), "Signed in to Jcode");
    }

    #[gpui::test]
    fn profile_hydration_updates_names_without_changing_session_or_email(
        cx: &mut gpui::TestAppContext,
    ) {
        let (view, cx) = super::super::navigation_coverage::mount(cx);
        view.update(cx, |app, cx| {
            let expected = app.account.clone().unwrap();
            let mut profile = expected.clone();
            profile.given_name = Some("Jeremy".into());
            profile.name = Some("Jeremy Huang".into());
            app.session.session_id = Some("keep-this-conversation".into());
            app.account.as_mut().unwrap().email = Some("linked@example.test".into());
            let (_, feedback) = crate::haptics::capture(|| {
                app.complete_account_profile(&expected, app.auth_generation, profile, cx);
            });
            assert!(feedback.is_empty());
            let account = app.account.as_ref().unwrap();
            assert_eq!(account.given_name.as_deref(), Some("Jeremy"));
            assert_eq!(account.email.as_deref(), Some("linked@example.test"));
            assert_eq!(
                app.session.session_id.as_deref(),
                Some("keep-this-conversation")
            );
            assert!(same_account(app.account.as_ref(), &expected));
        });
    }

    #[gpui::test]
    fn stale_profile_and_offline_fetch_cannot_affect_another_login(cx: &mut gpui::TestAppContext) {
        let (view, cx) = super::super::navigation_coverage::mount(cx);
        view.update(cx, |app, cx| {
            app.ensure_account_profile(cx);
            assert!(
                !app.account_profile_requested,
                "offline fixtures must never fetch"
            );
            let expected = app.account.clone().unwrap();
            let mut profile = expected.clone();
            profile.given_name = Some("Wrong user".into());
            app.complete_account_profile(
                &expected,
                app.auth_generation.wrapping_add(1),
                profile.clone(),
                cx,
            );
            assert!(app.account.as_ref().unwrap().given_name.is_none());
            app.account.as_mut().unwrap().api_key = "different-login".into();
            app.complete_account_profile(&expected, app.auth_generation, profile.clone(), cx);
            assert!(app.account.as_ref().unwrap().given_name.is_none());
            app.account = None;
            app.complete_account_profile(&expected, app.auth_generation, profile, cx);
            assert!(app.account.is_none());
        });
    }
}
