//! Show network problems where progress would otherwise be the only feedback.
//! Device reachability, attachment, and a slow read mean different things.
use super::*;
use jcode_mobile_core::session::LinkHealth;

pub(super) use jcode_mobile_core::connection::SLOW_AFTER;

#[cfg(test)]
#[path = "connection_feedback_tests.rs"]
mod tests;

/// The ink spinner repaints itself, not its parent. Schedule one wakeup even
/// with Reduce Motion. Leaving the wait or changing its key drops the timer.
pub(super) fn slow_wait(
    key: impl Into<gpui::ElementId>,
    window: &mut Window,
    cx: &mut Context<MobileApp>,
) -> bool {
    let now = cx.background_executor().now();
    let clock = window.use_keyed_state(key, cx, |_, cx| {
        let tick = cx.spawn(async move |clock, cx| {
            cx.background_executor().timer(SLOW_AFTER).await;
            let _ = clock.update(cx, |_, cx| cx.notify());
        });
        (now, tick)
    });
    now.saturating_duration_since(clock.read(cx).0) >= SLOW_AFTER
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Notice {
    Connecting,
    Offline,
    Slow,
    Retrying,
    SyncRetrying,
    Disconnected,
    Interrupted,
    History,
}

/// Empty chats have room for a retry panel. When reading, share the fixed
/// composer row instead of changing the transcript viewport.
#[derive(Clone, Copy)]
pub(super) enum Placement {
    Opening,
    Panel(Notice),
    Docked(Notice),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OpenSpace {
    Full,
    Compact,
    // The photo tray and keyboard leave less than one retry hit target.
    ComposerOnly,
}

impl Notice {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Connecting => "Connecting…",
            Self::Offline => "You're offline",
            Self::Slow => "Connection may be slow",
            Self::Retrying => "Disconnected · Retrying",
            Self::SyncRetrying => "Sync paused · Retrying",
            Self::Disconnected => "Disconnected",
            Self::Interrupted => "Connection interrupted",
            Self::History => "Can't load messages",
        }
    }

    fn compact_title(self) -> &'static str {
        match self {
            Self::Connecting => self.title(),
            Self::Offline => "Offline",
            Self::Slow => "Slow network?",
            Self::Retrying => "Reconnecting",
            Self::SyncRetrying => "Retrying sync",
            Self::Disconnected => "Disconnected",
            Self::Interrupted => "Link dropped",
            Self::History => "Load failed",
        }
    }

    fn detail(self) -> &'static str {
        match self {
            Self::Connecting => "You can keep typing.",
            Self::Offline => "Check Wi-Fi or mobile data.",
            Self::Slow => "Jcode is taking longer than usual. Check Wi-Fi or mobile data.",
            Self::Retrying => "Can't reach Jcode. Check Wi-Fi or mobile data.",
            Self::SyncRetrying => "Checking for new messages. Your draft stays here.",
            Self::Disconnected | Self::History => "Check your connection and try again.",
            Self::Interrupted => "Checking for your reply without resending.",
        }
    }

    pub(super) fn color(self, t: &Theme) -> Hsla {
        match self {
            Self::Connecting => t.text_secondary,
            Self::Slow => t.warning,
            _ => t.error,
        }
    }

    /// A persistent notice cannot float over the first message like a brief
    /// review cue. Share its glass face but fit the existing folder/Git row.
    /// Keep the full message for screen readers even on compact phones.
    pub(super) fn render_pill(self, room: f32, preview: bool, t: &Theme) -> (f32, AnyElement) {
        let cell = f32::from(crate::system::fs(11.)) * 0.6;
        let width = |s: &str| (cell * s.chars().count() as f32).ceil() + 24.;
        let text = if width(self.title()) <= room {
            self.title()
        } else {
            self.compact_title()
        };
        let width = width(text).min(room.max(0.));
        let pill = MobileApp::glass_pill(t)
            .id("connection-status")
            .when(!preview, |d| d.debug_selector(|| "connection-status".into())
                .role(gpui::Role::Status)
                .aria_label(format!("{}. {}", self.title(), self.detail())))
            .w(px(width)).min_h_0().h(px(git_info::summary_height())).max_h_full().py_0()
            .flex_none().justify_center()
            .child(div().min_w_0().truncate().text_color(self.color(t))
                .when(!preview, |d| d.debug_selector(|| "composer-connection-status".into()))
                .child(text));
        (width, pill.into_any_element())
    }
}

impl MobileApp {
    /// Sample existing evidence only. A swipe preview can use this without
    /// attaching a session, starting a clock or announcing a second status.
    pub(super) fn link_notice(&self, tab: u64, session: &SessionState) -> Option<Notice> {
        if self.network_unavailable {
            return Some(Notice::Offline);
        }
        match session.phase {
            ConnectionPhase::Reconnecting { .. } => Some(Notice::Retrying),
            ConnectionPhase::Disconnected if self.computer_session(tab).is_some() => Some(Notice::SyncRetrying),
            ConnectionPhase::Disconnected => Some(Notice::Disconnected),
            ConnectionPhase::Connecting | ConnectionPhase::Provisioning { .. } => Some(Notice::Connecting),
            // Keep a sign-in, entitlement or other specific error actionable.
            ConnectionPhase::Sleeping | ConnectionPhase::Failed { .. } => None,
            ConnectionPhase::Connected if self.hosted_refresh_failed(tab) => Some(Notice::SyncRetrying),
            ConnectionPhase::Connected => match session.link_health {
                LinkHealth::Interrupted => Some(Notice::Interrupted),
                LinkHealth::Slow => Some(Notice::Slow),
                LinkHealth::Healthy => session.history_unavailable.then_some(Notice::History),
            },
        }
    }

