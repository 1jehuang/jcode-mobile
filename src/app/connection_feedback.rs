//! Show network problems where progress would otherwise be the only feedback.
//! Device reachability, attachment, and a slow read mean different things.
use super::*;
use jcode_mobile_core::{mobile_sync::ReadFailure, session::LinkHealth};
use std::time::SystemTime;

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

/// Only verified failures start an outage. Repeated failed polls don't
/// restart the clock, and a change of cause gets its own observation time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ReadOutage {
    pub failure: ReadFailure,
    pub since: SystemTime,
}

impl ReadOutage {
    pub(super) fn record(slot: &mut Option<Self>, failure: ReadFailure) -> bool {
        if slot.is_some_and(|last| last.failure == failure) {
            return false;
        }
        *slot = Some(Self { failure, since: SystemTime::now() });
        true
    }

    pub(super) fn receipt_notice(self) -> Notice {
        Notice::new(Kind::Receipt(self.failure), Some(self.since))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Connecting,
    Phone,
    Slow,
    Retrying(u32),
    Relay(ReadFailure),
    DeliveryPending,
    Receipt(ReadFailure),
    Hosted,
    Computer,
    Disconnected,
    Interrupted,
    History,
    Paused,
}

/// A presentation of existing evidence, not another source of connectivity.
/// A notice can be rendered by the drawer, a parked tab or an active chat.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Notice {
    pub kind: Kind,
    pub since: Option<SystemTime>,
}

fn display_now() -> SystemTime {
    SystemTime::now()
}

/// Empty chats have room for a retry panel. When reading, share the fixed
/// composer row instead of changing the transcript viewport.
#[derive(Clone, Copy)]
pub(super) enum Placement {
    Opening,
    Panel(Notice),
    Docked(Notice),
}

/// A tap explains the *current* status. No refresh, send or focus change.
pub(super) struct Advice {
    owner: (u64, u64, u64),
    issue: Notice,
    _dismiss: gpui::Task<()>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OpenSpace {
    Full,
    Compact,
    // The photo tray and keyboard leave less than one retry hit target.
    ComposerOnly,
}

impl From<ReadOutage> for Notice {
    fn from(outage: ReadOutage) -> Self {
        Self::new(Kind::Relay(outage.failure), Some(outage.since))
    }
}

impl Notice {
    pub(super) fn new(kind: Kind, since: Option<SystemTime>) -> Self {
        Self { kind, since }
    }

