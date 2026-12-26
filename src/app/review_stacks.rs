//! Inbox and Backlog partition the open conversations, not the tab strip. Only a
//! deliberate move or a new outgoing prompt changes a conversation's membership.
use super::*;
use crate::session_scene::glass;
use jcode_mobile_core::{mobile_sync::SyncedSession, startup_sessions::ReviewSession};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) enum Stack {
    #[default]
    Inbox,
    Backlog,
}

impl Stack {
    fn other(self) -> Self {
        match self {
            Self::Inbox => Self::Backlog,
            Self::Backlog => Self::Inbox,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Inbox => "Inbox",
            Self::Backlog => "Backlog",
        }
    }

    fn direction(self) -> f32 {
        match self {
            Self::Inbox => -1.,
            Self::Backlog => 1.,
        }
    }
}

impl MobileApp {
    pub(in crate::app) fn computer_review_id(row: &SyncedSession) -> ReviewSession {
        ReviewSession::Computer {
            host: row.host.clone(),
            id: row.session_id.clone(),
        }
    }

    fn review_session(&self, tab: u64, session: &SessionState) -> Option<ReviewSession> {
        if let Some(row) = self.computer_session(tab) {
            return Some(Self::computer_review_id(row));
        }
        let id = session
            .session_id
            .as_ref()
            .filter(|id| !id.trim().is_empty())?;
        Some(ReviewSession::Cloud(id.clone()))
    }

    pub(super) fn review_stack(&self, tab: u64, session: &SessionState) -> Stack {
        let deferred = match self.review_session(tab, session) {
            Some(id) => self.synced.layout.history.in_backlog(&id),
            None => self
                .feel
                .temporary_backlog
                .contains(&(tab, session.connection_epoch)),
        };
        if deferred {
            Stack::Backlog
        } else {
            Stack::Inbox
        }
    }

    fn store_review_stack(&mut self, id: ReviewSession, stack: Stack) {
        if self
            .synced
            .layout
            .history
            .set_backlog(id, stack == Stack::Backlog)
        {
            self.save_tab_history();
        }
    }

    fn set_review_stack(&mut self, stack: Stack) {
        let transient = (self.active_tab, self.session.connection_epoch);
        self.feel.temporary_backlog.remove(&transient);
        if let Some(id) = self.review_session(self.active_tab, &self.session) {
            self.store_review_stack(id, stack);
        } else if stack == Stack::Backlog {
            // A not-yet-attached chat has no durable identity. Never persist a
            // process-local tab number, or match it after a reconnect.
            self.feel.temporary_backlog.insert(transient);
        }
    }

    /// A transfer can originate in the drawer, not the active tab. Only the
    /// outbound handoff changes membership, never an echo or a later receipt.
    pub(in crate::app) fn prompt_returns_to_inbox(&mut self, source: ReviewSession) {
        let history = &mut self.synced.layout.history;
        history.set_backlog(source.clone(), false);
        history.record_mobile_prompt(source, crate::app::sidebar::now_ms());
        self.save_tab_history();
    }

    pub(super) fn reset_review_gesture(&mut self) {
        self.keep_current_tab();
        // GPUI can synthesize the click on lift, after a live advance or
        // an empty stack waking has replaced the composer under the finger.
        self.feel.recalled_at = Some(Instant::now());
        self.feel.transcript_tap = None;
        self.feel.g.cancel();
        self.swipe_reads.end_drag();
        self.swipe = Default::default();
        self.pan_origin = None;
    }

    pub(super) fn open_review_stack(
        &mut self,
        stack: Stack,
        title: &'static str,
        cx: &mut Context<Self>,
    ) {
        let mut review = Review {
            stack,
            ..Default::default()
        };
        let target = review.refresh(self);
        self.show_review(review, target, title, cx);
    }

    fn show_review(
        &mut self,
        mut review: Review,
        target: Option<u64>,
        title: &'static str,
        cx: &mut Context<Self>,
    ) {
        if target != Some(self.active_tab)
            && (self.voice.starting
                || self.voice.recording.is_some()
                || self.voice.busy
                || self.voice.sending()
                || self.waking_draft.is_some()
                || self.auto_send.is_some()
                || self.synced.external_loading
                || self.model_picker
                || self.dir_picker
                || self.attach.camera
                || self.attach.viewer.is_some()
                || self.attaching_media()
                || self
                    .session
                    .session_id
                    .as_deref()
                    .is_some_and(|id| self.local_transfer_in_flight(id)))
        {
            // Parking could cancel the capture, lose a notification reply or
            // retarget a picker. Let the operation keep its own tab.
            self.set_doom_scroll(false, cx);
            return;
        }
        self.reset_review_gesture();
        review.pan = None;
        review.slide = None;
        review.empty_for = target.is_none().then_some(self.active_tab);
        if target != Some(self.active_tab) {
            // Never leave a keyboard or message action targeting a new reader.
            self.blur_on_render = true;
            self.attach.menu = false;
            self.feel.menu = None;
            self.feel.menu_anim = 0.;
        }
        review.notice = target.map(|_| Notice::new(title, cx));
        self.feel.doom_scroll = Some(review);
        if let Some(tab) = target.filter(|&tab| tab != self.active_tab) {
            self.focus_tab(tab, cx);
        } else {
            haptics::play(Haptic::Selection);
        }
        cx.notify();
    }

