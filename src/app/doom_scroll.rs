//! A temporary, account-local review pass over open conversations. The pager
//! uses the same signs on both axes: up/left is negative (next), down/right
//! is positive (previous). Only input and placement rotate, not the chat.
use super::*;
use crate::app::ParkedTab;
use crate::platform::PanInput;
use jcode_mobile_core::{Role, SessionState};
use std::collections::HashMap;

#[path = "review_stacks.rs"]
mod stacks;
use stacks::{Notice, Slide, Stack};

#[path = "review_priority.rs"]
mod priority;
use priority::Priority;

#[derive(Default)]
pub(super) struct Review {
    // The prefix through the reader is the way back. Re-rank the remaining
    // work between gestures, never replace a preview under a held finger.
    tabs: Vec<u64>,
    priorities: HashMap<u64, Priority>,
    pan: Option<Pan>,
    stack: Stack,
    slide: Option<Slide>,
    notice: Option<Notice>,
    // Leave the actual tab and its transport intact behind the empty state.
    empty_for: Option<u64>,
}

struct Pan {
    source: u64,
    last_y: Pixels,
}

impl Review {
    fn neighbors(&self, tab: u64) -> (Option<u64>, Option<u64>) {
        if self.pan.as_ref().is_some_and(|pan| pan.source != tab) {
            return (None, None);
        }
        let n = self.tabs.len();
        let Some(i) = self.tabs.iter().position(|&id| id == tab).filter(|_| n > 1) else {
            return (None, None);
        };
        (
            Some(self.tabs[(i + n - 1) % n]),
            Some(self.tabs[(i + 1) % n]),
        )
    }

    /// Rank only eligible conversations in this stack. Return the reader if
    /// still available, otherwise the next ready chat (or no chat at all).
    fn refresh(&mut self, app: &MobileApp) -> Option<u64> {
        let now = crate::app::sidebar::now_ms();
        let active = app.active_tab;
        let mut ready: HashMap<_, _> = app
            .parked
            .iter()
            .filter_map(|tab| {
                app.review_candidate(tab, self.stack, now)
                    .map(|rank| (tab.id, rank))
            })
            .collect();
        // An explicitly opened blank editor may page out, but is never a
        // destination. A running editor isn't even a starting point.
        if app.review_stack(active, &app.session) == self.stack
            && let Some(rank) = app.review_priority(active, &app.session, false, now)
        {
            ready.insert(active, rank);
        }
        if self.priorities == ready && ready.contains_key(&active) {
            return Some(active);
        }
        let previous = std::mem::replace(&mut self.priorities, ready.clone());
        let cursor = self.tabs.iter().position(|&id| id == active).unwrap_or(0);
        self.tabs.truncate(cursor);
        self.tabs.retain(|id| {
            let Some(&rank) = ready.get(id) else {
                return false;
            };
            // Even a previously visited tab gets a fresh turn in the queue.
            if matches!(rank, Priority::Finished(_))
                && previous.get(id).is_some_and(|&old| rank < old)
            {
                return false;
            }
            ready.remove(id);
            true
        });
        let next = self.tabs.len();
        if self.empty_for.is_none() && ready.remove(&active).is_some() {
            self.tabs.push(active);
        }
        let upcoming = self.tabs.len();
        // Keep the tab strip's order for tied or undated replies. Never sort
        // by the parked vector: swapping focus changes its physical order.
        let start = app
            .tab_order
            .iter()
            .position(|id| Some(id) == self.tabs.first())
            .unwrap_or(0);
        let order = app.tab_order[start..].iter().chain(&app.tab_order[..start]);
        self.tabs
            .extend(order.filter(|id| ready.contains_key(id)).copied());
        self.tabs[upcoming..].sort_by_key(|id| self.priorities[id]);
        self.tabs.get(next).or_else(|| self.tabs.first()).copied()
    }
}