    // Name only the failing hop. A timeout or stale session heartbeat
    // doesn't imply that either physical device is offline.
    fn words(self) -> (&'static str, &'static str, &'static str) {
        use Kind::*;
        use ReadFailure as Read;
        match self.kind {
            Connecting => ("Connecting…", "Connecting…", "You can keep typing."),
            Phone => ("Phone offline", "Phone offline", "Check Wi-Fi or mobile data. Your draft stays here."),
            Slow => ("Updates delayed", "Slow updates", "Updates are slow. You can keep typing."),
            Retrying(_) => ("Reconnecting to Cloud", "Cloud retry", "Cloud is reconnecting. You can keep typing."),
            Relay(Read::Unreachable) => ("Sync relay unreachable", "No relay link", "Retrying sync. No messages will be resent."),
            Relay(Read::Timeout) => ("Sync timed out", "Sync timeout", "Sync will retry. You can keep typing."),
            Relay(Read::Unauthorized) => ("Sync needs sign-in", "Sync sign-in", "Sign in again to refresh synced chats."),
            Relay(Read::Forbidden) => ("Sync access denied", "Sync denied", "Check which account has access to this chat."),
            Relay(Read::Missing) => ("Synced chat not found", "Chat missing", "Check that this chat is still synced on your computer."),
            Relay(Read::Unsupported) => ("Sync not supported", "No sync API", "Use a server that supports mobile sync."),
            Relay(Read::RateLimited) => ("Sync rate limited", "Sync limited", "The sync service is limiting requests. Please wait."),
            Relay(Read::Server) => ("Sync service error", "Relay error", "Jcode sync returned an error. Retrying automatically."),
            Relay(Read::Invalid) => ("Invalid sync response", "Bad sync data", "Check your computer for the latest messages."),
            DeliveryPending => ("Delivery pending", "Delivery pending", "Waiting for confirmation. Don’t resend yet."),
            Receipt(failure) => {
                let (full, compact) = match failure {
                    Read::Unreachable => ("Receipt relay unreachable", "No receipt link"),
                    Read::Timeout => ("Receipt check timed out", "Receipt timeout"),
                    Read::Unauthorized => ("Sign in for receipts", "Receipt login"),
                    Read::Forbidden => ("Receipt access denied", "Receipt denied"),
                    Read::Missing => ("Receipt not found", "No receipt"),
                    Read::Unsupported => ("Receipts unsupported", "No receipt API"),
                    Read::RateLimited => ("Receipt checks limited", "Receipts limited"),
                    Read::Server => ("Receipt service error", "Receipt error"),
                    Read::Invalid => ("Invalid sync receipt", "Bad receipt"),
                };
                let detail = match failure {
                    Read::Unauthorized => "Sign in again to check delivery. Don’t resend yet.",
                    Read::Forbidden => "Check which account can see this chat. Don’t resend yet.",
                    Read::Missing | Read::Unsupported | Read::Invalid => "Check the chat on your computer before sending again.",
                    _ => "Still checking delivery. Don’t resend yet.",
                };
                (full, compact, detail)
            }
            Hosted => ("Serverless sync failed", "Hosted sync failed", "Wait for the serverless chat to refresh."),
            Computer => ("Computer chat inactive", "PC chat inactive", "Reopen this chat in Jcode on your computer."),
            Disconnected => ("Cloud disconnected", "No Cloud link", "Pull down to reconnect to Jcode Cloud."),
            Interrupted => ("Cloud stream interrupted", "Stream lost", "Checking for your reply without resending."),
            History => ("Cloud history unavailable", "History error", "Pull down to reload your Cloud messages."),
            Paused => ("Workspace paused", "Cloud paused", "Send a message to resume the workspace."),
        }
    }

    fn detail(self) -> &'static str {
        self.words().2
    }