    pub(in crate::app) fn review_is_empty(&self) -> bool {
        self.feel
            .doom_scroll
            .as_ref()
            .is_some_and(|r| r.empty_for.is_some())
    }

    pub(in crate::app) fn reveal_review_tab(&mut self, cx: &mut Context<Self>) {
        if !self.doom_scrolling() {
            return;
        }
        // An explicit tap or notification must open this exact session, even
        // when it is hidden. Never redirect a notification reply to a neighbor.
        if !self.review_active_ready() {
            self.set_doom_scroll(false, cx);
        } else if self.review_is_empty() && self.feel.g.tab_scrub().is_none() {
            let stack = self.review_stack(self.active_tab, &self.session);
            self.open_review_stack(stack, stack.name(), cx);
        }
    }

    fn review_stack_ready(&self, stack: Stack) -> bool {
        let now = crate::app::sidebar::now_ms();
        (self.review_stack(self.active_tab, &self.session) == stack && self.review_active_ready())
            || self
                .parked
                .iter()
                .any(|p| self.review_candidate(p, stack, now).is_some())
    }

    pub(in crate::app::ios_feel) fn review_can_scrub(&self, id: u64) -> bool {
        // Passing over a tab during a hold isn't an explicit request to
        // leave review. Keep the scrub origin so the next step still works.
        !self.doom_scrolling()
            || self.parked.iter().any(|p| {
                p.id == id
                    && p.auto_send.is_none()
                    && self
                        .review_priority(
                            id,
                            &p.session,
                            p.lazy_startup,
                            crate::app::sidebar::now_ms(),
                        )
                        .is_some()
            })
    }

    /// Run after delivery and status updates, not inside a send. Only advance
    /// automatically when the reader starts working or a hidden list wakes.
    pub(in crate::app) fn sync_review_stack(&mut self, cx: &mut Context<Self>) {
        if !self.doom_scrolling() {
            return;
        }
        // Unopened and idle parked computer tabs have no transcript poll.
        self.keep_visible_inventory_fresh(cx);
        let Some(review) = &self.feel.doom_scroll else {
            return;
        };
        // A hold can scrub across both stacks. Commit only the final focus.
        if self.feel.g.tab_scrub().is_some() && self.review_active_ready() {
            return;
        }
        let current = self.review_stack(self.active_tab, &self.session);
        if review.empty_for == Some(self.active_tab) {
            if !self.review_stack_ready(review.stack) {
                return;
            }
        } else if review.stack != current || review.empty_for.is_some() {
            self.open_review_stack(current, current.name(), cx);
            return;
        } else if (review.pan.is_some() || self.swipe_engaged()) && self.review_active_ready() {
            // The held preview is pinned. A new turn can still invalidate
            // the source or destination before lift.
            return;
        }
        let mut review = self.feel.doom_scroll.take().unwrap();
        let prior = review.neighbors(self.active_tab);
        let target = review.refresh(self);
        if target == Some(self.active_tab) && review.empty_for.is_none() {
            // A landing or springback must not paint a newly ranked chat in
            // place of the outgoing panel, even for a single frame.
            if prior != review.neighbors(self.active_tab) {
                self.swipe.finish_settle();
            }
            self.feel.doom_scroll = Some(review);
            return;
        }
        let title = review.stack.name();
        self.show_review(review, target, title, cx);
    }

    pub(in crate::app::ios_feel) fn review_actions(
        &self,
    ) -> Option<(String, String, &'static str)> {
        let other = self.feel.doom_scroll.as_ref()?.stack.other();
        let now = crate::app::sidebar::now_ms();
        let count = self
            .parked
            .iter()
            .filter(|p| self.review_candidate(p, other, now).is_some())
            .count();
        let name = other.name();
        Some((
            format!("Show {name} ({count})"),
            format!("Move to {name}"),
            if other == Stack::Backlog {
                "←"
            } else {
                "→"
            },
        ))
    }

    pub(in crate::app::ios_feel) fn switch_review_stack(&mut self, cx: &mut Context<Self>) {
        let Some(review) = &self.feel.doom_scroll else {
            return;
        };
        let other = review.stack.other();
        if other == Stack::Backlog && !self.review_stack_ready(other) {
            self.feel.doom_scroll.as_mut().unwrap().notice =
                Some(Notice::new("Nothing ready in Backlog", cx));
            cx.notify();
            return;
        }
        self.open_review_stack(other, other.name(), cx);
    }

