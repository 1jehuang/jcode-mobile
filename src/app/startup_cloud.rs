//! Startup tabs from the live account VM's list. SDK SessionInfo has no
//! device-of-origin field: a phone-created cloud session is a normal VM session.
use super::{MobileApp, sidebar};
use gpui::Context;
use jcode_mobile_core::{SessionState, jcode_sdk::SessionInfo};

use jcode_mobile_core::startup_sessions::recent;

impl MobileApp {
    pub(super) fn seed_startup_cloud(&mut self, sessions: &[SessionInfo], cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.startup_cloud_seeded, true) {
            return;
        }
        for s in recent(sessions, sidebar::now_ms()) {
            let mut state = SessionState::default();
            state.session_id = Some(s.session_id.clone());
            state.session_title = Some(sidebar::session_title(s));
            state.stored_transcript_bytes = s.transcript_bytes.unwrap_or_default();
            state.working_dir = s.working_dir.clone();
            self.seed_startup_tab(state, cx);
        }
    }
}