impl MobileApp {
    fn review_candidate(&self, tab: &ParkedTab, stack: Stack, now: u64) -> Option<Priority> {
        // Focus may flush a pending external prompt. Never cause that by
        // automatically advancing the review or by peeking at the neighbor.
        if tab.auto_send.is_some()
            || !self.review_content(tab.id, &tab.session, tab.lazy_startup)
            || self.review_stack(tab.id, &tab.session) != stack
        {
            return None;
        }
        self.review_priority(tab.id, &tab.session, tab.lazy_startup, now)
    }

    fn review_content(&self, id: u64, session: &SessionState, lazy: bool) -> bool {
        // A restored tab need not have loaded its rows yet. Don't wake
        // the placeholder for Cloud or an empty editor just to check.
        !session.transcript.is_empty()
            || session.is_processing
            || session.error_banner.is_some()
            || match self.computer_session(id) {
                Some(row) => row.has_history(),
                None => lazy && session.session_id.is_some(),
            }
    }

    pub(in crate::app) fn doom_scrolling(&self) -> bool {
        self.feel.doom_scroll.is_some()
    }

    pub(in crate::app) fn record_review_page(&mut self, direction: i32, to: u64) {
        if direction > 0
            && let Some(review) = &mut self.feel.doom_scroll
            && review.tabs.first() == Some(&to)
        {
            // A committed forward wrap visits the first tab *after* the last.
            // Keep that history before a fresh completion reorders the rest.
            review.tabs.rotate_left(1);
        }
    }

    pub(in crate::app) fn transcript_click(
        &mut self,
        event: &gpui::ClickEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // GPUI checks time and distance, but counts taps across the whole window.
        // Both must reach this transcript, not a photo, link or dismissed control.
        let pending = self.feel.transcript_tap.take();
        if !event.standard_click() || event.is_keyboard() || !self.review_unobstructed() {
            return;
        }
        let count = event.click_count();
        if pending == Some((self.active_tab, count)) {
            self.set_doom_scroll(!self.doom_scrolling(), cx);
        } else {
            self.feel.transcript_tap = Some((self.active_tab, count + 1));
        }
    }

    pub(in crate::app) fn set_doom_scroll(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if enabled {
            self.open_review_stack(Stack::Inbox, "Doom Scroll Mode", cx);
        } else {
            self.reset_review_gesture();
            self.feel.doom_scroll = None;
            haptics::play(Haptic::Selection);
            cx.notify();
        }
    }

    pub(in crate::app) fn review_landing_click(
        &mut self,
        event: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.review_hit(event.position()) {
            self.transcript_click(event, window, cx);
        }
        if let Some(review) = &mut self.feel.doom_scroll {
            review.slide = None;
        }
        self.swipe.finish_settle();
        cx.notify();
    }

    pub(in crate::app) fn swipe_neighbors(&self) -> (Option<u64>, Option<u64>) {
        match &self.feel.doom_scroll {
            Some(review) => {
                // A close or a new turn can invalidate a held preview, never
                // silently retarget it. Check again on lift, not only on paint.
                if review.empty_for.is_some()
                    || !self.review_active_ready()
                    || self.review_stack(self.active_tab, &self.session) != review.stack
                {
                    return (None, None);
                }
                let (prev, next) = review.neighbors(self.active_tab);
                let now = crate::app::sidebar::now_ms();
                let open = |id: &u64| {
                    self.tab_order.contains(id)
                        && self
                            .parked
                            .iter()
                            .find(|tab| tab.id == *id)
                            .and_then(|tab| self.review_candidate(tab, review.stack, now))
                            .is_some()
                };
                (prev.filter(open), next.filter(open))
            }
            None => self.tab_neighbors(),
        }
    }

    pub(in crate::app) fn swipe_extent(&self) -> f32 {
        if self.doom_scrolling() {
            self.feel.rec.borrow().review_panel.0.max(1.)
        } else {
            self.content_width()
        }
    }