    pub(in crate::app::ios_feel) fn move_review_session(&mut self, cx: &mut Context<Self>) {
        let Some(mut review) = self.feel.doom_scroll.take() else {
            return;
        };
        if review.empty_for.is_some()
            || !self.review_content(self.active_tab, &self.session, false)
            || !self.review_active_ready()
            || review.stack != self.review_stack(self.active_tab, &self.session)
        {
            self.feel.doom_scroll = Some(review);
            return;
        }
        review.refresh(self);
        let next = review.neighbors(self.active_tab).1;
        self.set_review_stack(review.stack.other());
        review.tabs.retain(|&tab| tab != self.active_tab);
        review.priorities.remove(&self.active_tab);
        if review.stack == Stack::Backlog && review.tabs.is_empty() {
            self.open_review_stack(Stack::Inbox, "Back in Inbox", cx);
        } else {
            let title = if review.stack == Stack::Inbox {
                "Moved to Backlog"
            } else {
                "Moved to Inbox"
            };
            self.show_review(review, next, title, cx);
        }
    }
}

// Just like a toast, but tied to the review pass so it cannot outlive exit.
// One wake-up between the two fades instead of 1.15s of unnecessary frames.
pub(super) struct Notice {
    title: &'static str,
    started: Instant,
    _wake: gpui::Task<()>,
}

impl Notice {
    fn new(title: &'static str, cx: &mut Context<MobileApp>) -> Self {
        let started = cx.background_executor().now();
        let wake = cx.spawn(async move |app, cx| {
            cx.background_executor().timer(TOAST_FADE_AT).await;
            let _ = app.update(cx, |_, cx| cx.notify());
        });
        Self {
            title,
            started,
            _wake: wake,
        }
    }
}

impl MobileApp {
    pub(in crate::app) fn render_review_notice(
        &mut self,
        t: &Theme,
        glass: &glass::Glass,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let review = self.feel.doom_scroll.as_mut()?;
        let notice = review.notice.as_ref()?;
        let age = cx
            .background_executor()
            .now()
            .saturating_duration_since(notice.started);
        if age >= TOAST_DURATION {
            review.notice = None;
            return None;
        }
        if age < TOAST_FADE_IN || age >= TOAST_FADE_AT {
            window.request_animation_frame();
        }
        let opacity = if crate::system::reduce_motion() {
            1.
        } else {
            toast_opacity(age)
        };
        if self.feel.toast.is_some() || self.feel.menu.is_some() {
            return None;
        }
        Some(
            div()
                .absolute()
                .left(px(14.))
                .right(px(14.))
                .top(px(10.))
                .flex()
                .justify_center()
                .opacity(opacity)
                .child(
                    Self::glass_pill(t)
                        .id("review-notice")
                        .debug_selector(|| "review-notice".into())
                        .role(gpui::Role::Status)
                        .aria_label(notice.title)
                        .child(glass.notice_face(opacity))
                        .child(div().min_w_0().truncate().child(notice.title)),
                )
                .into_any_element(),
        )
    }

    pub(in crate::app) fn empty_review(
        &self,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let review = self.feel.doom_scroll.as_ref()?;
        review.empty_for?;
        let other = review.stack.other();
        let (key, action) = match other {
            Stack::Inbox => ("review-show-inbox", "Show Inbox"),
            Stack::Backlog => ("review-show-backlog", "Show Backlog"),
        };
        let can_switch = other == Stack::Inbox || self.review_stack_ready(other);
        let title = match review.stack {
            Stack::Inbox => "Nothing ready in Inbox",
            Stack::Backlog => "Nothing ready in Backlog",
        };
        Some(
            div()
                .id("review-empty")
                .debug_selector(|| "review-empty".into())
                .size_full()
                .flex()
                .flex_col()
                .justify_center()
                .items_center()
                .gap(px(8.))
                .on_click(cx.listener(Self::transcript_click))
                .child(
                    label(title, t.text_secondary, 13.)
                        .h(px(44.))
                        .flex()
                        .items_center(),
                )
                .when(can_switch, |d| {
                    d.child(
                        crate::app::outline_button(key, action, true, t)
                            .w_auto()
                            .max_w_full()
                            .px(px(20.))
                            .a11y_text_button()
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.switch_review_stack(cx);
                            })),
                    )
                })
                .child(
                    div()
                        .id("review-exit")
                        .debug_selector(|| "review-exit".into())
                        .a11y_button("Exit Doom Scroll Mode")
                        .h(px(44.))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .child(label("Exit Doom Scroll Mode", t.text_secondary, 12.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.set_doom_scroll(false, cx);
                        })),
                )
                .into_any_element(),
        )
    }
}

#[path = "review_slide.rs"]
mod slide;
pub(super) use slide::Slide;
