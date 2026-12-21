//! A left drag in Inbox sets a conversation aside. The mirrored gesture
//! in Backlog restores it. Only the panel that received the start may move.
use super::*;
use crate::swipe::{COMMIT, SETTLE, ease_out_cubic, resist};

pub(in crate::app::ios_feel::doom_scroll) struct Slide {
    tab: u64,
    session: Option<ReviewSession>,
    epoch: u64,
    origin: Pixels,
    travel: f32,
    phase: Phase,
}

enum Phase {
    Pending,
    Held,
    Returning(Instant),
}

impl Slide {
    fn current(&self, app: &MobileApp) -> bool {
        self.tab == app.active_tab
            && self.epoch == app.session.connection_epoch
            && self.session == app.review_session(self.tab, &app.session)
            && app.review_active_ready()
            && app.review_unobstructed()
            && !app.attach.camera
            && !app.attach.menu
    }

    fn advance(&mut self, event: &ScrollWheelEvent, direction: f32, cx: &gpui::App) -> TouchPhase {
        // Use actual lift travel, not GPUI's fling prediction, when available.
        if let Some((phase, at)) = cx.try_global::<PanInput>().and_then(PanInput::free_pan) {
            self.travel = direction * f(at.x - self.origin);
            if matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                return phase;
            }
        } else {
            self.travel += direction * f(event.delta.pixel_delta(px(20.)).x);
        }
        event.touch_phase
    }
}

impl MobileApp {
    pub(in crate::app) fn holding_review_slide(&self) -> bool {
        self.feel
            .doom_scroll
            .as_ref()
            .and_then(|r| r.slide.as_ref())
            .is_some_and(|s| matches!(s.phase, Phase::Held))
    }

    pub(in crate::app) fn cancel_review_slide(&mut self) {
        if let Some(review) = &mut self.feel.doom_scroll {
            review
                .slide
                .take_if(|s| !matches!(s.phase, Phase::Returning(_)));
        }
    }

    /// A recognizer can deliver a raw lift instead of the final wheel event.
    /// Retire that contact once, without touching an earlier return animation.
    pub(in crate::app) fn lift_review_slide(&mut self, at: Pixels, cx: &mut Context<Self>) {
        if let Some(review) = &mut self.feel.doom_scroll
            && let Some(mut slide) = review.slide.take_if(|s| matches!(s.phase, Phase::Held))
        {
            slide.travel = review.stack.direction() * f(at - slide.origin);
            if slide.current(self) {
                self.finish_review_slide(slide, TouchPhase::Ended, cx);
            } else {
                cx.notify();
            }
        }
    }

    /// Called on bubble, after queued prompts, code panes and other controls
    /// have had a chance to claim a sideways gesture. Zero-distance starts
    /// use the normal panel's recorded finger until the first actual motion.
    pub(in crate::app) fn begin_review_slide(
        &mut self,
        event: &ScrollWheelEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(review) = &self.feel.doom_scroll else {
            return false;
        };
        let start = event.touch_phase == TouchPhase::Started;
        if !event.delta.precise()
            || review.pan.is_some()
            || review.empty_for.is_some()
            || self.drawer_pull.is_some()
            || !self.review_unobstructed()
            || self.attach.camera
            || self.attach.menu
            || !start
                && (event.touch_phase != TouchPhase::Moved
                    || !self.swipe.finger_down()
                    || self.swipe.spent())
            || !self.review_content(self.active_tab, &self.session, false)
            || !self.review_active_ready()
        {
            return false;
        }
        let origin = if start {
            event.position
        } else {
            self.pan_origin.unwrap_or(event.position)
        };
        let delta = event.delta.pixel_delta(px(20.));
        let direction = review.stack.direction();
        if !self.review_hit(origin) || direction > 0. && self.pull_opens_drawer(origin) {
            return false;
        }
        if start {
            let slide = Slide {
                tab: self.active_tab,
                session: self.review_session(self.active_tab, &self.session),
                epoch: self.session.connection_epoch,
                origin: origin.x,
                travel: 0.,
                phase: Phase::Pending,
            };
            self.feel.doom_scroll.as_mut().unwrap().slide = Some(slide);
        }
        if f(delta.x) * direction <= f(delta.y).abs() * 1.5 {
            return false;
        }
        let Some(mut slide) = self
            .feel
            .doom_scroll
            .as_mut()
            .unwrap()
            .slide
            .take_if(|s| matches!(s.phase, Phase::Pending))
        else {
            return false;
        };
        if !slide.current(self) {
            return false;
        }
        slide.phase = Phase::Held;
        let phase = slide.advance(event, direction, cx);
        self.reset_review_gesture();
        self.finish_review_slide(slide, phase, cx);
        true
    }