    // With the keyboard up there may be no transcript space at all. Use
    // only the existing pill for the hint, never cover a caption or photo.
    fn short_advice(self) -> &'static str {
        use Kind::*;
        use ReadFailure as Read;
        match self.kind {
            Connecting | Slow | Retrying(_) => "Keep typing",
            Phone => "Check Wi-Fi or data",
            Relay(Read::Unauthorized) | Receipt(Read::Unauthorized) => "Sign in again",
            Relay(Read::Forbidden) | Receipt(Read::Forbidden) => "Check account",
            Relay(Read::Missing | Read::Invalid) => "Check on computer",
            Relay(Read::Unsupported) => "Check sync support",
            Relay(Read::RateLimited) => "Wait to refresh",
            Relay(_) => "Retrying sync",
            DeliveryPending | Receipt(_) => "Don’t resend yet",
            Hosted => "Wait for refresh",
            Computer => "Reopen chat on PC",
            Disconnected => "Pull to reconnect",
            Interrupted => "Wait for reply",
            History => "Pull to refresh",
            Paused => "Send to resume",
        }
    }

    fn age(self, now: SystemTime) -> Option<sidebar::Elapsed> {
        let millis = |t: SystemTime| t.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
        Some(sidebar::elapsed(millis(self.since?), millis(now)))
    }

    /// A single wakeup at the next displayed unit, not a repeating poll or
    /// animation. GPUI drops the keyed state when the notice leaves the view.
    pub(super) fn schedule(self, surface: &'static str, window: &mut Window, cx: &mut Context<MobileApp>) {
        if self.since.is_none() || !crate::ink_border::window_visible(window) {
            return;
        }
        let now = display_now();
        let Some(age) = self.age(now) else { return };
        let next = age.next_ms;
        let deadline = SystemTime::UNIX_EPOCH + Duration::from_millis(next);
        let delay = deadline.duration_since(now).unwrap_or_default();
        window.use_keyed_state((surface, next), cx, |_, cx| {
            cx.spawn(async move |clock, cx| {
                cx.background_executor().timer(delay).await;
                let _ = clock.update(cx, |_, cx| cx.notify());
            })
        });
    }

    fn title_at(self, now: SystemTime, cells: usize) -> String {
        let (long, short, _) = self.words();
        let age = self.age(now).map(|age| age.short());
        let suffix = age.as_ref().map_or_else(String::new, |age| format!(" · {age}"));
        let name = match self.kind {
            Kind::Retrying(n) if n > 0 => format!("{long} ({n})"),
            _ => long.to_owned(),
        };
        for title in [&name[..], long, short] {
            if title.chars().count() + suffix.chars().count() <= cells {
                return format!("{title}{suffix}");
            }
        }
        age.map_or_else(|| short.to_string(), |age| format!("{short} {age}"))
    }

    pub(super) fn title(self) -> String {
        self.title_at(display_now(), usize::MAX)
    }

    pub(super) fn compact_title(self, cells: usize) -> String {
        self.title_at(display_now(), cells)
    }

    /// Prefer the larger system font and shorter words. Only scale the
    /// label down if its elapsed time would otherwise be ellipsized.
    pub(super) fn fitted_title(self, room: f32, base: f32) -> (String, f32) {
        self.fitted_with_prefix(room, base, "")
    }

    pub(super) fn fitted_with_prefix(self, room: f32, base: f32, prefix: &str) -> (String, f32) {
        let preferred = f32::from(crate::system::fs(base));
        let cells = (room / (preferred * 0.6)) as usize;
        let title = self.compact_title(cells.saturating_sub(prefix.chars().count()));
        let text = if prefix.is_empty() { title } else { format!("{prefix}{title}") };
        let size = preferred.min(room / (text.chars().count() as f32 * 0.6)).max(10.);
        (text, size)
    }

    fn spoken_title_at(self, now: SystemTime) -> String {
        let name = self.words().0;
        match self.age(now) {
            Some(age) => format!("{name} for {}", age.spoken()),
            None => name.to_owned(),
        }
    }

    pub(super) fn spoken_title(self) -> String {
        self.spoken_title_at(display_now())
    }

    pub(super) fn spoken(self) -> String {
        format!("{}. {}", self.spoken_title(), self.detail())
    }

    pub(super) fn color(self, t: &Theme) -> Hsla {
        match self.kind {
            Kind::Connecting | Kind::Paused | Kind::DeliveryPending => t.text_secondary,
            Kind::Slow | Kind::Computer => t.warning,
            _ => t.error,
        }
    }

    /// A persistent notice shares the existing folder/Git row instead of
    /// displacing the reader. Keep both the source and time on small phones.
    pub(super) fn render_pill(
        self, app: &MobileApp, room: f32, preview: bool, t: &Theme, cx: &mut Context<MobileApp>,
    ) -> (f32, AnyElement) {
        let mark = f32::from(crate::system::fs(12.)).clamp(12., 16.);
        let chrome = 16. + 4. + mark;
        let inner = (room - chrome).max(0.);
        let (text, size) = self.fitted_title(inner, 11.);
        let expanded = !preview && app.advising(self);
        let inline = app.keyboard_up && expanded;
        // Fit both faces before laying out the surrounding controls. Even
        // a short status like “No receipt” must leave room for the advice.
        let hint = self.short_advice();
        let hint_ems = hint.chars().count() as f32 * 0.6;
        let title_width = size * text.chars().count() as f32 * 0.6;
        let hint_width = if app.keyboard_up { 10. * hint_ems } else { 0. };
        let width = (title_width.max(hint_width).ceil() + chrome).min(room.max(0.));
        let (text, size) = if inline {
            let max_size = (width - chrome) / hint_ems;
            (hint.to_owned(), f32::from(crate::system::fs(11.)).min(max_size).max(10.))
        } else {
            (text, size)
        };
        let owner = app.read_owner();
        let pill = MobileApp::glass_pill(t)
            .id("connection-status")
            .when(!preview, |d| d.debug_selector(|| "connection-status".into())
                .a11y_button(if expanded { format!("{} Dismiss help.", self.spoken()) } else { self.spoken() })
                .cursor_pointer()
                .active(|s| s.opacity(0.7))
                .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation(); // Keep the editor focused, unlike tapping the background.
                })
                .on_click(cx.listener(move |app, _, _, cx| {
                    cx.stop_propagation();
                    if app.read_owner() == owner {
                        app.toggle_connection_advice(self, cx);
                    }
                })))
            .w(px(width)).min_h_0().h(px(git_info::summary_height())).max_h_full().py_0().px(px(6.))
            .flex_none().justify_center().gap(px(4.))
            .child(div().min_w_0().truncate().text_color(self.color(t)).text_size(px(size))
                .when(!preview && !inline, |d| d.debug_selector(|| "composer-connection-status".into()))
                .when(inline, |d| d.debug_selector(|| "connection-advice".into()))
                .child(text))
            .child(div().size(px(mark)).flex_none().rounded_full().border_1().border_color(t.text_secondary)
                .flex().items_center().justify_center().line_height(px(mark - 2.))
                .text_size(px(mark - 2.)).text_color(t.text_secondary).child(if expanded { "×" } else { "i" }));
        (width, pill.into_any_element())
    }
}

