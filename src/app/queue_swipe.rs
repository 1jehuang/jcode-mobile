//! Swipe left on one queued row, never on its (changing) queue position.
//! The gesture owns a finger, not the prompt: recheck delivery on release.
use super::{MobileApp, Theme, a11y::A11yExt as _, label, outline_button};
use crate::haptics::{self, Haptic};
use crate::platform::PanInput;
use gpui::{AnyElement, App, Context, Div, ScrollWheelEvent, TouchPhase, div, prelude::*, px};
use jcode_mobile_core::SessionImage;

#[cfg(test)]
#[path = "queue_sdk_tests.rs"]
mod sdk_tests;

#[cfg(test)]
#[path = "queue_swipe_tests.rs"]
pub(super) mod tests;

const TAKE_BACK: f32 = 80.;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    Cloud(u64),
    Computer(u64),
    Voice(u64),
}

pub(super) struct Drag {
    source: Source,
    tab: u64,
    generation: u64,
    epoch: u64,
    session: Option<String>,
    travel: f32,
}

impl Drag {
    fn current(&self, app: &MobileApp) -> bool {
        self.tab == app.active_tab
            && self.generation == app.auth_generation
            && self.epoch == app.session.connection_epoch
            && self.session == app.session.session_id
    }

    fn advance(&mut self, event: &ScrollWheelEvent, cx: &App) -> TouchPhase {
        // Free pans end at the real lift position. Do not count predicted
        // overshoot, a period of inactivity or a trailing fling as a swipe.
        if let Some((phase, at)) = cx.try_global::<PanInput>().and_then(PanInput::free_pan) {
            self.travel = f32::from(event.position.x - at.x);
            if phase == TouchPhase::Ended {
                return TouchPhase::Ended;
            }
        } else {
            self.travel -= f32::from(event.delta.pixel_delta(px(20.)).x);
        }
        event.touch_phase
    }
}

impl MobileApp {
    fn can_swipe_queue(&self) -> bool {
        self.camera_unobstructed() && !self.has_tab_interaction() && !self.attach.camera
    }

    pub(super) fn cloud_swipe_ready(&self, id: u64) -> bool {
        if self.offline { return self.session.unsent_prompt(id); }
        self.connection.as_ref().is_some_and(|link| self.session.can_recall_now(id, link))
    }

    pub(super) fn swipe_to_recall(
        &self,
        row: Div,
        source: Source,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let tab = self.active_tab;
        let travel = self.queue_swipe.as_ref()
            .filter(|drag| drag.source == source && drag.current(self))
            .map_or(0., |drag| drag.travel.clamp(0., TAKE_BACK * 1.25));
        row.when(travel > 0., |row| {
            let armed = travel >= TAKE_BACK;
            row.relative().left(px(-travel)).child(
                div().absolute().top_0().bottom_0().right(px(-travel))
                    .w(px(travel)).overflow_hidden().flex().items_center().justify_end()
                    .child(label("Take back", if armed { t.text_strong } else { t.text_muted }, 12.)
                        .debug_selector(|| "queue-take-back".into())
                        .whitespace_nowrap().flex_none().pr(px(6.)))
            )
        }).on_scroll_wheel(cx.listener(move |app, event: &ScrollWheelEvent, _, cx| {
            if event.touch_phase != TouchPhase::Started || !event.delta.precise()
                || app.active_tab != tab || !app.can_swipe_queue() {
                return;
            }
            if let Source::Cloud(id) = source && !app.cloud_swipe_ready(id) { return; }
            let delta = event.delta.pixel_delta(px(20.));
            if -delta.x < delta.y.abs() * 1.5 { return; }
            let mut drag = Drag {
                source, tab, generation: app.auth_generation,
                epoch: app.session.connection_epoch, session: app.session.session_id.clone(),
                travel: 0.,
            };
            drag.advance(event, cx);
            app.queue_swipe = Some(drag);
            cx.stop_propagation();
            cx.notify();
        }))
    }

    // Capture the remainder at window level. A reply may reorder, completely
    // cover, or remove the original hitbox before the finger lifts.
    pub(super) fn continue_queue_swipe(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) -> bool {
        let Some(mut drag) = self.queue_swipe.take() else { return false };
        if event.touch_phase == TouchPhase::Started { return false; }
        let delta = event.delta.pixel_delta(px(20.));
        if drag.travel == 0. && -delta.x < delta.y.abs() * 1.5 { return false; }
        let armed = drag.travel >= TAKE_BACK;
        let phase = drag.advance(event, cx);
        if drag.current(self) && self.can_swipe_queue() {
            match phase {
                TouchPhase::Moved => {
                    if !armed && drag.travel >= TAKE_BACK { haptics::play(Haptic::Selection); }
                    self.queue_swipe = Some(drag);
                }
                TouchPhase::Ended if drag.travel >= TAKE_BACK => self.take_back(drag.source, cx),
                _ => {}
            }
        }
        cx.notify();
        true
    }

