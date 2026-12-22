//! GPUI syncs selection offsets and document length with UIKit. Neither changes
//! when the keyboard lifts the field, a line rewraps, or the draft scrolls.
//! Track actual paints separately from the IME's synchronous geometry queries.

use gpui::{App, Bounds, Pixels, Point};
use std::{cell::RefCell, collections::HashSet};

#[derive(PartialEq)]
struct Geometry {
    field: Bounds<Pixels>,
    origin: Point<Pixels>,
    caret: Option<Bounds<Pixels>>,
    highlights: Vec<Bounds<Pixels>>,
}

#[derive(Default)]
pub(super) struct SelectionDisplay {
    painted: Option<Geometry>,
}

impl SelectionDisplay {
    fn changed(&mut self, next: Option<Geometry>) -> bool {
        let refresh = next.is_some() && self.painted != next;
        self.painted = next;
        refresh
    }

    #[cfg(target_os = "ios")]
    pub(super) fn after_paint(
        &mut self,
        focused: bool,
        field: Bounds<Pixels>,
        state: &mut super::PrepaintState,
        window: &gpui::Window,
        cx: &App,
    ) {
        use objc2::{
            msg_send,
            rc::Retained,
            runtime::{AnyClass, AnyObject, Bool},
        };
        use objc2_foundation::NSArray;
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};

        let geometry = focused.then(|| Geometry {
            field,
            origin: state.origin,
            caret: state.cursor,
            highlights: std::mem::take(&mut state.selection),
        });
        if !self.changed(geometry) || !objc2::available!(ios = 17.0) {
            return;
        }
        let Some(display) = AnyClass::get(c"UITextSelectionDisplayInteraction") else {
            return;
        };
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let RawWindowHandle::UiKit(raw) = handle.as_raw() else {
            return;
        };

        // SAFETY: GPUI's UiKit handle borrows its UIView on the main thread.
        // Keep it alive through the queued callback, including during teardown.
        let Some(view) = (unsafe { Retained::retain(raw.ui_view.cast::<AnyObject>().as_ptr()) })
        else {
            return;
        };
        defer_once(raw.ui_view.as_ptr() as usize, cx, move || {
            // SAFETY: still on the main queue, now with this frame's handler
            // installed. Only ask the responder's existing display to relayout.
            // Don't create a second cursor or echo an edit to the IME delegate.
            unsafe {
                let first: Bool = msg_send![&*view, isFirstResponder];
                let window: *mut AnyObject = msg_send![&*view, window];
                if !first.as_bool() || window.is_null() {
                    return;
                }
                let interactions: Retained<NSArray<AnyObject>> = msg_send![&*view, interactions];
                for i in 0..interactions.count() {
                    let item = interactions.objectAtIndex(i);
                    let is_display: Bool = msg_send![&*item, isKindOfClass: display];
                    if is_display.as_bool() {
                        let input: *mut AnyObject = msg_send![&*item, textInput];
                        if std::ptr::eq(input, Retained::as_ptr(&view)) {
                            let _: () = msg_send![&*item, setNeedsSelectionUpdate];
                            break;
                        }
                    }
                }
            }
        });
    }
}

// GPUI temporarily removes its platform input handler during paint. One
// main-queue turn later UIKit can query the latest geometry, even after a
// burst of edits or a focus transfer between fields sharing the same view.
fn defer_once(view: usize, cx: &App, refresh: impl FnOnce() + 'static) {
    thread_local! {
        static PENDING: RefCell<HashSet<usize>> = RefCell::default();
    }
    if PENDING.with_borrow_mut(|pending| pending.insert(view)) {
        cx.foreground_executor()
            .spawn(async move {
                PENDING.with_borrow_mut(|pending| pending.remove(&view));
                refresh();
            })
            .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};
    use std::{cell::Cell, rc::Rc};

    #[test]
    fn refresh_only_for_changed_or_refocused_selection_geometry() {
        let mut display = SelectionDisplay::default();
        let geometry = |y, x, selected: bool| {
            let origin = point(px(10.), px(y));
            let rect = Bounds::new(origin + point(px(x), px(0.)), size(px(2.), px(20.)));
            Some(Geometry {
                field: Bounds::new(origin, size(px(200.), px(40.))),
                origin,
                caret: (!selected).then_some(rect),
                highlights: if selected { vec![rect] } else { vec![] },
            })
        };
        assert!(!display.changed(None));
        assert!(display.changed(geometry(600., 12., false)));
        assert!(!display.changed(geometry(600., 12., false)));
        assert!(display.changed(geometry(300., 12., false)));
        assert!(display.changed(geometry(300., 20., false)));
        assert!(display.changed(geometry(300., 20., true)));
        assert!(display.changed(geometry(300., 24., true)));
        assert!(!display.changed(None));
        assert!(display.changed(geometry(300., 24., true)));
    }

    #[gpui::test]
    fn deferred_refresh_coalesces_per_view_and_can_run_again(cx: &mut gpui::TestAppContext) {
        let calls = Rc::new(Cell::new(0));
        let queue = |view, cx: &App| {
            let calls = calls.clone();
            defer_once(view, cx, move || calls.set(calls.get() + 1));
        };
        cx.update(|cx| {
            queue(1, cx);
            queue(1, cx);
            queue(2, cx);
            assert_eq!(calls.get(), 0);
        });
        cx.run_until_parked();
        assert_eq!(calls.get(), 2);
        cx.update(|cx| queue(1, cx));
        cx.run_until_parked();
        assert_eq!(calls.get(), 3);
    }
}