impl MobileApp {
    fn advising(&self, issue: Notice) -> bool {
        self.connection_advice.as_ref().is_some_and(|a| {
            a.owner == self.read_owner() && a.issue.since == issue.since
                && (a.issue.kind == issue.kind || matches!((a.issue.kind, issue.kind), (Kind::Retrying(_), Kind::Retrying(_))))
        })
    }

    fn toggle_connection_advice(&mut self, issue: Notice, cx: &mut Context<Self>) {
        if self.advising(issue) {
            self.connection_advice = None;
        } else {
            let dismiss = cx.spawn(async move |app, cx| {
                cx.background_executor().timer(Duration::from_secs(6)).await;
                let _ = app.update(cx, |app, cx| {
                    app.connection_advice = None;
                    cx.notify();
                });
            });
            self.connection_advice = Some(Advice { owner: self.read_owner(), issue, _dismiss: dismiss });
        }
        cx.notify();
    }

    pub(super) fn render_connection_advice(
        &mut self, feedback: Option<Placement>, t: &Theme, glass: &glass::Glass,
    ) -> Option<AnyElement> {
        let advice = self.connection_advice.as_ref()?;
        if self.drawer_open || self.map.visible()
            || !matches!(feedback, Some(Placement::Docked(issue)) if self.advising(issue))
        {
            self.connection_advice = None;
            return None;
        }
        if self.keyboard_up {
            return None; // Shown in place instead.
        }
        // Like the review notice, float above the reader without reserving
        // layout space or a hit target. The same pill dismisses it early.
        Some(div().absolute().left(px(12.)).right(px(12.)).top(px(6.)).flex().justify_center()
            .child(Self::glass_pill(t)
                .id("connection-advice").debug_selector(|| "connection-advice".into())
                .px(px(18.)).py(px(7.))
                .child(glass.notice_face(1.))
                .child(div().min_w_0().text_center().whitespace_normal().child(advice.issue.detail())))
            .into_any_element())
    }

    pub(super) fn phone_offline(&self) -> bool {
        self.phone_offline_since.is_some()
    }

    pub(super) fn phone_notice(&self) -> Option<Notice> {
        self.phone_offline_since.map(|since| Notice::new(Kind::Phone, Some(since)))
    }

