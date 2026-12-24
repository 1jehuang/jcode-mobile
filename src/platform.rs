//! Present session panels using the window's own GPU atlas. On desktops only,
//! also fit the framed preview to the available window, in phone points.

use delegate::delegate;
use futures::channel::oneshot;
use gpui::*;
use raw_window_handle::{DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle};
use std::{
    cell::Cell,
    ffi::OsString,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

pub(super) fn application(platform: Rc<dyn Platform>) -> (Application, PanInput) {
    let input = PanInput::default();
    let app = Application::with_platform(Rc::new(MobilePlatform(platform, input.clone())));
    (app, input)
}

fn fit_zoom(requested: Size<Pixels>, available: Size<Pixels>) -> f32 {
    let zoom = (available.width / requested.width).min(available.height / requested.height);
    // A suspended window can briefly have no drawable area.
    if zoom.is_finite() && zoom > 0. {
        zoom
    } else {
        1.
    }
}

/// Map desktop coordinates before GPUI performs hit testing or recognizes
/// gestures. Line counts, pinch factors and pressure are not pixel distances.
fn preview_input(mut event: PlatformInput, zoom: f32) -> PlatformInput {
    use PlatformInput::*;
    let position = match &mut event {
        MouseDown(e) => &mut e.position,
        MouseUp(e) => &mut e.position,
        MouseMove(e) => &mut e.position,
        MousePressure(e) => &mut e.position,
        MouseExited(e) => &mut e.position,
        Pinch(e) => &mut e.position,
        ScrollWheel(e) => {
            if let ScrollDelta::Pixels(delta) = &mut e.delta {
                *delta = *delta / zoom;
            }
            &mut e.position
        }
        Touch(e) => {
            e.predicted_position = e.predicted_position.map(|p| p / zoom);
            &mut e.position
        }
        LongPress(e) => {
            e.start_position = e.start_position / zoom;
            &mut e.position
        }
        TouchDrag(e) => {
            e.start_position = e.start_position / zoom;
            &mut e.position
        }
        FileDrop(
            FileDropEvent::Entered { position, .. }
            | FileDropEvent::Pending { position }
            | FileDropEvent::Submit { position },
        ) => position,
        FileDrop(FileDropEvent::Exited | FileDropEvent::Ended)
        | KeyDown(_)
        | KeyUp(_)
        | ModifiersChanged(_) => return event,
    };
    *position = *position / zoom;
    event
}

// GPUI locks touch scrolls to one axis. Expose the original point during
// synchronous dispatch, but let GPUI decide between a tap, pan and pinch.
// Claiming a raw TouchDrag instead would prevent second-finger pinches.
#[derive(Clone, Copy, PartialEq)]
enum Pointer {
    Finger(TouchId),
    Mouse,
}

type Contact = (Pointer, TouchPhase, Point<Pixels>);
type Finger = (TouchId, Point<Pixels>);
type Press = (Pointer, std::time::Instant, Point<Pixels>);

#[derive(Clone, Default)]
pub(crate) struct PanInput {
    contact: Rc<Cell<Option<Contact>>>,
    panning: Rc<Cell<Option<Pointer>>>,
    pressed: Rc<Cell<Option<Press>>>,
    fingers: Rc<Cell<[Option<Finger>; 2]>>,
    map_tail: Rc<Cell<Option<Finger>>>,
}

impl Global for PanInput {}

impl PanInput {
    /// GPUI can synthesize both mouse events on lift. Expose the actual
    /// press time to hit targets that can move during a background refresh.
    pub(crate) fn tap_started(&self) -> Option<std::time::Instant> {
        let (pointer, TouchPhase::Ended, _) = self.contact.get()? else { return None };
        self.pressed.get().filter(|(id, ..)| *id == pointer).map(|(_, at, _)| at)
    }

    /// Where a pending tap began, even between GPUI event dispatches.
    pub(crate) fn press_origin(&self) -> Option<Point<Pixels>> {
        self.pressed.get().map(|(_, _, position)| position)
    }

    /// Inspect a live finger without claiming the pan or suppressing momentum.
    pub(crate) fn unclaimed_touch_from(&self, origin: Point<Pixels>) -> Option<Point<Pixels>> {
        let (id @ Pointer::Finger(_), TouchPhase::Moved, at) = self.contact.get()? else { return None };
        let (down, _, start) = self.pressed.get()?;
        (id == down && start == origin && self.panning.get().is_none()).then_some(at - start)
    }

    /// GPUI deliberately ignores the remaining finger after a pinch. Only a
    /// committed map pinch opts into continuing the drag, never a photo or a
    /// cancelled zoom. The surviving finger is not at the old midpoint.
    pub(crate) fn continue_map_pan(&self) {
        if let Some((Pointer::Finger(_), TouchPhase::Ended, _)) = self.contact.get()
            && let [Some(finger), None] | [None, Some(finger)] = self.fingers.get() {
            self.map_tail.set(Some(finger));
        }
    }

    fn track_fingers(&self, e: &TouchEvent) -> Option<ScrollWheelEvent> {
        let mut fingers = self.fingers.get();
        let slot = fingers.iter().position(|f| f.is_some_and(|(id, _)| id == e.id));
        match e.phase {
            TouchPhase::Started => {
                self.map_tail.set(None);
                if let Some(i) = slot.or_else(|| fingers.iter().position(Option::is_none)) {
                    fingers[i] = Some((e.id, e.position));
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if let Some(i) = slot { fingers[i] = None; }
                self.map_tail.set(None);
            }
            TouchPhase::Moved => fingers[slot?] = Some((e.id, e.position)),
        }
        self.fingers.set(fingers);
        let (id, last) = self.map_tail.get()?;
        if id != e.id { return None; }
        self.map_tail.set(Some((id, e.position)));
        Some(ScrollWheelEvent {
            position: last,
            delta: ScrollDelta::Pixels(e.position - last),
            touch_phase: TouchPhase::Moved,
            ..Default::default()
        })
    }

    /// For direct manipulation without a fling (map, photo, sidebar tab),
    /// only after GPUI has recognized a scroll.
    pub(crate) fn free_pan(&self) -> Option<(TouchPhase, Point<Pixels>)> {
        let (pointer, phase, position) = self.contact.get()?;
        if phase == TouchPhase::Moved {
            self.panning.set(Some(pointer));
        }
        Some((phase, position))
    }

    pub(crate) fn dispatch(
        &self,
        mut event: PlatformInput,
        dispatch: impl FnOnce(PlatformInput) -> DispatchEventResult,
    ) -> DispatchEventResult {
        use TouchPhase::*;
        if let PlatformInput::Touch(e) = &event && let Some(pan) = self.track_fingers(e) {
            // Keep the real release for GPUI's PinchLifting state. Forward
            // moves as wheel pixels only, with no new tap or long-press timer.
            return dispatch(PlatformInput::ScrollWheel(pan));
        }
        let sample = match &event {
            PlatformInput::Touch(e) => Some((Pointer::Finger(e.id), e.phase, e.position)),
            // The desktop preview emulates a finger inside Window::dispatch_event.
            PlatformInput::MouseDown(e) if e.button == MouseButton::Left => Some((Pointer::Mouse, Started, e.position)),
            PlatformInput::MouseMove(e) if e.dragging() => Some((Pointer::Mouse, Moved, e.position)),
            PlatformInput::MouseMove(e) if matches!(self.pressed.get(), Some((Pointer::Mouse, ..))) => Some((Pointer::Mouse, Cancelled, e.position)),
            PlatformInput::MouseUp(e) if e.button == MouseButton::Left => Some((Pointer::Mouse, Ended, e.position)),
            PlatformInput::MouseExited(e) => Some((Pointer::Mouse, Cancelled, e.position)),
            _ => None,
        };
        if let Some((pointer, phase, position)) = sample && phase != Moved {
            if phase == Started {
                self.pressed.set(Some((pointer, std::time::Instant::now(), position)));
            }
            // End a free pan at the real lift point. Cancel GPUI's underlying
            // axis-locked scroll so it won't fling and eat the next tap. For
            // mouse emulation, a move without a pressed button is a cancel.
            if self.panning.take() == Some(pointer) && phase == Ended {
                match &mut event {
                    PlatformInput::Touch(e) => e.phase = Cancelled,
                    PlatformInput::MouseUp(e) => event = PlatformInput::MouseMove(MouseMoveEvent {
                        position, modifiers: e.modifiers, pressed_button: None,
                    }),
                    _ => unreachable!(),
                }
            }
        }
        let previous = self.contact.replace(sample);
        let result = dispatch(event);
        self.contact.set(previous);
        if let Some((pointer, Ended | Cancelled, _)) = sample
            && self.pressed.get().is_some_and(|(id, ..)| id == pointer) {
            self.pressed.set(None);
        }
        result
    }
}

struct MobileWindow {
    inner: Box<dyn PlatformWindow>,
    input: PanInput,
    requested: Option<Size<Pixels>>,
    zoom: Rc<Cell<f32>>,
    projected: std::cell::RefCell<Scene>,
}

impl PlatformWindow for MobileWindow {
    fn draw(&self, scene: &Scene) {
        let mut projected = self.projected.borrow_mut();
        if crate::session_scene::project(scene, &mut projected) {
            self.inner.draw(&projected);
            projected.clear();
        } else {
            self.inner.draw(scene);
        }
    }

    // The viewport and display scale change inversely, so the rendered scene
    // fills exactly the native surface even on fractional-DPI displays.
    fn content_size(&self) -> Size<Pixels> {
        self.inner.content_size() / self.zoom.get()
    }

    fn scale_factor(&self) -> f32 {
        self.inner.scale_factor() * self.zoom.get()
    }

    fn on_resize(&self, mut callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        let Some(requested) = self.requested else {
            return self.inner.on_resize(callback);
        };
        let zoom = self.zoom.clone();
        self.inner.on_resize(Box::new(move |size, scale| {
            let factor = fit_zoom(requested, size);
            zoom.set(factor);
            callback(size / factor, scale * factor);
        }));
    }

    fn mouse_position(&self) -> Point<Pixels> {
        self.inner.mouse_position() / self.zoom.get()
    }

    fn on_input(&self, mut callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        let zoom = self.zoom.clone();
        let input = self.input.clone();
        self.inner.on_input(Box::new(move |event| {
            let event = if zoom.get() == 1. { event } else { preview_input(event, zoom.get()) };
            input.dispatch(event, &mut callback)
        }));
    }

    fn update_ime_position(&self, bounds: Bounds<Pixels>) {
        self.inner
            .update_ime_position(bounds.map(|v| v * self.zoom.get()));
    }

    // Native window management (including global desktop bounds), rendering
    // and the app lifecycle stay with the real platform.
    delegate! {
        to self.inner {
            fn bounds(&self) -> Bounds<Pixels>;
            fn is_maximized(&self) -> bool;
            fn window_bounds(&self) -> WindowBounds;
            fn inner_window_bounds(&self) -> WindowBounds;
            fn resize(&mut self, size: Size<Pixels>);
            fn appearance(&self) -> WindowAppearance;
            fn display(&self) -> Option<Rc<dyn PlatformDisplay>>;
            fn modifiers(&self) -> Modifiers;
            fn capslock(&self) -> Capslock;
            fn set_input_handler(&mut self, handler: PlatformInputHandler);
            fn take_input_handler(&mut self) -> Option<PlatformInputHandler>;
            fn set_text_input_configuration(&mut self, config: TextInputConfiguration);
            fn prompt(&self, level: PromptLevel, msg: &str, detail: Option<&str>, answers: &[PromptButton]) -> Option<oneshot::Receiver<usize>>;
            fn activate(&self);
            fn request_attention(&self);
            fn is_active(&self) -> bool;
            fn visibility(&self) -> WindowVisibility;
            fn is_hovered(&self) -> bool;
            fn background_appearance(&self) -> WindowBackgroundAppearance;
            fn set_title(&mut self, title: &str);
            fn set_background_appearance(&self, appearance: WindowBackgroundAppearance);
            fn minimize(&self);
            fn zoom(&self);
            fn toggle_fullscreen(&self);
            fn is_fullscreen(&self) -> bool;
            fn frame_waker(&self) -> Option<Rc<dyn Fn()>>;
            fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>);
            fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>);
            fn on_visibility_change(&self, callback: Box<dyn FnMut(WindowVisibility)>);
            fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>);
            fn on_moved(&self, callback: Box<dyn FnMut()>);
            fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>);
            fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<WindowControlArea>>);
            fn on_close(&self, callback: Box<dyn FnOnce()>);
            fn on_appearance_changed(&self, callback: Box<dyn FnMut()>);
            fn on_button_layout_changed(&self, callback: Box<dyn FnMut()>);
            fn insets(&self) -> WindowInsets;
            fn on_insets_changed(&self, callback: Box<dyn FnMut(WindowInsets)>);
            fn set_back_handler(&self, callback: Box<dyn FnMut()>);
            fn set_back_enabled(&self, enabled: bool);
            fn show_soft_keyboard(&self);
            fn hide_soft_keyboard(&self);
            fn text_input_state_changed(&self, change: TextInputStateChange);
            fn schedule_frame(&self);
            fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas>;
            fn is_subpixel_rendering_supported(&self) -> bool;
            fn get_title(&self) -> String;
            fn show_character_palette(&self);
            fn request_decorations(&self, decorations: WindowDecorations);
            fn start_window_move(&self);
            fn start_window_resize(&self, edge: ResizeEdge);
            fn window_decorations(&self) -> Decorations;
            fn set_app_id(&mut self, id: &str);
            fn map_window(&mut self) -> Result<()>;
            fn window_controls(&self) -> WindowControls;
            fn gpu_specs(&self) -> Option<GpuSpecs>;
            fn play_system_bell(&self);
            fn a11y_init(&self, callbacks: A11yCallbacks);
            fn a11y_tree_update(&self, tree: accesskit::TreeUpdate);
            fn a11y_update_window_bounds(&self);
        }
    }
}

