//! Honor saved launch choices until the user explicitly retires them.

use super::a11y::A11yExt as _;
use gpui::{AnyElement, Context, div, prelude::*, px};
use jcode_mobile_core::PrefsStore;

use super::MobileApp;
use crate::theme::Theme;

impl MobileApp {
    /// Working directory for a connection. An explicit choice wins. Resumed and
    /// forked sessions keep their own directory. Otherwise a brand-new session
    /// starts in the user's default, or the server default when unset.
    pub(super) fn new_session_dir(&self, resume: Option<&str>, explicit: Option<String>, fork_from: Option<&str>) -> Option<String> {
        if explicit.is_some() {
            return explicit;
        }
        if resume.is_some() || fork_from.is_some() || self.session.requested_home {
            return None;
        }
        self.prefs.default_dir.clone()
    }

    fn reset_saved_defaults(&mut self, store: Option<&PrefsStore>) -> std::io::Result<()> {
        let mut next = self.prefs.clone();
        next.set_default_dir(None);
        next.mobile_tab_only = false;
        if let Some(store) = store {
            store.save(&next)?;
        }
        self.prefs = next;
        Ok(())
    }

    pub(super) fn saved_defaults(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let folder = self.prefs.default_dir.clone();
        if folder.is_none() && !self.prefs.mobile_tab_only {
            return None;
        }
        let mut block = div().flex().flex_col().min_w_0().gap(px(6.));
        if let Some(path) = folder {
            let title = if self.prefs.default_dir_execution {
                "New sessions on demand"
            } else {
                "New sessions on original cloud machine"
            };
            block = block
                .child(super::label(title, t.text_secondary, 12.))
                .child(super::label(path, t.text_strong, 13.).max_w_full().truncate());
        }
        if self.prefs.mobile_tab_only {
            block = block.child(super::label("Opening tab: Last on phone", t.text_secondary, 12.));
        }
        Some(block.child(
            super::outline_button("settings-use-defaults", "Use defaults", true, t)
                .a11y_button("Use defaults")
                .on_click(cx.listener(|this, _, _, cx| {
                    let store = (!this.offline).then(PrefsStore::default_location);
                    if this.reset_saved_defaults(store.as_ref()).is_err() {
                        this.toast("Could not save defaults. Try again.");
                    } else {
                        crate::haptics::play(crate::haptics::Haptic::Selection);
                    }
                    cx.notify();
                })),
        ).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::account_coverage::mount;
    use gpui::TestAppContext;
    use jcode_mobile_core::Prefs;

    #[gpui::test]
    fn new_sessions_use_default_but_explicit_resume_and_fork_do_not(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, _| {
            assert_eq!(app.new_session_dir(None, None, None), None);
            app.prefs.set_default_dir(Some("  /repo/ "));
            assert_eq!(app.new_session_dir(None, None, None).as_deref(), Some("/repo"));
            assert_eq!(app.new_session_dir(None, Some("/other".into()), None).as_deref(), Some("/other"));
            assert_eq!(app.new_session_dir(Some("session_x"), None, None), None);
            assert_eq!(app.new_session_dir(None, None, Some("session_x")), None);
            app.session.requested_home = true;
            assert_eq!(app.new_session_dir(None, None, None), None);
        });
    }

    #[gpui::test]
    fn legacy_folder_or_phone_only_survives_settings_until_reset(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            let t = Theme::get(cx);
            assert!(app.saved_defaults(&t, cx).is_none());
            for json in [r#"{"default_dir":"/repo"}"#, r#"{"mobile_tab_only":true}"#] {
                let saved: Prefs = serde_json::from_str(json).unwrap();
                app.prefs = saved.clone();
                assert!(app.saved_defaults(&t, cx).is_some());
                assert_eq!(app.prefs, saved);
                assert!(!app.prefs.default_dir_execution);
                let bad_store = PrefsStore::new("invalid\0path/prefs.json".into());
                assert!(app.reset_saved_defaults(Some(&bad_store)).is_err());
                assert_eq!(app.prefs, saved);
                app.reset_saved_defaults(None).unwrap();
                assert!(app.saved_defaults(&t, cx).is_none());
                assert_eq!(app.new_session_dir(None, None, None), None);
            }
        });
    }
}