    /// A moving session can carry its original hit target off the finger.
    /// Keep the remainder in window capture, even for a lift over the header.
    pub(in crate::app::ios_feel::doom_scroll) fn continue_review_slide(
        &mut self,
        event: &ScrollWheelEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(review) = &mut self.feel.doom_scroll else {
            return false;
        };
        if event.touch_phase == TouchPhase::Started {
            if review.slide.take().is_some() {
                cx.notify();
            }
            return false;
        }
        let Some(mut slide) = review.slide.take_if(|s| matches!(s.phase, Phase::Held)) else {
            return false;
        };
        let phase = slide.advance(event, review.stack.direction(), cx);
        if slide.current(self) {
            self.finish_review_slide(slide, phase, cx);
        } else {
            cx.notify();
        }
        true
    }

    fn finish_review_slide(&mut self, mut slide: Slide, phase: TouchPhase, cx: &mut Context<Self>) {
        let Some(review) = &mut self.feel.doom_scroll else {
            return;
        };
        review.notice = None;
        match phase {
            TouchPhase::Ended if slide.travel >= COMMIT => self.move_review_session(cx),
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if slide.travel > 0. && !crate::system::reduce_motion() {
                    slide.phase = Phase::Returning(cx.background_executor().now());
                    review.slide = Some(slide);
                }
            }
            _ => review.slide = Some(slide),
        }
        cx.notify();
    }

    pub(in crate::app) fn review_slide_offset(&self, window: &Window, cx: &Context<Self>) -> f32 {
        let Some(review) = &self.feel.doom_scroll else {
            return 0.;
        };
        let Some(slide) = review.slide.as_ref().filter(|s| s.current(self)) else {
            return 0.;
        };
        let mut travel = slide.travel.clamp(0., COMMIT)
            + resist((slide.travel - COMMIT).max(0.), self.content_width());
        if let Phase::Returning(start) = slide.phase {
            let elapsed = cx
                .background_executor()
                .now()
                .saturating_duration_since(start);
            if elapsed >= SETTLE {
                return 0.;
            }
            window.request_animation_frame();
            travel *= 1. - ease_out_cubic(elapsed.as_secs_f32() / SETTLE.as_secs_f32());
        }
        travel * review.stack.direction()
    }

    pub(in crate::app) fn review_slide_cue(&self, offset: f32, t: &Theme) -> Option<AnyElement> {
        let review = self.feel.doom_scroll.as_ref().filter(|_| offset != 0.)?;
        let ink = if offset.abs() >= COMMIT {
            t.text_strong
        } else {
            t.text_secondary
        };
        Some(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(px(offset.abs()))
                .overflow_hidden()
                .when(offset < 0., |d| d.right_0())
                .when(offset > 0., |d| d.left_0())
                .flex()
                .items_center()
                .justify_center()
                .bg(t.raised)
                .child(
                    label(review.stack.other().name(), ink, 12.)
                        .flex_none()
                        .whitespace_nowrap()
                        .debug_selector(|| "review-destination".into()),
                )
                .into_any_element(),
        )
    }
}