    pub(in crate::app) fn review_panel_recorder(&self, offset: Point<Pixels>) -> impl IntoElement {
        let rec = self.feel.rec.clone();
        canvas(
            move |bounds, _, _| rec.borrow_mut().review_panel = (f(bounds.size.height), offset),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    fn review_unobstructed(&self) -> bool {
        self.scene().menus
            && self.feel.voice_wheel_at.is_none()
            && !self.voice.starting
            && self.voice.recording.is_none()
            && self.attach.viewer.is_none()
    }

    pub(in crate::app) fn end_review_pan(&mut self) -> bool {
        let Some(review) = &mut self.feel.doom_scroll else {
            return true;
        };
        review
            .pan
            .take()
            .is_some_and(|p| p.source == self.active_tab)
            && self.review_unobstructed()
    }

    fn review_hit(&self, mut at: Point<Pixels>) -> bool {
        let rec = self.feel.rec.borrow();
        // A new swipe can interrupt a landing. Hit-test the new chat where
        // it will rest, not the outgoing preview.
        at += rec.review_panel.1;
        rec.transcript.is_some_and(|b| b.contains(&at))
    }

    /// Capture before overflow scrolling. A vertical gesture keeps ownership
    /// when the moving panel carries the composer or a preview under the start.
    pub(super) fn capture_doom_scroll(
        &mut self,
        e: &ScrollWheelEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.continue_review_slide(e, cx) {
            return true;
        }
        let Some(review) = &mut self.feel.doom_scroll else {
            return false;
        };
        let start = e.touch_phase == TouchPhase::Started;
        if start {
            review.pan = None;
        }
        let holding = review.pan.is_some();
        if review.empty_for.is_some() || !self.review_unobstructed() {
            if holding {
                self.cancel_panel_swipe();
            }
            return false;
        }
        let mut delta = e.delta.pixel_delta(px(20.));
        if !holding {
            // Leave sideways pans to the drawer, queue and camera. A zero
            // Started is followed by the first direction-bearing move.
            if delta.y == px(0.) || delta.y.abs() < delta.x.abs() {
                return false;
            }
            let origin = if start {
                e.position
            } else {
                self.pan_origin.unwrap_or(e.position)
            };
            if !self.review_hit(origin) {
                return false;
            }
            if !start && !self.swipe.finger_down() {
                // Never adopt momentum or a contact that began on a now
                // dismissed overlay. Only a bare wheel can lack a start.
                if e.delta.precise() || e.touch_phase != TouchPhase::Moved {
                    return true;
                }
                if self.swipe.coasting() {
                    self.swipe = Default::default();
                }
            }
            let Some(mut review) = self.feel.doom_scroll.take() else {
                return false;
            };
            review.notice = None;
            review.refresh(self);
            review.pan = Some(Pan {
                source: self.active_tab,
                last_y: origin.y,
            });
            self.feel.doom_scroll = Some(review);
        }
        let mut phase = e.touch_phase;
        if let Some((raw, at)) = cx.try_global::<PanInput>().and_then(PanInput::free_pan)
            && let Some(pan) = self.feel.doom_scroll.as_mut().and_then(|r| r.pan.as_mut())
        {
            // Ignore prediction and count the actual final point. A real lift
            // cancels GPUI's scroll so its fling cannot page or eat the next tap.
            delta.y = at.y - pan.last_y;
            pan.last_y = at.y;
            if raw == TouchPhase::Ended {
                phase = TouchPhase::Ended;
            }
        }
        let mapped = ScrollWheelEvent {
            touch_phase: phase,
            delta: gpui::ScrollDelta::Pixels(gpui::point(delta.y, delta.x)),
            ..e.clone()
        };
        self.panel_pan(&mapped, true, cx);
        true
    }
}

#[cfg(test)]
#[path = "doom_scroll_tests.rs"]
mod tests;
