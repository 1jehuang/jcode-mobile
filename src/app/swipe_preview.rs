//! A horizontal drag borrows the map's read-only preview paths, never the
//! destination's attach, poll or composer. A settling panel starts no work.
use super::{MobileApp, Screen};
use gpui::Context;

#[derive(Default)]
pub(super) struct Reads {
    // Remember failures too: redraws and further movement aren't retries.
    requested: Option<u64>,
    // Blocking reads can outlive a canceled drag. Keep them counted until
    // completion so quick reversals can't pile up work for the same tab.
    pending: Vec<u64>,
}

impl Reads {
    pub(super) fn end_drag(&mut self) {
        self.requested = None;
    }

    pub(super) fn pending(&self, tab: u64) -> bool {
        self.pending.contains(&tab)
    }
}

impl MobileApp {
    pub(super) fn swipe_target(&self) -> Option<(u64, f32)> {
        if !self.swipe.dragging() || self.map.open() || self.screen != Screen::Chat {
            return None;
        }
        let (prev, next) = self.tab_neighbors();
        let (direction, progress) = self.swipe.preview(prev.is_some(), next.is_some())?;
        let id = if direction < 0 { prev? } else { next? };
        Some((id, progress))
    }

    /// Recheck at dispatch and on arrival. The map can take over an already
    /// requested window, but a canceled, reversed or landed drag cannot.
    pub(super) fn history_preview_visible(&self, tab: u64) -> bool {
        self.map.open() || self.swipe_target().is_some_and(|(id, _)| id == tab)
    }

    pub(super) fn prepare_swipe_preview(&mut self, cx: &mut Context<Self>) {
        let Some((tab, _)) = self.swipe_target() else {
            self.swipe_reads.end_drag();
            return;
        };
        if self.offline || self.swipe_reads.requested == Some(tab) {
            return;
        }
        // At most the two directions, even when the active tab changes rapidly.
        if self.swipe_reads.pending.len() >= 2 && !self.swipe_reads.pending(tab) {
            return;
        }
        self.swipe_reads.requested = Some(tab);
        if self.swipe_reads.pending(tab)
            || self.has_local_history(tab)
            || !self.parked.iter().any(|p| {
                p.id == tab
                    && p.session.transcript.is_empty()
                    && p.connection.is_none()
                    && p.auto_send.is_none()
            })
        {
            return;
        }
        let task = if self.computer_session(tab).is_some() {
            self.load_local_previews(Some(tab), cx)
        } else {
            self.load_cloud_previews(Some(tab), cx)
        };
        let Some(task) = task else { return };
        self.swipe_reads.pending.push(tab);
        cx.spawn(async move |this, cx| {
            task.await;
            let _ = this.update(cx, |app, _| {
                app.swipe_reads.pending.retain(|&id| id != tab);
            });
        })
        .detach();
    }
}
