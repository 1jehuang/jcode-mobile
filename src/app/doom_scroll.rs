//! A temporary, account-local review pass over open conversations. The pager
//! still deals in logical horizontal deltas: down is negative (next), up is
//! positive (previous). Only input and placement rotate, not the chat itself.
use super::*;
use crate::app::ParkedTab;
use crate::platform::PanInput;
use jcode_mobile_core::{Role, SessionState, agents::AgentState};
use std::cmp::Reverse;
use std::collections::HashMap;

#[path = "review_stacks.rs"]
mod stacks;
use stacks::{Notice, Slide, Stack};

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Priority {
    Finished(Reverse<Option<u64>>),
    Waiting,
    Error,
    Idle,
    Running,
}

impl Priority {
    fn from_transcript(session: &SessionState, now_ms: u64) -> Self {
        // As in synced_reply_at_ms, ignore notices, but never reach back across
        // a new question or a tool round to promote an older reply.
        let last = session
            .transcript
            .iter()
            .rev()
            .find(|row| matches!(row.role, Role::Assistant | Role::User));
        if session.is_reasoning || last.is_some_and(|row| row.is_streaming) {
            return Self::Running;
        }
        if last.is_some_and(|row| {
            row.role == Role::Assistant
                && row.tool_calls.is_empty()
                && (!row.text.trim().is_empty() || !session.images_for(row.id).is_empty())
        }) {
            // Restored Cloud replies may be undated. Keep those and ties in
            // tab order rather than treating a sync or focus as a completion.
            let end = session
                .turn_finished_at_ms
                .filter(|&ms| ms > 0 && ms <= now_ms);
            Self::Finished(Reverse(end))
        } else {
            Self::Idle
        }
    }
}

#[derive(Default)]
pub(super) struct Review {
    // Freeze the order while browsing. A job finishing must not change what
    // “previous” means, or swap a different panel in under a held finger.
    tabs: Vec<u64>,
    pan: Option<Pan>,
    stack: Stack,
    slide: Option<Slide>,
    notice: Option<Notice>,
    // No Inbox chat left. Leave the live session intact behind the empty state.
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

    /// Start beside the current tab, including other workspaces. Keep existing
    /// places, drop closed tabs and append newly discovered chats between pans.
    fn refresh(&mut self, app: &MobileApp) {
        // A manually focused empty editor is an anchor for leaving it, never
        // a destination after it has been parked again.
        let mut added: HashMap<_, _> = app
            .parked
            .iter()
            .filter(|p| app.reviewable(p) && app.review_stack(p.id, &p.session) == self.stack)
            .map(|p| (p.id, p))
            .collect();
        let current = app.review_stack(app.active_tab, &app.session) == self.stack;
        self.tabs
            .retain(|&id| (current && id == app.active_tab) || added.remove(&id).is_some());
        if current && !self.tabs.contains(&app.active_tab) {
            self.tabs.push(app.active_tab);
        }
        if added.is_empty() {
            return;
        }
        let now_ms = crate::app::sidebar::now_ms();
        let now = (now_ms / 1000) as i64;
        // A fresh activity summary can distinguish a waiting agent from a
        // running one. Never use a namesake on a different computer.
        let agents = app
            .agents_status
            .as_ref()
            .filter(|a| (0..=45).contains(&now.saturating_sub(a.updated_at)));
        let start = app
            .tab_order
            .iter()
            .position(|&id| id == app.active_tab)
            .unwrap_or(0);
        let mut new = Vec::new();
        for &id in app.tab_order[start..].iter().chain(&app.tab_order[..start]) {
            let Some(tab) = added.get(&id) else { continue };
            let session = &tab.session;
            let computer = app.computer_session(id);
            // Parked delivery flags deliberately keep their seed values. For
            // unopened tabs prefer the latest live row on this same computer.
            let busy = match computer {
                Some(seed) if tab.lazy_startup => {
                    app.synced
                        .sessions
                        .iter()
                        .filter(|s| {
                            s.session_id == seed.session_id
                                && s.host == seed.host
                                && s.can_message()
                                && s.updated_at_ms >= seed.updated_at_ms
                        })
                        .max_by_key(|s| s.updated_at_ms)
                        .unwrap_or(seed)
                        .busy
                }
                _ => session.is_processing || computer.is_some_and(|s| s.can_message() && s.busy),
            };
            let state = agents
                .and_then(|a| {
                    a.items.iter().find(|item| {
                        session.session_id.as_ref() == Some(&item.id)
                            && item.origin.as_deref().is_none_or(|origin| match computer {
                                Some(row) => row
                                    .host
                                    .as_deref()
                                    .is_some_and(|h| h.eq_ignore_ascii_case(origin)),
                                None => origin.eq_ignore_ascii_case("Cloud"),
                            })
                    })
                })
                .map(|item| item.state);
            let priority = match state {
                Some(AgentState::Waiting) => Priority::Waiting,
                Some(AgentState::Error) => Priority::Error,
                _ if session.error_banner.is_some() => Priority::Error,
                _ if busy || (tab.lazy_startup && state == Some(AgentState::Running)) => {
                    Priority::Running
                }
                // An unopened computer tab can already have a completed plan.
                // Use the tab strip's counts without fetching its messages.
                _ if tab.lazy_startup
                    && session.transcript.is_empty()
                    && computer.is_some()
                    && crate::app::tab_metrics::Metrics::read(session, computer).complete() =>
                {
                    Priority::Finished(Reverse(None))
                }
                _ => Priority::from_transcript(session, now_ms),
            };
            new.push((priority, id));
        }
        new.sort_by(|a, b| a.0.cmp(&b.0));
        self.tabs.extend(new.into_iter().map(|(_, id)| id));
    }
}

impl MobileApp {
    fn reviewable(&self, tab: &ParkedTab) -> bool {
        self.review_content(tab.id, &tab.session, tab.lazy_startup)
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
                // A close during a drag must not silently retarget its lift.
                let (prev, next) = review.neighbors(self.active_tab);
                let open = |id: &u64| {
                    self.tab_order.contains(id)
                        && self
                            .tab_session(*id)
                            .is_some_and(|s| self.review_stack(*id, s) == review.stack)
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
        if !self.review_unobstructed() {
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
            delta: gpui::ScrollDelta::Pixels(gpui::point(-delta.y, delta.x)),
            ..e.clone()
        };
        self.panel_pan(&mapped, true, cx);
        true
    }
}

#[cfg(test)]
#[path = "doom_scroll_tests.rs"]
mod tests;
