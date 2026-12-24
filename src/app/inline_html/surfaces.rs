//! GPUI owns the visible rectangles. A single commit after the whole screen
//! paints also removes cards that were virtualized, covered or switched away.
use super::{
    Preview,
    native::{self, Event, Mount},
};
use crate::{app::MobileApp, session_scene::glass::Glass};
use futures::StreamExt;
use gpui::{
    App, Bounds, Context, Entity, IntoElement, Pixels, ScrollHandle, Styled, WeakEntity, Window,
    canvas, point, px,
};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

const MAX_VISIBLE: usize = 4;

pub(super) fn header() -> Pixels {
    (crate::system::fs(20.) + px(18.)).max(px(44.))
}

// Only the viewport (including keyboard changes) sets the layout budget.
// The pin and Jump depend on the scroll offset. Let them crop the native
// surface in place(), never resize it and change the offset that shows Jump.
fn limit(viewport: f32) -> f32 {
    (viewport * 0.87 - f32::from(header()) - 2.)
        .floor()
        .clamp(1., 820.)
}

fn fit(height: f32, cap: f32) -> Pixels {
    px(height.max(64.).min(cap))
}

#[derive(Clone, Copy, PartialEq)]
struct Position {
    tab: u64,
    entry: u64,
    key: u64,
    frame: Bounds<Pixels>,
    clip: Bounds<Pixels>,
}

struct Visible {
    mount: Mount,
    position: Position,
}

#[derive(Default)]
struct Scene {
    viewport: Option<(u64, ScrollHandle, Glass)>,
    pending: Vec<(Position, Entity<Preview>)>,
    visible: Vec<Visible>,
    // Only retain numeric hints, never a WebView or document for hidden rows.
    sizes: VecDeque<(u64, f32)>,
    cap: Option<f32>,
}

impl Drop for Scene {
    fn drop(&mut self) {
        if !self.visible.is_empty() {
            native::surfaces("[]");
        }
    }
}

#[derive(Clone, Default)]
pub(in crate::app) struct Host(Rc<RefCell<Scene>>);

impl Host {
    pub(in crate::app) fn begin(&self, tab: u64, scroll: &ScrollHandle, glass: &Glass) {
        self.0.borrow_mut().viewport = Some((tab, scroll.clone(), glass.clone()));
    }

    pub(super) fn height(&self, key: u64, viewport: f32) -> Pixels {
        let scene = self.0.borrow();
        let cap = scene.cap.unwrap_or_else(|| limit(viewport));
        let natural = scene
            .sizes
            .iter()
            .find(|(id, _)| *id == key)
            .map(|(_, h)| *h);
        fit(natural.unwrap_or(cap), cap)
    }

    pub(super) fn place(
        &self,
        tab: u64,
        entry: u64,
        key: u64,
        state: Entity<Preview>,
        frame: Bounds<Pixels>,
        window: &Window,
    ) {
        let mut scene = self.0.borrow_mut();
        let Some((active, scroll, glass)) = &scene.viewport else {
            return;
        };
        if *active != tab || scene.pending.len() >= MAX_VISIBLE {
            return;
        }
        let clip = frame
            .intersect(&window.content_mask().bounds)
            .intersect(&glass.interactive_bounds(scroll.bounds()));
        if !clip.is_empty() && !scene.pending.iter().any(|(p, _)| p.key == key) {
            scene.pending.push((
                Position {
                    tab,
                    entry,
                    key,
                    frame,
                    clip,
                },
                state,
            ));
        }
    }

    pub(in crate::app) fn finish(
        &self,
        allowed: bool,
        cx: &Context<MobileApp>,
    ) -> Option<impl IntoElement + use<>> {
        let mut scene = self.0.borrow_mut();
        if !allowed {
            scene.viewport = None;
        }
        if scene.viewport.is_none() && scene.visible.is_empty() {
            return None;
        }
        let host = self.clone();
        let owner = cx.entity().downgrade();
        Some(
            canvas(
                |_, _, _| (),
                move |_, _, window, cx| {
                    host.0.borrow_mut().commit(owner, window, cx);
                },
            )
            .absolute()
            .inset_0(),
        )
    }
}

fn rect(b: Bounds<Pixels>) -> [f32; 4] {
    [
        b.left().into(),
        b.top().into(),
        b.size.width.into(),
        b.size.height.into(),
    ]
}

