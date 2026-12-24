//! iOS feel for the root view: left-edge swipe back from Settings (and the
//! model sheet), sheet drag-to-dismiss with rubber band, pull to reconnect on
//! the transcript, long-press context menus on messages and tabs (selection,
//! fork, fresh sessions, and closing a tab), and the haptics that go
//! with them. Physics live in `crate::gestures`; this file wires them to
//! GPUI events (mouse in the Linux preview, touch drag / long press / pan on
//! the phone) and renders the animated chrome.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

// Only an immediate return across STOP is an undo. A quick lift still sends.
const VOICE_UNDO_WINDOW: Duration = Duration::from_millis(500);

const TOAST_FADE_IN: Duration = Duration::from_millis(150);
const TOAST_FADE_AT: Duration = Duration::from_millis(1300);
const TOAST_DURATION: Duration = Duration::from_millis(1600);

fn toast_opacity(age: Duration) -> f32 {
    (age.as_secs_f32() / TOAST_FADE_IN.as_secs_f32()).min(1.)
        * (TOAST_DURATION.saturating_sub(age).as_secs_f32() / (TOAST_DURATION - TOAST_FADE_AT).as_secs_f32()).min(1.)
}

use gpui::{
    AnyElement, Bounds, Context, DispatchPhase, Entity, LongPressEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollWheelEvent, TouchDragEvent,
    TouchPhase, Window, canvas, div, prelude::*, px,
};
use jcode_mobile_core::{ConnectionPhase, Request};

use super::{MobileApp, Screen, SessionShortcut, a11y::A11yExt as _, label};
use crate::gestures::{Action, Gestures, Scene, Target};
use crate::haptics::{self, Haptic};
use crate::ink_border::InkBorder;
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::Theme;

#[path = "doom_scroll.rs"]
mod doom_scroll;

#[cfg(test)]
#[path = "voice_controls_tests.rs"]
mod voice_controls_tests;

#[cfg(test)]
#[path = "voice_motion_tests.rs"]
mod voice_motion_tests;

#[cfg(test)]
#[path = "overlay_coverage.rs"]
pub(super) mod overlay_coverage;

#[cfg(test)]
#[path = "android_navigation_tests.rs"]
mod android_navigation_tests;

#[derive(Default)]
struct Recorded {
    screen: Option<Bounds<Pixels>>,
    sheet: Option<Bounds<Pixels>>,
    transcript: Option<Bounds<Pixels>>,
    /// Stationary panel height and its active chat's displacement.
    review_panel: (f32, Point<Pixels>),
    /// The composer's input line: the only place a voice swipe may start.
    composer: Option<Bounds<Pixels>>,
    hits: Vec<(Target, Bounds<Pixels>)>,
}

struct MsgMenu {
    tab: u64,
    entry: Option<u64>,
    at: Point<Pixels>,
    closing: bool,
}

#[derive(Default)]
pub(super) struct Feel {
    pub g: Gestures,
    pub voice_gesture: crate::voice_gesture::VoiceGesture,
    /// A press begun before a different draft appeared is not its Send tap.
    pub(super) recalled_at: Option<Instant>,
    pub voice_wheel_at: Option<Instant>,
    voice_phased: bool,
    pub(super) voice_pan_ended: bool,
    /// Pan origin until claimed, then the last actual finger position.
    voice_pan_at: Option<Point<Pixels>>,
    /// An unclaimed, axis-locked composer pan. No mic setup until takeover.
    voice_turn_since: Option<Instant>,
    rec: Rc<RefCell<Recorded>>,
    menu: Option<MsgMenu>,
    doom_scroll: Option<doom_scroll::Review>,
    // Lazy Cloud tabs have no event pump yet. Only live catalogs can mark
    // them busy, never the disk cache. Cleared with the account workspace.
    review_busy_cloud: std::collections::HashSet<String>,
    temporary_backlog: std::collections::HashSet<(u64, u64)>,
    /// Tab and next GPUI click count for a pair of unclaimed transcript taps.
    transcript_tap: Option<(u64, usize)>,
    menu_anim: f32,
    rename: Option<(u64, Entity<TextInput>)>,
    selection: Option<Entity<TextInput>>,
    focus_rename: bool,
    blur_rename: bool,
    toast: Option<(String, Instant)>,
    last: Option<Instant>,
    voice_frame_at: Option<Instant>,
    voice_rest: f32,
    /// Ignore the tail of an undone swipe. Earlier sends still own their cards,
    /// but must not spring the microphone back up under the input line.
    voice_retracted: bool,
}

fn f(p: Pixels) -> f32 {
    f32::from(p)
}