    /// Never infer a network failure from how long a model or a tool runs.
    /// A timeout here is only a hint. Only the phone can report no path.
    pub(super) fn connection_problem(
        &self,
        opening: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Notice> {
        match self.link_notice(self.active_tab, &self.session) {
            Some(Notice::Connecting) => {}
            None if opening && self.session.phase == ConnectionPhase::Connected => {}
            issue => return issue,
        }
        // Stay on the same clock across progress messages, attach and history.
        let (auth, tab, epoch) = self.read_owner();
        let key = SharedString::from(format!("opening-{auth}-{tab}-{epoch}"));
        slow_wait(key, window, cx).then_some(Notice::Slow)
    }

    fn read_owner(&self) -> (u64, u64, u64) {
        let epoch = self
            .local_poll_generation()
            .unwrap_or(self.session.connection_epoch);
        (self.auth_generation, self.active_tab, epoch)
    }

    fn may_retry_read(&self, problem: Notice) -> bool {
        // A receipt or even an empty successful read can arrive between
        // layout and touch-up. Don't reconnect a now-healthy session.
        let current = match (&self.session.phase, problem) {
            (ConnectionPhase::Connecting | ConnectionPhase::Provisioning { .. }, Notice::Slow) => true,
            (ConnectionPhase::Connected, Notice::Slow) => {
                self.session.link_health == LinkHealth::Slow
                    || (self.open_resumes && self.open_started.is_some())
            }
            (ConnectionPhase::Connected, Notice::History) => self.session.history_unavailable,
            (ConnectionPhase::Disconnected, Notice::Disconnected) => !self.is_local_chat(),
            _ => false,
        };
        // Reattach a known session only. A slow create, fork or delivery is
        // ambiguous. Don't replace the pump while it owns voice or media.
        current && !self.network_unavailable
            && self
                .session
                .session_id
                .as_deref()
                .is_some_and(|id| !id.is_empty())
            && self.session.transcript.is_empty()
            && self.session.error_banner.is_none()
            && self.session.computer_draft.is_none()
            // A relay receipt can safely be polled again. Replacing a hosted
            // preflight or POST would instead discard its owner.
            && !(self.hosted_computer(self.active_tab) && self.pending_computer_delivery(self.active_tab))
            && !self.session.is_processing
            && !self.session.recall_in_flight()
            && !self.attaching_media()
            && !self.voice.starting
            && self.voice.recording.is_none()
            && !self.voice.busy
            && !self.voice.sending()
            && self.auto_send.is_none()
            && self.waking_draft.is_none()
    }

    /// Budget the six-line keyboard editor before adding a 120pt illustration
    /// or up to six lines of explanation and a 44pt action. Keep normal-size
    /// phones on the full presentation whenever there is room.
    pub(super) fn open_space(&self, window: &Window) -> OpenSpace {
        let line = f32::from(crate::system::fs(20.));
        let tray = if self.attach.pending.is_empty() { 0. } else { 64. };
        let room = self.chat_height(window) - tray - composer_context::line_height();
        // The short editor can give up the folder row but not the pending
        // attachment, input line or route. Show retry once the IME closes.
        let actions = if self.attach.menu { 44. } else { 0. };
        if self.keyboard_up && room < (line + 20.).max(44.) + actions + 4. + 44. {
            return OpenSpace::ComposerOnly;
        }
        let editor = (line * if self.keyboard_up { 6. } else { 1. } + 20.).max(44.)
            + git_info::summary_height() + 8.;
        let panel = (line * 6. + 54.).max(170.);
        if self.attach.menu || room < editor + panel + if tray > 0. { line } else { 0. } {
            OpenSpace::Compact
        } else {
            OpenSpace::Full
        }
    }

    pub(super) fn connection_panel(&self, problem: Notice, compact: bool, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let retry = self.may_retry_read(problem);
        let owner = self.read_owner();
        // With the keyboard up a 320pt phone can have just 44pt between
        // tabs and editor. Keep the full explanation in the status label.
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .px(px(if compact { 12. } else { 18. }))
            .flex()
            .when(!compact, |d| d.flex_col())
            .justify_center()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .when(compact, |d| d.min_w_0().flex_1())
                    .when(!compact, |d| d.w_full())
                    .text_center()
                    .id("connection-status")
                    .debug_selector(|| "connection-status".into())
                    .role(gpui::Role::Status)
                    .aria_label(format!("{}. {}", problem.title(), problem.detail()))
                    .when(compact, |d| {
                        d.child(label(problem.compact_title(), problem.color(t), 12.).truncate())
                    })
                    .when(!compact, |d| {
                        d.child(label(problem.title(), problem.color(t), 14.).whitespace_normal())
                            .child(label(problem.detail(), t.text_secondary, 12.).mt(px(6.)).whitespace_normal())
                    }),
            )
            .when(retry, |d| {
                let session = self.session.session_id.clone();
                d.child(
                    outline_button("retry-connection", if compact { "Retry" } else { "Try again" }, true, t)
                        .max_w(px(if compact { 96. } else { 180. }))
                        .flex_none()
                        .a11y_button("Try opening this session again")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if owner == this.read_owner() && session == this.session.session_id
                                && this.may_retry_read(problem)
                            {
                                this.reconnect(cx);
                            }
                        })),
                )
            })
            .into_any_element()
    }
}