impl Scene {
    fn commit(&mut self, owner: WeakEntity<MobileApp>, window: &mut Window, cx: &mut App) {
        if let Some((_, scroll, _)) = self
            .viewport
            .take()
            .filter(|(_, scroll, _)| !scroll.bounds().is_empty())
        {
            let cap = limit(scroll.bounds().size.height.into());
            if self.cap.replace(cap) != Some(cap) && !self.pending.is_empty() {
                window.request_animation_frame();
            }
        }
        if self
            .pending
            .iter()
            .map(|(p, _)| p)
            .eq(self.visible.iter().map(|v| &v.position))
        {
            self.pending.clear();
            return;
        }
        let mut old = std::mem::take(&mut self.visible);
        let mut batch = vec![];
        for (position, state) in self.pending.drain(..) {
            let mut card =
                serde_json::json!({"frame":rect(position.frame),"clip":rect(position.clip)});
            let mount = if let Some(i) = old.iter().position(|s| s.position.key == position.key) {
                old.swap_remove(i).mount
            } else {
                // Send HTML exactly once per mount. Never reload on scroll,
                // keyboard changes, incoming text, or JavaScript-driven resize.
                card["source"] = state.read(cx).payload.clone();
                let (mount, mut rx) = Mount::subscribe();
                let id = mount.0;
                let owner = owner.clone();
                cx.spawn(async move |cx| {
                    while let Some(event) = rx.next().await {
                        if owner
                            .update(cx, |app, cx| app.inline_event(id, &state, event, cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .detach();
                mount
            };
            card["id"] = mount.0.into();
            self.visible.push(Visible { mount, position });
            batch.push(card);
        }
        if !native::surfaces(&serde_json::Value::Array(batch).to_string()) {
            for item in &self.visible {
                native::event(item.mount.0, 2, 0., 0.);
            }
        }
    }
}

impl MobileApp {
    fn inline_event(
        &mut self,
        id: u64,
        state: &Entity<Preview>,
        event: Event,
        cx: &mut Context<Self>,
    ) {
        let mut scene = self.html.0.borrow_mut();
        let Some(visible) = scene.visible.iter().find(|v| v.mount.0 == id) else {
            return;
        };
        let Position {
            tab,
            entry,
            key,
            frame,
            clip,
        } = visible.position;
        // A tab may have switched before the next frame retires the old view.
        if tab != self.active_tab {
            return;
        }
        match event {
            Event::Size(width, height) => {
                // Ignore a late report from before a rotation. WebKit rounds
                // fractional point widths to integer CSS pixels.
                if (width - f32::from(frame.size.width)).abs() > 2. {
                    return;
                }
                // A viewport-sized document (for example a 100vh canvas)
                // echoes the keyboard-constrained maximum during resize. That
                // value is not its intrinsic height when the keyboard leaves.
                let Some(cap) = scene.cap else { return };
                if (height - cap).abs() < 1. && (f32::from(frame.size.height) - cap).abs() < 1. {
                    return;
                }
                // Several measurements can arrive between paints. Apply only the
                // difference from the last accepted size, not the same frame twice.
                let previous = scene
                    .sizes
                    .iter()
                    .position(|(k, _)| *k == key)
                    .and_then(|index| scene.sizes.remove(index))
                    .map_or(frame.size.height, |(_, h)| fit(h, cap));
                scene.sizes.push_front((key, height));
                scene.sizes.truncate(128);
                let next = fit(height, cap);
                if previous == next {
                    return;
                }
                // The change can exceed overscan. Never cull the resized row
                // using its old height and replace the live view with a spacer.
                self.transcript_heights.invalidate(tab, entry);
                // When scrolling back into a loading card from below, the text
                // after it is already on screen. Keep that edge still. Leave a
                // visible top edge alone and let following own the tail.
                if !self.follow && frame.top() < clip.top() && !self.stream_motion.prepending() {
                    let mut offset = self.transcript_scroll.offset();
                    offset.y += previous - next;
                    self.transcript_scroll.set_offset(offset);
                }
            }
            Event::Unavailable => {
                state.update(cx, |s, _| s.failed = true);
            }
            Event::Pan(dy) => {
                drop(scene);
                if !self.html_unobstructed() {
                    return;
                }
                let max = self.transcript_scroll.max_offset().y;
                if max <= px(0.) {
                    return;
                }
                if dy > 0. {
                    self.reading_back();
                    if self.follow {
                        self.stream_motion.release(&self.transcript_scroll);
                    }
                }
                let offset = self.transcript_scroll.offset();
                let y = (offset.y + px(dy)).clamp(-max, px(0.));
                self.transcript_scroll.set_offset(point(offset.x, y));
                self.follow =
                    crate::scroll_follow::follow_after_scroll(self.follow, dy, (max + y).into());
            }
        }
        cx.notify();
    }
}