    /// Only an OS path event can implicate the phone. A returning path never
    /// clears evidence about a different hop. Previews sample without ticking.
    pub(super) fn link_notice(&self, tab: u64, session: &SessionState) -> Option<Notice> {
        if let Some(phone) = self.phone_notice() {
            return Some(phone);
        }
        if let Some(relay) = self.relay_outage(tab) {
            return Some(relay.into());
        }
        if let Some(receipt) = self.receipt_outage(tab) {
            return Some(receipt.receipt_notice());
        }
        if let Some(since) = self.hosted_failed_since(tab) {
            return Some(Notice::new(Kind::Hosted, Some(since)));
        }
        let lost = session.link_lost_at;
        let (kind, since) = match session.phase {
            ConnectionPhase::Reconnecting { attempt } => (Kind::Retrying(attempt), lost),
            ConnectionPhase::Disconnected if self.computer_session(tab).is_some() => return None,
            ConnectionPhase::Disconnected => (Kind::Disconnected, lost),
            // Asking whether a computer chat has returned isn't a heartbeat.
            ConnectionPhase::Provisioning { .. } if let Some(since) = self.computer_inactive_since(tab) => (Kind::Computer, Some(since)),
            ConnectionPhase::Connecting | ConnectionPhase::Provisioning { .. } if lost.is_some() => (Kind::Retrying(0), lost),
            ConnectionPhase::Connecting | ConnectionPhase::Provisioning { .. } => (Kind::Connecting, None),
            ConnectionPhase::Sleeping => (Kind::Paused, session.paused_at),
            // Keep specific errors actionable. A first-time rejection isn't an outage.
            ConnectionPhase::Failed { .. } if lost.is_none() => return None,
            ConnectionPhase::Failed { .. } => (Kind::Disconnected, lost),
            ConnectionPhase::Connected => match session.link_health {
                LinkHealth::Interrupted => (Kind::Interrupted, lost),
                LinkHealth::Slow => (Kind::Slow, None),
                LinkHealth::Healthy if session.history_failed_at.is_some() => (Kind::History, session.history_failed_at),
                LinkHealth::Healthy if let Some(since) = self.computer_inactive_since(tab) => (Kind::Computer, Some(since)),
                // A working receipt check isn't an outage. It shares the
                // same slot so an eventual failure or ack never adds a row.
                LinkHealth::Healthy if !session.transcript.is_empty() && self.awaiting_message_receipt(tab) => {
                    (Kind::DeliveryPending, None)
                }
                LinkHealth::Healthy => return None,
            },
        };
        Some(Notice::new(kind, since))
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
            Some(Notice { kind: Kind::Connecting, .. }) => {}
            None if opening && self.session.phase == ConnectionPhase::Connected => {}
            issue => return issue,
        }
        // Stay on the same clock across progress messages, attach and history.
        let (auth, tab, epoch) = self.read_owner();
        let key = SharedString::from(format!("opening-{auth}-{tab}-{epoch}"));
        slow_wait(key, window, cx).then_some(Notice::new(Kind::Slow, None))
    }

    fn read_owner(&self) -> (u64, u64, u64) {
        let epoch = self
            .local_poll_generation()
            .unwrap_or(self.session.connection_epoch);
        (self.auth_generation, self.active_tab, epoch)
    }

    pub(super) fn may_retry_read(&self, problem: Notice) -> bool {
        // A receipt or even an empty successful read can arrive between
        // layout and touch-up. Don't reconnect a now-healthy session.
        let current = match (&self.session.phase, problem.kind) {
            (ConnectionPhase::Connecting | ConnectionPhase::Provisioning { .. }, Kind::Slow) => true,
            (ConnectionPhase::Connected, Kind::Slow) => {
                self.session.link_health == LinkHealth::Slow
                    || (self.open_resumes && self.open_started.is_some())
            }
            (ConnectionPhase::Connected, Kind::History) => self.session.history_failed_at.is_some(),
            (ConnectionPhase::Disconnected, Kind::Disconnected) => !self.is_local_chat(),
            _ => false,
        };
        // Reattach a known session only. A slow create, fork or delivery is
        // ambiguous. Don't replace the pump while it owns voice or media.
        current && !self.phone_offline()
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
                    .aria_label(problem.spoken())
                    .when(compact, |d| {
                        let room = self.content_width() - 28. - if retry { 106. } else { 0. };
                        let (text, size) = problem.fitted_title(room, 12.);
                        d.child(div().text_size(px(size)).text_color(problem.color(t)).truncate().child(text))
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