    fn draft_available(&self, cx: &App) -> bool {
        self.composer.read(cx).text().is_empty() && !self.attaching_media()
            && self.auto_send.is_none() && self.waking_draft.is_none()
            && !self.voice.starting && self.voice.recording.is_none() && !self.voice.busy
            && self.unreserved_attachments().is_empty()
    }

    fn take_back(&mut self, source: Source, cx: &mut Context<Self>) {
        if !self.draft_available(cx) || self.session.has_recalled_prompt()
            || (self.voice.sending() && !matches!(source, Source::Voice(_))) {
            self.toast("Finish your draft before taking a message back.");
            return;
        }
        let prompt = match source {
            Source::Cloud(id) if self.offline => self.session.take_unsent_prompt(id),
            Source::Cloud(id) => {
                if let Some(link) = &self.connection && self.session.can_recall_now(id, link) {
                    if let Some(prompt) = self.session.take_waiting_interrupt(id, link) {
                        Some(prompt)
                    } else if self.session.request_recall(id, link) {
                        // Only the exact SDK receipt can authorize restoration.
                        return;
                    } else { None }
                } else { None }
            }
            Source::Computer(id) => self.take_queued_post(id),
            Source::Voice(id) => {
                if self.take_queued_voice(id) {
                    self.restore_recalled_prompt(cx);
                    return;
                }
                None
            }
        };
        if let Some((text, images)) = prompt {
            self.put_back(text, images, cx);
        } else {
            self.toast("This message is no longer waiting.");
        }
    }

    fn put_back(&mut self, text: String, images: Vec<SessionImage>, cx: &mut Context<Self>) {
        // A Stop press can still be down when an SDK receipt turns that
        // very same control into Send. Its eventual lift must not resubmit.
        self.feel.recalled_at = Some(std::time::Instant::now());
        self.attach.pending.extend(images);
        self.attach.menu = false;
        self.composer.update(cx, |draft, cx| draft.set_text(text, cx));
        haptics::play(Haptic::Light);
        cx.notify();
    }

    /// Rejection is terminal, not an uncertain receipt. Restore only after a
    /// deliberate tap, and never merge it into a newer draft or auto-send it.
    pub(super) fn edit_rejected_prompt(
        &self, id: u64, reason: &'static str, active: bool, t: &Theme, cx: &mut Context<Self>,
    ) -> AnyElement {
        let tab = self.active_tab;
        let generation = self.auth_generation;
        let owner = self.session.session_id.clone();
        let title = match reason {
            jcode_mobile_core::LOGIN_REFRESH_FAILED => "Not sent: sign-in failed",
            jcode_mobile_core::VIDEO_UNSUPPORTED | jcode_mobile_core::connection::VIDEO_PREVIEW_FAILED =>
                "Not sent: unreadable video",
            _ => "Not sent",
        };
        div().id(("edit-rejected", id)).debug_selector(move || format!("edit-rejected-{id}"))
            .pl(px(8.)).min_h(px(44.)).flex().items_center().gap(px(10.))
            .child(label(title, t.warning, 12.).min_w_0())
            .child(label("Edit", t.text_strong, 13.).flex_none().underline())
            .when(active, |row| row.a11y_button(format!("{title}. Edit message")).cursor_pointer()
                .on_click(cx.listener(move |app, _, _, cx| {
                    cx.stop_propagation();
                    if tab != app.active_tab || generation != app.auth_generation
                        || owner != app.session.session_id || app.is_local_chat() || !app.camera_unobstructed()
                    { return; }
                    if !app.draft_available(cx) || app.session.has_recalled_prompt() || app.voice.sending() {
                        app.toast("Finish your draft before editing this message.");
                        cx.notify();
                        return;
                    }
                    if let Some((text, images)) = app.session.take_rejected_prompt(id) {
                        app.put_back(text, images, cx);
                    }
                })))
            .into_any_element()
    }

    pub(super) fn restore_recalled_prompt(&mut self, cx: &mut Context<Self>) {
        if self.session.has_recalled_prompt() && !self.voice.sending() && self.draft_available(cx)
            && let Some((text, images)) = self.session.take_recalled_prompt() {
            self.put_back(text, images, cx);
        }
    }

    /// If typing or a picker won the race with the server, keep the returned
    /// prompt separate. Never replace, concatenate or auto-send a newer draft.
    pub(super) fn recalled_control(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let ready = self.draft_available(cx) && !self.voice.sending();
        let title = if ready { "Restore message" }
            else if self.voice.sending() { "Message saved. Finishing voice…" }
            else { "Message saved. Finish this draft first." };
        let tab = self.active_tab;
        outline_button("restore-queued-message", title, ready, t).a11y_button(title)
            .when(ready, |d| d.on_click(cx.listener(move |app, _, _, cx| {
                if tab == app.active_tab { app.restore_recalled_prompt(cx); }
            }))).into_any_element()
    }
}