/// Invisible absolute layer that records its bounds each frame.
fn recorder(
    rec: Rc<RefCell<Recorded>>,
    put: fn(&mut Recorded, Bounds<Pixels>),
) -> impl IntoElement {
    canvas(
        move |b, _, _| put(&mut rec.borrow_mut(), b),
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

impl MobileApp {
    pub(super) fn has_tab_interaction(&self) -> bool {
        self.attach.viewer.is_some()
            || self.feel.menu.is_some()
            || self.synced.shortcut_sheet.is_some()
            || self.feel.rename.is_some()
            || self.feel.selection.is_some()
            || self.feel.g.tab_scrub().is_some()
            || self.feel.voice_gesture.active()
            || self.tab_hold.is_some()
            || self.tab_menu.is_some()
            || self.swipe_engaged()
    }

    /// Android's back key dismisses the most local surface before navigating.
    /// Return false only at the root so the OS can leave the activity.
    pub(super) fn system_back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.attach.viewer.take().is_some() {
            cx.notify();
            return true;
        }
        if self.attach.menu && self.camera_unobstructed() && !self.has_tab_interaction() {
            self.dismiss_attach_menu();
            cx.notify();
            return true;
        }
        if self.focused_text_input(window, cx).is_some() || self.keyboard_up {
            window.blur(cx);
            window.dismiss_virtual_keyboard();
        } else if self.feel.selection.take().is_some() || self.feel.rename.take().is_some() {
            window.blur(cx);
        } else if self.synced.shortcut_sheet.take().is_some() {
            window.blur(cx);
        } else if self.feel.menu.is_some() {
            self.close_menu(cx);
        } else if self.tab_menu.take().is_some() {
            self.tab_hold = None;
        } else if self.map.visible() {
            self.map.set_open(false);
        } else if self.git_info.open {
            self.git_info.open = false;
        } else if self.dir_picker {
            self.dir_picker = false;
        } else if self.model_picker {
            self.feel_close_sheet();
        } else if self.drawer_open {
            self.close_drawer(cx);
        } else if self.screen == Screen::Settings {
            self.feel_back();
        } else if self.screen == Screen::Chat && self.doom_scrolling() {
            self.set_doom_scroll(false, cx);
        } else if self.browser_login.is_some() {
            self.invalidate_auth();
            self.signing_in = false;
        } else if self.login_token.take().is_some() {
            self.invalidate_auth();
            self.code.update(cx, |input, cx| input.set_text("", cx));
            self.signing_in = false;
        } else {
            return false;
        }
        cx.notify();
        true
    }

    fn apply_voice_gesture(
        &mut self,
        actions: Vec<crate::voice_gesture::Action>,
        cx: &mut Context<Self>,
    ) {
        use crate::voice_gesture::Action as VoiceAction;
        for action in actions {
            match action {
                VoiceAction::Start => {
                    self.start_overscroll_voice(cx);
                    haptics::play(Haptic::Light);
                }
                VoiceAction::Reverse if self.voice.auto_send
                    && self.voice.began.is_some_and(|at| at.elapsed() <= VOICE_UNDO_WINDOW) =>
                {
                    self.discard_voice_capture(cx);
                    self.feel.voice_gesture.reset();
                    self.feel.voice_retracted = true;
                    haptics::play(Haptic::Light);
                }
                VoiceAction::Reverse | VoiceAction::Finish => {
                    haptics::play(Haptic::Light);
                    self.finish_overscroll_voice(cx);
                }
                VoiceAction::Cancel => self.cancel_voice_animated(cx),
            }
        }
        if !self.feel.voice_gesture.held() {
            // Also covers a shallow lift and the unphased wheel idle fallback.
            self.voice.preparation = None;
        }
        cx.notify();
    }

    /// Voice starts only from a swipe up that began on the input line, so
    /// scrolling the transcript never opens dictation.
    fn voice_pan_on_composer(&self, event: &ScrollWheelEvent) -> bool {
        let start = self.feel.voice_pan_at.unwrap_or(event.position);
        self.feel
            .rec
            .borrow()
            .composer
            .is_some_and(|b| b.contains(&start))
    }

    /// Records the composer input line's bounds for `voice_pan_on_composer`.
    pub(super) fn composer_recorder(&self) -> impl IntoElement {
        recorder(self.feel.rec.clone(), |r, b| r.composer = Some(b))
    }

    /// Left edge and width of the screen in window coordinates, once laid out.
    pub(super) fn screen_span(&self) -> Option<(f32, f32)> {
        self.feel
            .rec
            .borrow()
            .screen
            .map(|b| (f(b.origin.x), f(b.size.width)))
    }

    /// A pan that began on the composer's input line, with the chat in front.
    pub(super) fn pan_opens_camera(&self, at: Point<Pixels>) -> bool {
        let start = self.pan_origin.unwrap_or(at);
        self.account.is_some()
            && self.scene().menus
            && !self.feel.voice_gesture.active()
            && self
                .feel
                .rec
                .borrow()
                .composer
                .is_some_and(|b| b.contains(&start))
    }

    /// The empty editor should only invite a pull where a new pan can start one.
    fn can_pull_to_talk(&self) -> bool {
        cfg!(any(
            target_os = "ios",
            target_os = "android",
            target_os = "linux"
        )) && self.scene_allows_voice()
            && self.scene().menus
            && self.feel.g.refreshing.is_none()
    }

    pub(super) fn show_voice_hint(&self) -> bool {
        self.can_pull_to_talk()
            && !self.attach.menu
            && !self.attach.camera
            && !self.voice.sending()
            && !self.voice.has_error()
            && self.feel.voice_wheel_at.is_none()
            && !self.feel.voice_gesture.active()
            && self.feel.voice_gesture.pull <= 0.5
    }

    fn voice_pan_eligible(&self, event: &ScrollWheelEvent) -> bool {
        self.can_pull_to_talk()
            && !matches!(event.touch_phase, TouchPhase::Ended | TouchPhase::Cancelled)
            && !self.feel.voice_pan_ended
            && self.voice_pan_on_composer(event)
    }

    fn voice_wheel_eligible(&self, event: &ScrollWheelEvent) -> bool {
        let delta = event.delta.pixel_delta(px(20.));
        delta.y < px(0.) && delta.y.abs() >= delta.x.abs() && self.voice_pan_eligible(event)
    }

    /// GPUI locks to the first pan axis. A little horizontal drift can zero
    /// every later Y delta. Only recover a genuine, uncommitted composer pan
    /// once the finger itself has travelled the full distance to START.
    fn voice_turn_eligible(&self, event: &ScrollWheelEvent, cx: &Context<Self>) -> bool {
        if self.feel.voice_turn_since.is_none() || event.touch_phase != TouchPhase::Moved
            || event.delta.pixel_delta(px(20.)).y != px(0.)
            || self.feel.voice_pan_at != Some(event.position)
            || self.pan_origin != Some(event.position) || !self.swipe.finger_down()
            || self.swipe.active || self.swipe.spent() || self.pull_opens_drawer(event.position)
            || self.attach.camera || self.attach.menu
        {
            return false;
        }
        let Some(travel) = cx.try_global::<crate::platform::PanInput>()
            .and_then(|input| input.unclaimed_touch_from(event.position)) else { return false };
        travel.x.abs() < px(crate::swipe::LOCK)
            && -f(travel.y) >= crate::voice_gesture::VoiceGesture::start_travel()
            && self.voice_pan_eligible(event)
    }

    /// Capture only the deliberate overscroll, not ordinary scrolling or the
    /// post-release fling. GPUI ends a touch pan here before any momentum,
    /// not in TouchDragEvent. Explicit touch phases never use an idle timeout.
    fn feel_voice_wheel(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) -> bool {
        if event.touch_phase == TouchPhase::Started {
            self.feel.voice_pan_at = Some(event.position);
            self.feel.voice_pan_ended = false;
            self.feel.voice_phased = true;
            self.feel.voice_turn_since = (event.delta.pixel_delta(px(20.)).y == px(0.)
                && !self.attach.camera && !self.attach.menu && self.voice_pan_eligible(event))
                .then(Instant::now);
            // A new touch can supersede a canceled pan whose lift was lost.
            if self.feel.voice_retracted {
                self.feel.voice_wheel_at = None;
            }
        }
        let tracking = self.feel.voice_wheel_at.is_some();
        let mut turned_from = None;
        if !tracking && !self.voice_wheel_eligible(event) {
            if !self.voice_turn_eligible(event, cx) {
                if matches!(event.touch_phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                    self.feel.voice_pan_ended = true;
                    self.feel.voice_pan_at = None;
                    self.feel.voice_turn_since = None;
                }
                return false;
            }
            turned_from = self.feel.voice_turn_since.take();
            self.cancel_panel_swipe(); // Clear any tiny neighbor peek before taking the pan.
        }
        let now = Instant::now();
        // A mic pull is not a fling. GPUI can fold the entire return delta
        // into momentum on a fast lift. Use the actual finger, including that
        // last point. PanInput cancels the underlying scroll on a real lift.
        use crate::platform::PanInput;
        let mut phase = event.touch_phase;
        let dy = if let Some((raw, at)) = cx.try_global::<PanInput>().and_then(PanInput::free_pan) {
            if raw == TouchPhase::Ended {
                phase = TouchPhase::Ended;
            }
            let last = self.feel.voice_pan_at.replace(at).unwrap_or(event.position);
            f(at.y - last.y)
        } else {
            f(event.delta.pixel_delta(px(20.)).y)
        };
        let ended = phase == TouchPhase::Ended;
        if ended || phase == TouchPhase::Cancelled {
            self.feel.voice_pan_ended = true;
            self.feel.voice_pan_at = None;
        }
        if phase == TouchPhase::Cancelled {
            if self.feel.voice_retracted {
                self.feel.voice_wheel_at = None;
            } else {
                self.cancel_voice_animated(cx);
                cx.notify();
            }
            return true;
        }
        let dt = self
            .feel
            .voice_wheel_at
            .map_or(0., |at| now.duration_since(at).as_secs_f32());
        if !tracking {
            self.feel.voice_retracted = false;
            // The composer owns the entire pull. Reading position and live
            // follow belong to the transcript, even while it is streaming.
            self.feel.g.cancel();
            // Keep a settling displacement when the finger grabs it again.
            self.feel.voice_gesture.dismiss();
        }
        if !tracking || ended {
            self.feel.voice_frame_at = Some(now);
        }
        self.feel.voice_wheel_at = if ended { None } else { Some(now) };
        if self.feel.voice_retracted {
            return true;
        }
        // Overlap inactive recorder setup with the upward travel, never with a
        // mere tap, transcript scroll, momentum, or the return stroke.
        if dy < 0.
            && !ended
            && self.voice.preparation.is_none()
            && (!tracking
                || (self.feel.voice_gesture.state == crate::voice_gesture::State::Pulling
                    && self.scene_allows_voice()))
        {
            self.voice.preparation = Some(crate::voice_capture::Preparation::for_pull(
                turned_from.unwrap_or(now), self.dictation_mic(),
            ));
        }
        let actions = self.feel.voice_gesture.feed_timed(dy, ended, dt);
        if actions.contains(&crate::voice_gesture::Action::Start)
            && let Some(preparation) = &mut self.voice.preparation
        {
            // Include setup even when a single event crosses START.
            preparation.reached_start(now);
        }
        self.apply_voice_gesture(actions, cx);
        true
    }

    pub(super) fn focused_rename_input(
        &self,
        window: &Window,
        cx: &gpui::App,
    ) -> Option<Entity<TextInput>> {
        self.feel
            .rename
            .as_ref()
            .map(|(_, input)| input)
            .filter(|input| input.read(cx).is_focused(window))
            .cloned()
    }

    fn scene(&self) -> Scene {
        let chat = self.screen == Screen::Chat;
        // The start screen's suggestions scroll inside the pull area: a drag
        // down must scroll them back before it can become a pull.
        let at_top = f(self.transcript_scroll.offset().y) >= -0.5
            && !(self.suggestions_shown && f(self.suggestions_scroll.offset().y) < -0.5);
        // The pinch-out session map covers the chat and owns every touch.
        let map = self.map.visible();
        // The sidebar is modal while visible, including while it slides. The
        // window-level gesture stack sees input in the capture phase, before the
        // drawer can stop it, so gate the transcript's pull-to-refresh and
        // message long-press here. Otherwise a downward pan over the sidebar
        // with the chat at its top drags the transcript beneath it.
        let drawer = self.drawer_open || self.drawer_t > 0. || self.drawer_pull.is_some();
        Scene {
            pushed: self.screen == Screen::Settings,
            sheet_open: self.model_picker && chat,
            at_top: at_top && !self.doom_scrolling() && !self.dir_picker
                && self.synced.shortcut_sheet.is_none() && !drawer && !map,
            // Voice has its own press-and-release lifecycle, separate from reconnect.
            dictate: false,
            menus: chat
                && !drawer
                && !map
                && self.attach.viewer.is_none()
                && !self.git_info.open
                && !self.model_picker
                && !self.dir_picker
                && self.tab_menu.is_none()
                && self.synced.shortcut_sheet.is_none()
                && self.feel.menu.is_none()
                && self.feel.selection.is_none()
                && self.feel.rename.is_none(),
        }
    }

    pub(super) fn html_unobstructed(&self) -> bool {
        self.scene().menus
            && !self.swipe.dragging()
            && self.attach.viewer.is_none()
            && !self.attach.menu && !self.attach.camera
            && !self.feel.voice_gesture.active() && self.feel.voice_wheel_at.is_none()
            && !self.voice.starting && self.voice.recording.is_none()
    }

    fn sync_gestures(&mut self) {
        let scene = self.scene();
        let r = self.feel.rec.borrow();
        let g = &mut self.feel.g;
        if let Some(s) = r.screen {
            g.screen = s;
        }
        g.sheet = r.sheet;
        g.transcript = r.transcript;
        let clip = r.transcript;
        g.hits = r
            .hits
            .iter()
            .filter(|(t, b)| match t {
                // Messages scrolled under the header are not pressable.
                Target::Transcript(_) => {
                    clip.is_some_and(|c| c.contains(&b.center()) || c.intersects(b))
                }
                Target::Tab(_) => true,
            })
            .map(|(t, b)| {
                let b = match (t, clip) {
                    (Target::Transcript(_), Some(c)) => b.intersect(&c),
                    _ => *b,
                };
                (*t, b)
            })
            .collect();
        g.set_scene(scene);
    }

    /// Haptic for a sent message (call from send paths).
    pub(super) fn feel_sent(&self) {
        haptics::play(Haptic::Light);
    }

    /// Wrap one transcript entry so long press / right click finds it.
    pub(super) fn feel_hit(&self, entry: u64, el: AnyElement) -> AnyElement {
        let rec = self.feel.rec.clone();
        let pressed =
            matches!(&self.feel.menu, Some(m) if m.entry == Some(entry) && !m.closing);
        div()
            .relative()
            .child(el)
            .when(pressed, |d| d.opacity(0.75))
            .child(
                canvas(
                    move |b, _, _| rec.borrow_mut().hits.push((Target::Transcript(Some(entry)), b)),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }

    /// GPUI may synthesize both mouse events on lift. Until it resolves a
    /// tap or captures a scrub, keep the last painted hit under the finger.
    pub(super) fn pressing_tab(&self, cx: &Context<Self>) -> bool {
        use crate::platform::PanInput;
        self.feel.g.tab_scrub().is_none()
            && cx.try_global::<PanInput>().and_then(PanInput::press_origin).is_some_and(|at| {
                self.feel.rec.borrow().hits.iter().any(|(target, bounds)| {
                    matches!(target, Target::Tab(_)) && bounds.contains(&at)
                })
            })
    }

    /// Recorder for a tab (add as a child of the tab element).
    pub(super) fn feel_tab_hit(&self, id: u64) -> impl IntoElement {
        let rec = self.feel.rec.clone();
        canvas(
            move |b, window, _| {
                let clip = window.content_mask().bounds;
                if b.intersects(&clip) {
                    rec.borrow_mut().hits.push((Target::Tab(id), b.intersect(&clip)));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// Recorder for the model sheet panel.
    pub(super) fn feel_sheet_recorder(&self) -> impl IntoElement {
        recorder(self.feel.rec.clone(), |r, b| r.sheet = Some(b))
    }

    /// Sheet panel offsets: (top, left, extra bottom padding for rubber band).
    pub(super) fn feel_sheet_offsets(&self) -> (f32, f32, f32) {
        let y = self.feel.g.sheet_y;
        (y.max(0.), self.feel.g.edge_x, (-y).max(0.))
    }

    pub(super) fn feel_backdrop(&self) -> f32 {
        0.5 * self.feel.g.sheet_presence()
    }

    /// Animated sheet close (backdrop tap, model picked).
    pub(super) fn feel_close_sheet(&mut self) {
        self.feel.g.begin_dismiss_sheet();
    }

    /// Animated pop from Settings ("‹ back").
    pub(super) fn feel_back(&mut self) {
        self.feel.g.begin_back();
    }

    /// The pull indicator owns connection feedback until it has settled away.
    pub(super) fn feel_reconnect_visible(&self) -> bool {
        self.feel.g.refreshing.is_some() || (self.feel.g.pull > 0.5 && !self.feel.g.dictate_pull)
    }

    /// The transcript area (empty or not): records bounds for pull to refresh,
    /// shifts content down while pulling and shows the refresh indicator.
    pub(super) fn feel_transcript(&self, body: AnyElement, t: &Theme, underpaint: bool) -> AnyElement {
        let pull = self.feel.g.pull;
        let dictate = self.feel.g.dictate_pull;
        let refreshing = self.feel.g.refreshing.is_some();
        let armed = pull >= crate::gestures::PULL_TRIGGER || refreshing;
        let show = pull > 0.5 || refreshing;
        let progress = (pull / crate::gestures::PULL_TRIGGER).clamp(0., 1.);
        let finished = refreshing && self.session.phase == ConnectionPhase::Connected;
        let diagnosis = (show && !dictate).then(|| self.link_notice(self.active_tab, &self.session))
            .flatten().filter(|issue| self.phone_offline()
                || refreshing && issue.kind != super::connection_feedback::Kind::Connecting)
            .map(|issue| issue.compact_title(22));
        let voice_visible = self.feel.voice_gesture.active() || self.feel.voice_gesture.pull > 0.5;
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when(!underpaint || show, |d| d.overflow_hidden())
            .child(recorder(self.feel.rec.clone(), |r, b| {
                r.transcript = Some(b)
            }))
            .when(show, |d| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px((pull - 34.).max(0.) / 2.))
                        .when(dictate, |d| {
                            d.top_auto().bottom(px((pull - 34.).max(0.) / 2.))
                        })
                        .h(px(34.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(6.))
                        .opacity(progress)
                        .child(
                            div()
                                .size(px(26.))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(crate::ink_border::ink_spinner(22., t.text)),
                        )
                        .child(label(
                            (if dictate && armed {
                                "Release to dictate"
                            } else if dictate {
                                "Scroll past latest to dictate"
                            } else if let Some(status) = diagnosis.as_deref() {
                                status
                            } else if finished {
                                "Connected"
                            } else if refreshing
                                && matches!(self.session.phase, ConnectionPhase::Failed { .. })
                            {
                                if self.is_local_chat() { "Computer sync failed" } else { "Cloud connection failed" }
                            } else if refreshing {
                                "Reconnecting…"
                            } else if armed {
                                "Release to reconnect"
                            } else {
                                "Pull to reconnect"
                            }).to_owned(),
                            t.text_muted,
                            11.,
                        )),
                )
            })
            .child(
                div()
                    .relative()
                    .top(px(if voice_visible {
                        0.
                    } else if dictate {
                        -pull
                    } else {
                        pull
                    }))
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(body),
            )
            .into_any_element()
    }

    fn can_stop_overscroll_voice(&self) -> bool {
        self.voice.auto_send
            && !self.voice.stop_requested
            && (self.voice.starting || self.voice.recording.is_some())
    }

    /// Reveal the mic beyond the entire chat surface, including the input line.
    /// Translate instead of resizing so scroll layout and anchoring stay stable.
    pub(super) fn feel_voice_surface(
        &self,
        content: AnyElement,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::voice_visual::{self, Phase};
        let pull = self.feel.voice_gesture.pull;
        let visible = self.feel.voice_gesture.active()
            || pull > 0.5
            || (self.voice.sending() && !self.feel.voice_retracted)
            || (self.voice.auto_send && (self.voice.busy || self.voice.recording.is_some()));
        let phase = if self.voice.draft_only() {
            Phase::DeviceDraft
        } else if self.voice.auto_send && self.voice.starting {
            Phase::Preparing
        } else if self.voice.auto_send && self.voice.busy {
            Phase::Transcribing
        } else if self.voice.auto_send && self.voice.recording.is_some() {
            // A running native queue can precede the first actual input.
            if self.voice.levels().is_empty() { Phase::AwaitingInput } else { Phase::Recording }
        } else if self.voice.has_error() {
            Phase::Error
        } else if self.voice.sending() && !self.feel.voice_gesture.held() {
            Phase::Transcribing
        } else {
            Phase::Pulling
        };
        let height = if visible {
            voice_visual::reveal_height(pull, phase)
        } else {
            0.
        };
        let elapsed = self.voice.began.map_or(0., |at| at.elapsed().as_secs_f32());
        // On paper the accent and live inks are identical. Use the existing
        // side slot so a quiet, running mic is distinguishable from setup.
        let note = match phase {
            Phase::DeviceDraft => Some(("Draft only", "Draft", t.warning, "voice-draft-only")),
            Phase::Preparing | Phase::AwaitingInput if !self.voice.stop_requested => {
                Some(("Starting…", "Wait…", t.text_secondary, "voice-starting"))
            }
            _ => None,
        };
        let indicator = voice_visual::render_live(
            pull,
            phase,
            elapsed,
            crate::system::reduce_motion(),
            t,
            self.voice.levels(),
        );
        let indicator =
            if self.can_stop_overscroll_voice() {
                div()
                    .id("stop-dictation")
                    .debug_selector(|| "stop-dictation".into())
                    .role(gpui::Role::Button)
                    .aria_label(if phase == Phase::DeviceDraft {
                        "On-device draft. Release or tap microphone to review, not send".to_string()
                    } else {
                        format!("{}. Release or tap microphone to stop and send", phase.label())
                    })
                    .w(px(voice_visual::LIVE_WIDTH))
                    .h_full()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        // The finger may already have lifted since the last draw.
                        if !this.can_stop_overscroll_voice() {
                            return;
                        }
                        this.feel.voice_gesture.dismiss();
                        this.feel.voice_frame_at = Some(Instant::now());
                        this.feel.voice_wheel_at = None;
                        this.feel.voice_pan_ended = true;
                        this.feel.voice_pan_at = None;
                        this.finish_overscroll_voice(cx);
                    }))
                    .child(indicator)
                    .into_any_element()
            } else {
                indicator
            };
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .child(div().relative().top(px(-height)).size_full().child(content))
            .when(visible, |d| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(height))
                        .flex()
                        .justify_center()
                        .when(note.is_some(), |d| d.child(div().flex_1().min_w_0()))
                        .child(indicator)
                        .when_some(note, |d, (full, short, ink, selector)| {
                            let text = if crate::system::text_scale() > 1.15 { short } else { full };
                            d.child(div().flex_1().min_w_0().flex().items_center()
                                .child(label(text, ink, 10.5).ml(px(8.))
                                    .debug_selector(move || selector.into())))
                        }),
                )
            })
            .into_any_element()
    }

    fn feel_apply(&mut self, a: Action, window: &mut Window, cx: &mut Context<Self>) {
        match a {
            Action::Back => {
                self.screen = if self.account.is_some() {
                    Screen::Chat
                } else {
                    Screen::SignIn
                };
            }
            Action::DismissSheet => self.model_picker = false,
            Action::Refresh => self.reconnect(cx),
            Action::Dictate => self.start_overscroll_voice(cx),
            Action::Menu(Target::Transcript(entry), at) => {
                self.feel.transcript_tap = None;
                self.feel.menu = Some(MsgMenu {
                    tab: self.active_tab,
                    entry,
                    at,
                    closing: false,
                });
                self.feel.menu_anim = 0.;
            }
            Action::Menu(Target::Tab(id), _) => {
                self.tab_hold = None;
                self.tab_menu = Some(id);
            }
        }
        let _ = window;
        cx.notify();
    }

    pub(super) fn feel_voice_motion_changed(&mut self) {
        self.feel.voice_frame_at = Some(Instant::now());
    }

    /// A single continuous displacement owns the reveal. Async capture changes
    /// retarget its spring, never impose a different minimum in the renderer.
    fn step_voice_motion(&mut self, dt: f32, reduce_motion: bool) -> bool {
        let rest = if self.feel.voice_gesture.held() || self.feel.voice_retracted {
            0.
        } else if (self.voice.auto_send && self.voice.busy) || self.voice.sending() {
            crate::voice_visual::PROCESSING_REST
        } else {
            0.
        };
        let retargeted = self.feel.voice_rest != rest;
        self.feel.voice_rest = rest;
        self.feel.voice_gesture.rest_at(rest);
        if reduce_motion {
            self.feel.voice_gesture.snap_to_target();
            false
        } else {
            self.feel
                .voice_gesture
                .tick(if retargeted { 0. } else { dt })
        }
    }

    /// Run before render_chat, so the last settling step is painted too. Advancing
    /// after building body would leave the displayed chat one frame behind state.
    pub(super) fn feel_prepare_voice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let dt = self
            .feel
            .voice_frame_at
            .map_or(0., |at| now.duration_since(at).as_secs_f32());
        self.feel.voice_frame_at = Some(now);
        if (self.feel.voice_gesture.active() || self.voice.auto_send) && !self.scene().menus {
            self.cancel_voice(cx);
        }
        let wheel_timer = !self.feel.voice_phased && self.feel.voice_wheel_at.is_some();
        if wheel_timer
            && self
                .feel
                .voice_wheel_at
                .is_some_and(|at| now.duration_since(at).as_secs_f32() > 0.18)
        {
            self.feel.voice_wheel_at = None;
            let actions = self.feel.voice_gesture.release();
            self.apply_voice_gesture(actions, cx);
        }
        // Held input redraws on input events. Capture callbacks redraw on state
        // changes. A settled mic must not rebuild the entire transcript at 120 Hz.
        if self.step_voice_motion(dt, crate::system::reduce_motion())
            || (wheel_timer && self.feel.voice_wheel_at.is_some())
        {
            window.request_animation_frame();
        }
    }

    /// Per-frame: advance gestures, run finished actions, and wrap `body`
    /// with the edge-swipe stack and overlays. Call with the screen body.
    pub(super) fn feel_wrap(
        &mut self,
        body: AnyElement,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.sync_gestures();
        {
            let mut r = self.feel.rec.borrow_mut();
            r.hits.clear();
            r.sheet = None;
            r.transcript = None;
            r.composer = None;
        }
        if self.feel.g.refreshing.is_some() {
            match self.session.phase {
                ConnectionPhase::Connected | ConnectionPhase::Failed { .. } => {
                    self.feel.g.refresh_done()
                }
                _ => {}
            }
        }
        let (actions, mut anim) = self.feel.g.tick(self.scene());
        for a in actions {
            self.feel_apply(a, window, cx);
        }
        let now = Instant::now();
        let dt = self
            .feel
            .last
            .map_or(0., |l| now.duration_since(l).as_secs_f32().min(0.05));
        self.feel.last = Some(now);
        let menu_target = match &self.feel.menu {
            Some(m) if !m.closing => 1.,
            _ => 0.,
        };
        self.feel.menu_anim =
            crate::gestures::approach(self.feel.menu_anim * 100., menu_target * 100., dt, 22.)
                / 100.;
        if self.feel.menu_anim * 100. != menu_target * 100. {
            anim = true;
        } else if menu_target == 0. {
            self.feel.menu = None;
        }
        if self
            .feel
            .toast
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() >= TOAST_DURATION)
        {
            self.feel.toast = None;
        }
        if self.feel.toast.is_some() || self.feel.g.refreshing.is_some() {
            anim = true;
        }
        if std::mem::take(&mut self.feel.blur_rename) {
            window.blur(cx);
            window.dismiss_virtual_keyboard();
            cx.notify();
        }
        if std::mem::take(&mut self.feel.focus_rename)
            && let Some((_, input)) = &self.feel.rename
        {
            use gpui::Focusable as _;
            window.focus(&input.focus_handle(cx), cx);
        }
        if anim {
            window.request_animation_frame();
        }

        let w = self.feel.g.screen.size.width;
        let w = if f(w) > 1. {
            f(w)
        } else {
            self.screen_width(window)
        };
        let edge = self.feel.g.edge_x;
        let body = if self.screen == Screen::Settings && edge > 0.5 {
            // Previous screen peeks in underneath with a parallax shift.
            let under = self.render_chat(t, window, cx);
            let frac = (edge / w).clamp(0., 1.);
            div()
                .relative()
                .size_full()
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .w(px(w))
                        .left(px(-(1. - frac) * w * 0.3))
                        .child(under),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(gpui::black().opacity(0.3 * (1. - frac))),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .w(px(w))
                        .left(px(edge))
                        .bg(t.background)
                        .shadow_lg()
                        .child(body),
                )
                .into_any_element()
        } else {
            body
        };

        let this = cx.entity().downgrade();
        let listen = canvas(
            {
                let rec = self.feel.rec.clone();
                move |b, _, _| rec.borrow_mut().screen = Some(b)
            },
            move |_, _, window, _| {
                let h = this.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let (p, b) = (e.position, e.button);
                    h.update(cx, |this, cx| {
                        if e.click_count == 1 || b != MouseButton::Left {
                            this.feel.transcript_tap = None;
                        }
                        if this.git_info.open || this.synced.shortcut_sheet.is_some() {
                            return;
                        }
                        this.sync_gestures();
                        match b {
                            MouseButton::Left => this.feel.g.down(p, false),
                            MouseButton::Right => {
                                if let Some(a) = this.feel.g.right_click(p) {
                                    this.feel_apply(a, window, cx);
                                }
                            }
                            _ => {}
                        }
                        cx.notify();
                    })
                    .ok();
                });
                let h = this.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture
                        || e.pressed_button != Some(MouseButton::Left)
                    {
                        return;
                    }
                    let p = e.position;
                    let active = h
                        .update(cx, |this, cx| {
                            if this.git_info.open || this.synced.shortcut_sheet.is_some() {
                                return false;
                            }
                            this.feel.g.moved(p);
                            this.feel_scrub_tabs(cx);
                            let d = this.feel.g.dragging();
                            if d {
                                cx.notify();
                            }
                            d
                        })
                        .unwrap_or(false);
                    if active {
                        cx.stop_propagation();
                    }
                });
                let h = this.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || e.button != MouseButton::Left {
                        return;
                    }
                    let swallow = h
                        .update(cx, |this, cx| {
                            this.lift_review_slide(e.position.x, cx);
                            this.finish_panel_lift(cx);
                            if this.git_info.open || this.synced.shortcut_sheet.is_some() {
                                return false;
                            }
                            this.feel_up(window, cx)
                        })
                        .unwrap_or(false);
                    if swallow {
                        cx.stop_propagation();
                    }
                });
                let h = this.clone();
                window.on_mouse_event(move |e: &ScrollWheelEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let delta = e.delta.pixel_delta(px(20.));
                    let dy = f(delta.y);
                    let ended = e.touch_phase == TouchPhase::Ended;
                    let p = e.position;
                    let consumed = h
                        .update(cx, |this, cx| {
                            this.feel.transcript_tap = None;
                            // The feed can reorder between the initial hit and lift.
                            if this.continue_queue_swipe(e, cx) || this.continue_drawer_tab_swipe(e, cx) {
                                return true;
                            }
                            // Review owns transcript pans before GPUI scrolls a
                            // row, changes follow state or pulls to reconnect.
                            if this.capture_doom_scroll(e, cx) {
                                return true;
                            }
                            // The lift can land outside the chat panel (header,
                            // composer, home indicator) or be consumed below.
                            // Finish the tab swipe here so it never stays parked
                            // between two sessions.
                            this.finish_panel_touch(e, cx);
                            if this.git_info.open || this.synced.shortcut_sheet.is_some() {
                                return false;
                            }
                            this.sync_gestures();
                            this.feel.g.scroll_event(p, e.touch_phase);
                            if this.feel_voice_wheel(e, cx) {
                                return true;
                            }
                            if e.touch_phase == TouchPhase::Cancelled {
                                this.feel.g.cancel();
                                cx.notify();
                                // Let the scroll owner unwind its own swipe/list state.
                                return false;
                            }
                            if delta.x.abs() > delta.y.abs() && !ended {
                                return false;
                            }
                            let (a, consumed) = this.feel.g.wheel(p, dy, ended);
                            match a {
                                Some(Action::Refresh) => this.reconnect(cx),
                                Some(Action::Dictate) => this.start_overscroll_voice(cx),
                                _ => {}
                            }
                            if consumed {
                                cx.notify();
                            }
                            consumed
                        })
                        .unwrap_or(false);
                    if consumed {
                        cx.stop_propagation();
                    }
                });
                let h = this.clone();
                window.on_mouse_event(move |e: &TouchDragEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let e = e.clone();
                    let claim = h
                        .update(cx, |this, cx| {
                            // A recognizer/overlay can take ownership after a
                            // panel pan starts. Its terminal raw drag must still
                            // release the panel, even if no scroll-end follows.
                            match e.phase {
                                TouchPhase::Ended => {
                                    this.lift_review_slide(e.position.x, cx);
                                    this.finish_panel_lift(cx);
                                }
                                TouchPhase::Cancelled if this.swipe_engaged() => {
                                    this.cancel_panel_swipe();
                                    this.cancel_drawer_pull(cx);
                                    cx.notify();
                                }
                                _ => {}
                            }
                            if this.git_info.open || this.synced.shortcut_sheet.is_some() {
                                return false;
                            }
                            // Modal controls can overlap the recorded Git handle.
                            // Do not claim their raw touch before hit testing reaches
                            // the overlay (notably selection's top-right Done button).
                            if this.feel.selection.is_some()
                                || this.feel.rename.is_some()
                                || this.feel.menu.is_some()
                            {
                                return false;
                            }
                            // Onboarding owns its hero drag, not the chat gesture stack.
                            if this.screen == Screen::SignIn {
                                return false;
                            }
                            this.sync_gestures();
                            if e.phase == TouchPhase::Cancelled {
                                this.feel.g.cancel();
                                this.tab_hold = None;
                                this.hold_fired = false;
                                cx.notify();
                                return true;
                            }
                            if this.feel.selection.is_some() {
                                return false;
                            }
                            match e.phase {
                                TouchPhase::Started => {
                                    let want = this.feel.g.wants_touch_drag(e.start_position);
                                    if want {
                                        if this.feel.g.tab_scrub().is_none() {
                                            this.feel.g.down(e.start_position, true);
                                        }
                                        this.feel.g.moved(e.position);
                                        this.feel_scrub_tabs(cx);
                                    }
                                    want
                                }
                                TouchPhase::Moved => {
                                    this.feel.g.moved(e.position);
                                    this.feel_scrub_tabs(cx);
                                    cx.notify();
                                    true
                                }
                                _ => {
                                    this.feel_up(window, cx);
                                    true
                                }
                            }
                        })
                        .unwrap_or(false);
                    if claim {
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                });
                let h = this.clone();
                window.on_mouse_event(move |e: &LongPressEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let p = e.start_position;
                    let took = h
                        .update(cx, |this, cx| {
                            this.sync_gestures();
                            if e.phase != TouchPhase::Started {
                                if this.feel.g.tab_scrub().is_none() {
                                    return false;
                                }
                                match e.phase {
                                    TouchPhase::Moved => {
                                        this.feel.g.moved(e.position);
                                        this.feel_scrub_tabs(cx);
                                    }
                                    TouchPhase::Cancelled => this.feel.g.cancel(),
                                    _ => {
                                        this.feel_up(window, cx);
                                    }
                                }
                                cx.notify();
                                return true;
                            }
                            match this.feel.g.long_press(p) {
                                Some(a) => {
                                    this.feel_apply(a, window, cx);
                                    true
                                }
                                None => {
                                    let armed = this.feel.g.tab_scrub().is_some();
                                    if armed {
                                        cx.notify();
                                    }
                                    armed
                                }
                            }
                        })
                        .unwrap_or(false);
                    if took {
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .inset_0();

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(body)
            .child(listen)
            .when(self.feel.g.tab_scrub().is_some(), |d| {
                d.child(
                    div()
                        .id("tab-hold-feedback")
                        .debug_selector(|| "tab-hold-feedback".into())
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(self.safe.top + 52.))
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(px(13.))
                                .py(px(8.))
                                .rounded_full()
                                .bg(t.surface_elevated)
                                .ink_border(999., t.accent)
                                .child(label(
                                    if self.feel.g.tab_options_ready() {
                                        "Slide to browse · release for options"
                                    } else {
                                        "Slide to browse · release to select"
                                    },
                                    t.text_strong,
                                    12.,
                                )),
                        ),
                )
            })
            .when(self.feel.menu.is_some(), |d| {
                d.child(self.render_msg_menu(t, cx))
            })
            .when(self.feel.selection.is_some(), |d| {
                d.child(self.render_text_selection(t, cx))
            })
            .when(self.feel.rename.is_some(), |d| {
                d.child(self.render_rename(t, cx))
            })
            .children(self.render_shortcut_sheet(t, cx))
            .when_some(self.feel.toast.clone(), |d, (msg, at)| {
                let o = toast_opacity(at.elapsed());
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(60.))
                        .px(px(12.))
                        .flex()
                        .justify_center()
                        .opacity(o)
                        .child(
                            div()
                                .min_w_0()
                                .max_w_full()
                                .px(px(15.))
                                .py(px(8.))
                                .rounded(px(16.))
                                .bg(t.surface_elevated)
                                .ink_border(16., t.text_muted)
                                .child(label(msg, t.text_strong, 12.)),
                        ),
                )
            })
            .into_any_element()
    }

    fn feel_scrub_tabs(&mut self, cx: &mut Context<Self>) {
        let Some((origin, dx)) = self.feel.g.tab_scrub() else {
            return;
        };
        // An options hold on an inactive tab must not switch workspaces just
        // because the finger drifted. Once scrubbing starts, allow a return
        // to the original tab even if the finger moves back within the slop.
        if self.feel.g.tab_options_ready() {
            return;
        }
        let tabs: Vec<_> = self.workspace_tabs(origin).collect();
        let Some(index) = tabs.iter().position(|id| *id == origin) else {
            return;
        };
        let id = tabs[crate::tabs::scrub_index(index, tabs.len(), dx)];
        if id != self.active_tab && self.review_can_scrub(id) {
            self.focus_tab(id, cx);
        }
    }

    fn feel_up(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (a, swallow) = self.feel.g.up();
        if swallow {
            // The tab hold timer must not eat the next tap either.
            self.tab_hold = None;
            self.hold_fired = false;
        }
        match a {
            Some(Action::Refresh) => self.reconnect(cx),
            Some(Action::Dictate) => self.start_overscroll_voice(cx),
            Some(a @ Action::Menu(..)) => {
                haptics::play(Haptic::Light);
                self.feel_apply(a, window, cx);
            }
            _ => {}
        }
        cx.notify();
        swallow
    }

    pub(super) fn toast(&mut self, msg: &str) {
        self.feel.toast = Some((msg.to_string(), Instant::now()));
    }

    #[cfg(test)]
    pub(super) fn test_toast(&self) -> Option<&str> {
        self.feel.toast.as_ref().map(|(text, _)| text.as_str())
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(m) = &mut self.feel.menu {
            m.closing = true;
        }
        cx.notify();
    }

    fn entry_text(&self, entry: u64) -> Option<String> {
        self.session
            .transcript
            .iter()
            .find(|e| e.id == entry)
            .map(|e| match e.role {
                super::Role::Assistant => {
                    jcode_mobile_core::session::assistant_display_text(&e.text, e.is_streaming)
                        .into_owned()
                }
                _ => e.text.clone(),
            })
    }

    fn render_msg_menu(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(m) = &self.feel.menu else {
            return div().into_any_element();
        };
        let entry = m.entry;
        let source_tab = m.tab;
        let owns_menu = move |app: &Self| {
            app.active_tab == source_tab && app.feel.menu.as_ref().is_some_and(|menu| {
                menu.tab == source_tab && menu.entry == entry && !menu.closing
            })
        };
        let a = self.feel.menu_anim.clamp(0., 1.);
        let screen = self.feel.g.screen;
        let mw = f(crate::system::fs(268.)).max(268.).min((f(screen.size.width) - 24.).max(1.));
        let can_close = self.tab_order.len() > 1;
        const ROW_HEIGHT: f32 = 44.;
        const INSET: f32 = 5.;
        let actions = self.review_actions();
        let rows = 5. + if entry.is_some() { 1. } else { 0. }
            + if can_close { 1. } else { 0. } + if actions.is_some() { 2. } else { 0. };
        let mh = (rows * ROW_HEIGHT + 2. * INSET).min((f(screen.size.height) - 20.).max(1.));
        let sx = f(m.at.x - screen.origin.x);
        let sy = f(m.at.y - screen.origin.y);
        let left = (sx - mw / 2.).clamp(12., (f(screen.size.width) - mw - 12.).max(12.));
        let bottom = (f(screen.size.height) - mh - 12.).max(8.);
        let below = sy + 14. <= bottom;
        let top = if below { sy + 14. } else { sy - 14. - mh }.clamp(8., bottom);
        let compact = mw < f(crate::system::fs(256.));
        let row = |id: &'static str, text: &str, glyph: &'static str, enabled: bool, destructive: bool| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .h(px(ROW_HEIGHT))
                .flex_none()
                .px(px(14.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .rounded(px(9.))
                .when(enabled, |d| d.a11y_button(text.to_owned()).cursor_pointer().hover(|d| d.bg(t.surface)))
                .child(label(
                    text.to_owned(),
                    if !enabled { t.text_muted } else if destructive { t.error } else { t.text_strong },
                    14.,
                ).min_w_0().truncate())
                .child(label(glyph, if destructive { t.error } else { t.text_secondary }, 14.).flex_none())
        };
        let shortcut_row = |key, action, glyph, cx: &mut Context<Self>| {
            let shortcut = self.tab_shortcut(source_tab, action);
            let enabled = !m.closing && shortcut.available();
            row(key, &shortcut.label(compact), glyph, enabled, false).when(enabled, |d| {
                d.on_click(cx.listener(move |this, _, window, cx| {
                    if owns_menu(this) {
                        // Don't leave the fading menu intercepting touches on
                        // the new sheet or delaying a fast computer result.
                        this.feel.menu = None;
                        this.feel.menu_anim = 0.;
                        this.run_shortcut(&shortcut, window, cx);
                    }
                }))
            })
        };
        // Scroll the actions, not the menu frame.
        let menu = div()
            .occlude()
            .absolute()
            .left(px(left))
            .top(px(top + (1. - a) * if below { -8. } else { 8. }))
            .w(px(mw))
            .opacity(a)
            .p(px(INSET))
            .rounded(px(13.))
            .bg(t.surface_elevated)
            .ink_border(13., t.text_muted)
            .shadow_lg();
        div()
            .occlude()
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("msg-menu-dismiss")
                    .debug_selector(|| "msg-menu-dismiss".into())
                    .absolute()
                    .inset_0()
                    .bg(gpui::black().opacity(0.25 * a))
                    .on_click(cx.listener(|this, _, _, cx| this.close_menu(cx))),
            )
            .child(menu.child(
                div()
                    .id(("msg-actions", source_tab))
                    .max_h(px((mh - 2. * INSET).max(0.)))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .when_some(entry, |list, entry| list.child(
                        row("msg-select", if compact { "Select and copy" } else { "Select and copy passage" }, "↔", true, false).on_click(
                            cx.listener(move |this, _, window, cx| {
                                if !owns_menu(this) { return; }
                                if let Some(text) = this.entry_text(entry) {
                                    window.blur(cx);
                                    window.dismiss_virtual_keyboard();
                                    if crate::text_selection::present(&text) {
                                        this.close_menu(cx);
                                        return;
                                    }
                                    let input = cx.new(|cx| {
                                        let mut input = TextInput::new("", cx);
                                        input.set_text(text, cx);
                                        input.read_only = true;
                                        input.bare = true;
                                        input.max_lines = usize::MAX;
                                        input.select_all_text(cx);
                                        input
                                    });
                                    use gpui::Focusable as _;
                                    window.blur(cx);
                                    window.dismiss_virtual_keyboard();
                                    window.focus(&input.focus_handle(cx), cx);
                                    this.feel.selection = Some(input);
                                }
                                this.close_menu(cx);
                            }),
                        ),
                    ))
                    .child(shortcut_row("msg-new-repo", SessionShortcut::Repo, "+", cx))
                    .child(shortcut_row("msg-new-home", SessionShortcut::Home, "⌂", cx))
                    .child(shortcut_row("msg-fork", SessionShortcut::Fork, "⑂", cx))
                    .child({
                        let enabled = self.doom_scrolling();
                        let title = if enabled { "Exit Doom Scroll Mode" } else { "Doom Scroll Mode" };
                        row("msg-doom-scroll", title, "↕", !m.closing, false).on_click(
                            cx.listener(move |this, _, window, cx| {
                                if !owns_menu(this) { return; }
                                this.feel.menu = None;
                                this.feel.menu_anim = 0.;
                                window.blur(cx);
                                window.dismiss_virtual_keyboard();
                                this.set_doom_scroll(!enabled, cx);
                            }),
                        )
                    })
                    .when_some(actions, |mut list, (show, transfer, arrow)| {
                        for (id, text, glyph, move_chat) in [
                            ("msg-review-stack", show, "↕", false),
                            ("msg-review-move", transfer, arrow, true),
                        ] {
                            list = list.child(row(id, &text, glyph, !m.closing, false).on_click(
                                cx.listener(move |this, _, window, cx| {
                                    if !owns_menu(this) || !this.doom_scrolling() { return; }
                                    this.feel.menu = None;
                                    this.feel.menu_anim = 0.;
                                    window.blur(cx);
                                    window.dismiss_virtual_keyboard();
                                    if move_chat {
                                        this.move_review_session(cx);
                                    } else {
                                        this.switch_review_stack(cx);
                                    }
                                }),
                            ));
                        }
                        list
                    })
                    .child(
                        row("msg-map", "Show map", "⊞", !m.closing, false).on_click(
                            cx.listener(move |this, _, window, cx| {
                                if owns_menu(this) {
                                    this.feel.menu = None;
                                    this.feel.menu_anim = 0.;
                                    window.blur(cx);
                                    window.dismiss_virtual_keyboard();
                                    this.show_session_map(cx);
                                }
                            }),
                        ),
                    )
                    .when(can_close, |list| {
                        list.child(row("msg-close", "Close tab", "×", !m.closing, true).on_click(
                            cx.listener(move |this, _, _, cx| {
                                if owns_menu(this) && this.tab_order.len() > 1 {
                                    this.feel.menu = None;
                                    this.feel.menu_anim = 0.;
                                    this.close_tab(source_tab, cx);
                                }
                            }),
                        ))
                    }),
            ))
            .into_any_element()
    }

    fn render_text_selection(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(input) = &self.feel.selection else {
            return div().into_any_element();
        };
        let button = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px(px(12.))
                .h(px(44.))
                .flex()
                .items_center()
                .cursor_pointer()
                .child(label(text, t.text_strong, 14.))
        };
        div()
            .occlude()
            .absolute()
            .inset_0()
            .p(px(16.))
            .pt(px(60.))
            .pb(px(32.))
            .bg(t.background)
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(label("Select text", t.text_strong, 16.))
                    .child(button("selection-done", "Done").on_click(cx.listener(
                        |this, _, window, cx| {
                            this.feel.selection = None;
                            window.blur(cx);
                            window.dismiss_virtual_keyboard();
                            cx.notify();
                        },
                    ))),
            )
            .child(
                div()
                    .id("selection-scroll")
                    .debug_selector(|| "selection-scroll".into())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(input.clone()),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(button("selection-all", "Select all").on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Some(input) = &this.feel.selection {
                                input.update(cx, |input, cx| input.select_all_text(cx));
                            }
                        },
                    )))
                    .child(button("selection-copy", "Copy").on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Some(input) = &this.feel.selection {
                                let text = input.read(cx).selected_text().to_string();
                                if !text.is_empty() {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                                    this.toast("Copied");
                                }
                            }
                        },
                    ))),
            )
            .into_any_element()
    }

    /// Tab sheet "Rename": inline title editor.
    pub(super) fn feel_rename_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        if self
            .tab_session(id)
            .is_some_and(|s| self.session_is_local_chat(s))
        {
            return;
        }
        let current = self
            .tab_session(id)
            .and_then(|s| s.session_title.clone())
            .unwrap_or_default();
        let input = cx.new(|cx| {
            let mut t = TextInput::new("Session name", cx);
            t.set_text(current, cx);
            t.config.input_action = gpui::TextInputAction::Done;
            t
        });
        cx.subscribe(&input, |this, _, ev, cx| match ev {
            TextInputEvent::Submit => this.commit_rename(cx),
            TextInputEvent::Changed | TextInputEvent::PastedImage(_) => cx.notify(),
        })
        .detach();
        self.feel.g.cancel();
        self.feel.menu = None;
        self.feel.menu_anim = 0.;
        self.feel.selection = None;
        self.tab_menu = None;
        self.feel.rename = Some((id, input));
        self.feel.blur_rename = false;
        self.feel.focus_rename = true;
        cx.notify();
    }

    fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let Some((id, input)) = self.feel.rename.take() else {
            return;
        };
        self.feel.focus_rename = false;
        // Submit is an entity event without a Window. Finish its keyboard
        // dismissal in feel_wrap, including native iOS keyboard presentation.
        self.feel.blur_rename = true;
        let title = input.read(cx).text().trim().to_string();
        let title = (!title.is_empty()).then_some(title);
        let (conn, session) = if id == self.active_tab {
            (self.connection.as_ref(), Some(&mut self.session))
        } else {
            match self.parked.iter_mut().find(|p| p.id == id) {
                Some(p) => (p.connection.as_ref(), Some(&mut p.session)),
                None => (None, None),
            }
        };
        if let Some(c) = conn {
            let t2 = title.clone();
            c.send(|id| Request::RenameSession { id, title: t2 });
        }
        if let Some(s) = session {
            s.session_title = title;
        }
        haptics::play(Haptic::Success);
        cx.notify();
    }

    /// Fork the source conversation into an independent session in a new tab.
    pub(super) fn fork_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        if self
            .tab_session(id)
            .is_some_and(|s| self.session_is_local_chat(s))
        {
            return;
        }
        if self.account.is_none() || self.offline {
            return;
        }
        let Some(sid) = self.tab_session(id).and_then(|s| s.session_id.clone()) else {
            return;
        };
        let title = self.tab_session(id).and_then(|s| s.session_title.clone());
        self.tab_menu = None;
        if !self.insert_empty_tab_after(id, cx) {
            return;
        }
        self.session.session_title = title;
        self.start_connection_target(None, None, Some(sid), cx);
        cx.notify();
    }

    fn render_rename(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some((_, input)) = &self.feel.rename else {
            return div().into_any_element();
        };
        let button = |id: &'static str, text: &'static str, strong: bool| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex_1()
                .h(px(44.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .cursor_pointer()
                .when(strong, |d| d.bg(t.surface))
                .hover(|d| d.bg(t.surface))
                .child(label(text, t.text_strong, 14.))
        };
        div()
            .id("rename-overlay")
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .p(px(12.))
            .overflow_y_scroll()
            .bg(gpui::black().opacity(0.45))
            .child(
                div()
                    .id("rename-card")
                    .debug_selector(|| "rename-card".into())
                    .w(px(300.))
                    .max_w_full()
                    .flex_none()
                    .my_auto()
                    .p(px(17.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .rounded(px(16.))
                    .bg(t.surface_elevated)
                    .ink_border(16., t.text_muted)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(label("Rename session", t.text_strong, 15.))
                    .child(input.clone())
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(
                                button("rename-cancel", "Cancel", false).on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.feel.rename = None;
                                        this.feel.focus_rename = false;
                                        window.blur(cx);
                                        window.dismiss_virtual_keyboard();
                                        cx.notify()
                                    },
                                )),
                            )
                            .child(button("rename-save", "Save", true).on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.commit_rename(cx);
                                    window.blur(cx);
                                    window.dismiss_virtual_keyboard();
                                },
                            ))),
                    ),
            )
            .into_any_element()
    }
}

/// Success/error buzz when the active tab's turn ends.
pub(super) fn turn_haptic(was_processing: bool, s: &jcode_mobile_core::SessionState) {
    haptics::turn_transition(was_processing, s);
}