impl HasWindowHandle for MobileWindow {
    fn window_handle(&self) -> Result<raw_window_handle::WindowHandle<'_>, HandleError> {
        self.inner.window_handle()
    }
}

impl HasDisplayHandle for MobileWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        self.inner.display_handle()
    }
}

struct MobilePlatform(Rc<dyn Platform>, PanInput);

impl Platform for MobilePlatform {
    fn open_window(
        &self,
        handle: AnyWindowHandle,
        options: WindowParams,
    ) -> Result<Box<dyn PlatformWindow>> {
        // Use the requested size (phone plus its existing margin), not the
        // initial native size: tiling compositors can override it at launch.
        let framed = cfg!(any(target_os = "linux", target_os = "macos"))
            && std::env::var_os("JCODE_MOBILE_FRAMELESS").is_none();
        let requested = framed.then_some(options.bounds.size);
        let inner = self.0.open_window(handle, options)?;
        let zoom = requested.map_or(1., |size| fit_zoom(size, inner.content_size()));
        Ok(Box::new(MobileWindow {
            inner,
            input: self.1.clone(),
            requested,
            zoom: Rc::new(Cell::new(zoom)),
            projected: Default::default(),
        }))
    }

    delegate! {
        to self.0 {
            fn background_executor(&self) -> BackgroundExecutor;
            fn foreground_executor(&self) -> ForegroundExecutor;
            fn text_system(&self) -> Arc<dyn PlatformTextSystem>;
            fn run(&self, launch: Box<dyn FnOnce()>);
            fn quit(&self);
            fn restart(&self, binary: Option<PathBuf>, args: Vec<OsString>);
            fn activate(&self, ignoring_other_apps: bool);
            fn hide(&self);
            fn hide_other_apps(&self);
            fn unhide_other_apps(&self);
            fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>>;
            fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>>;
            fn active_window(&self) -> Option<AnyWindowHandle>;
            fn window_stack(&self) -> Option<Vec<AnyWindowHandle>>;
            fn window_appearance(&self) -> WindowAppearance;
            fn set_window_appearance(&self, appearance: Option<WindowAppearance>);
            fn button_layout(&self) -> Option<WindowButtonLayout>;
            fn open_url(&self, url: &str);
            fn on_open_urls(&self, callback: Box<dyn FnMut(Vec<String>)>);
            fn register_url_scheme(&self, url: &str) -> Task<Result<()>>;
            fn prompt_for_paths(&self, options: PathPromptOptions) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>>;
            fn prompt_for_new_path(&self, directory: &Path, name: Option<&str>) -> oneshot::Receiver<Result<Option<PathBuf>>>;
            fn can_select_mixed_files_and_dirs(&self) -> bool;
            fn reveal_path(&self, path: &Path);
            fn open_with_system(&self, path: &Path);
            fn on_quit(&self, callback: Box<dyn FnMut() -> bool>);
            fn on_reopen(&self, callback: Box<dyn FnMut()>);
            fn on_system_sleep(&self, callback: Box<dyn FnMut()>);
            fn on_system_wake(&self, callback: Box<dyn FnMut()>);
            fn on_app_lifecycle(&self, callback: Box<dyn FnMut(AppLifecyclePhase)>);
            fn on_memory_warning(&self, callback: Box<dyn FnMut()>);
            fn gestures(&self) -> Option<Rc<dyn PlatformGestures>>;
            fn set_menus(&self, menus: Vec<Menu>, keymap: &Keymap);
            fn get_menus(&self) -> Option<Vec<OwnedMenu>>;
            fn set_dock_menu(&self, menu: Vec<MenuItem>, keymap: &Keymap);
            fn on_app_menu_action(&self, callback: Box<dyn FnMut(&dyn Action)>);
            fn on_will_open_app_menu(&self, callback: Box<dyn FnMut()>);
            fn on_validate_app_menu_command(&self, callback: Box<dyn FnMut(&dyn Action) -> bool>);
            fn thermal_state(&self) -> ThermalState;
            fn on_thermal_state_change(&self, callback: Box<dyn FnMut()>);
            fn prevent_idle_sleep(&self, reason: &str) -> Task<Result<ActivityGuard>>;
            fn set_app_identity(&self, identifier: &str, name: &str);
            fn show_system_notification(&self, notification: SystemNotification);
            fn dismiss_system_notification(&self, tag: &str);
            fn on_system_notification_response(&self, callback: Box<dyn FnMut(SystemNotificationResponse)>);
            fn compositor_name(&self) -> &'static str;
            fn app_path(&self) -> Result<PathBuf>;
            fn path_for_auxiliary_executable(&self, name: &str) -> Result<PathBuf>;
            fn set_cursor_style(&self, style: CursorStyle);
            fn hide_cursor_until_mouse_moves(&self);
            fn is_cursor_visible(&self) -> bool;
            fn should_auto_hide_scrollbars(&self) -> bool;
            fn read_from_clipboard(&self) -> Option<ClipboardItem>;
            fn write_to_clipboard(&self, item: ClipboardItem);
            #[cfg(target_os = "linux")]
            fn read_from_primary(&self) -> Option<ClipboardItem>;
            #[cfg(target_os = "linux")]
            fn write_to_primary(&self, item: ClipboardItem);
            #[cfg(target_os = "macos")]
            fn read_from_find_pasteboard(&self) -> Option<ClipboardItem>;
            #[cfg(target_os = "macos")]
            fn write_to_find_pasteboard(&self, item: ClipboardItem);
            fn write_credentials(&self, url: &str, username: &str, password: &[u8]) -> Task<Result<()>>;
            fn read_credentials(&self, url: &str) -> Task<Result<Option<(String, Vec<u8>)>>>;
            fn delete_credentials(&self, url: &str) -> Task<Result<()>>;
            fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout>;
            fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper>;
            fn on_keyboard_layout_change(&self, callback: Box<dyn FnMut()>);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PanInput, fit_zoom, preview_input};
    use gpui::{
        MouseDownEvent, PlatformInput, ScrollDelta, ScrollWheelEvent, TouchEvent, TouchId,
        TouchPhase, point, px, size,
    };

    #[test]
    fn only_a_recognized_free_pan_suppresses_scroll_momentum() {
        use TouchPhase::*;
        let input = PanInput::default();
        let touch = |id, phase, claim| {
            let position = point(px(32.), px(80.));
            let event = PlatformInput::Touch(TouchEvent {
                id: TouchId(id), phase, position, ..Default::default()
            });
            let mut received = None;
            input.dispatch(event, |event| {
                received = Some(event.touch_event().unwrap().phase);
                assert_eq!(input.unclaimed_touch_from(position).is_some(), phase == Moved);
                assert!(input.unclaimed_touch_from(point(px(33.), px(80.))).is_none());
                if claim { assert_eq!(input.free_pan(), Some((phase, position))); }
                if claim { assert!(input.unclaimed_touch_from(position).is_none()); }
                Default::default()
            });
            assert!(input.unclaimed_touch_from(position).is_none());
            assert_eq!(input.free_pan(), None);
            received.unwrap()
        };
        for claim in [false, true] {
            assert_eq!(touch(1, Started, false), Started);
            assert_eq!(touch(1, Moved, claim), Moved);
            assert_eq!(touch(1, Ended, claim), if claim { Cancelled } else { Ended });
        }
        touch(1, Started, false);
        touch(1, Moved, true);
        touch(2, Started, false); // transition to a pinch
        assert_eq!(touch(2, Ended, false), Ended);
        assert_eq!(touch(1, Ended, false), Ended);
    }

    #[test]
    fn fits_the_requested_frame_on_both_axes() {
        let frame = size(px(430.), px(884.));
        assert_eq!(fit_zoom(frame, frame), 1.);
        assert_eq!(fit_zoom(frame, size(px(215.), px(900.))), 0.5);
        assert_eq!(fit_zoom(frame, size(px(1200.), px(663.))), 0.75);
        assert_eq!(fit_zoom(frame, size(px(1000.), px(1326.))), 1.5);
        assert_eq!(fit_zoom(frame, size(px(0.), px(0.))), 1.);
        let landscape = size(px(707.), px(415.));
        assert_eq!(fit_zoom(landscape, size(px(1414.), px(900.))), 2.);
    }

    #[test]
    fn input_stays_in_phone_points_at_different_zooms() {
        let position = point(px(112.), px(720.));
        let delta = point(px(6.), px(-14.));
        for zoom in [0.5, 1., 1.5, 2.] {
            let mouse = PlatformInput::MouseDown(MouseDownEvent {
                position: position * zoom,
                ..Default::default()
            });
            assert!(
                matches!(preview_input(mouse, zoom), PlatformInput::MouseDown(e) if e.position == position)
            );

            let touch = PlatformInput::Touch(TouchEvent {
                position: position * zoom,
                predicted_position: Some((position + delta) * zoom),
                ..Default::default()
            });
            let PlatformInput::Touch(touch) = preview_input(touch, zoom) else {
                unreachable!()
            };
            assert_eq!(touch.position, position);
            assert_eq!(touch.predicted_position, Some(position + delta));

            let scroll = PlatformInput::ScrollWheel(ScrollWheelEvent {
                position: position * zoom,
                delta: ScrollDelta::Pixels(delta * zoom),
                ..Default::default()
            });
            let PlatformInput::ScrollWheel(scroll) = preview_input(scroll, zoom) else {
                unreachable!()
            };
            assert_eq!(scroll.position, position);
            assert!(matches!(scroll.delta, ScrollDelta::Pixels(d) if d == delta));
        }
    }
}
