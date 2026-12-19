//! A single fitted row, in the same reading order as the zoomed-out map.
//! Keep the selected title legible. Crowded neighbors become individual marks
//! with full-height hit regions, not a scroll track or a count hiding sessions.

use std::time::Instant;

pub const TAB_HEIGHT: f32 = 28.;
const TITLE_WIDTH: f32 = 56.;
const MAX_WIDTH: f32 = 208.;

/// Hold then slide one session per 44pt, anchored to the original tab.
pub fn scrub_index(origin: usize, count: usize, dx: f32) -> usize {
    let steps = (dx / 44.).trunc() as isize;
    origin
        .saturating_add_signed(steps)
        .min(count.saturating_sub(1))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub id: u64,
    pub left: f32,
    pub width: f32,
    pub focus: f32,
    pub same_row: bool,
}

/// Stable sorting preserves column/stack order and the order of manually
/// created tabs within each phone strip. Never reorder the underlying tabs.
pub fn layout<K: Ord + Copy>(viewport: f32, mut tabs: Vec<(u64, K)>, selected: u64) -> Vec<Slot> {
    let Some(&(_, active)) = tabs.iter().find(|&&(id, _)| id == selected) else {
        return vec![];
    };
    tabs.sort_by_key(|&(_, row)| row);
    let breaks = tabs
        .windows(2)
        .filter(|pair| pair[0].1 != pair[1].1)
        .count() as f32;
    let gap = (viewport * 0.18 / breaks.max(1.)).min(10.);
    let count = tabs.len() as f32;
    let available = (viewport - gap * breaks).min(MAX_WIDTH * count);
    let outside = tabs.iter().filter(|&&(_, row)| row != active).count() as f32;
    let peers = count - outside - 1.;
    let equal = available / count;
    let (title, peer, other) = if equal >= TITLE_WIDTH || count == 1. {
        (equal, equal, equal)
    } else {
        // A thin run stands for each other workspace, like Waybar. Give this
        // row first use of spare space, including full labels if they fit.
        let reserve = (available * 0.52).min(88.);
        let other = ((available - reserve) / (outside + 1.6 * peers)).min(22.);
        let row = available - outside * other;
        let share = row / (peers + 1.);
        if share >= TITLE_WIDTH {
            (share.min(MAX_WIDTH), share.min(MAX_WIDTH), other)
        } else {
            let peer = ((row - reserve) / peers.max(1.)).min(22.);
            ((row - peer * peers).min(MAX_WIDTH), peer, other)
        }
    };
    let used = title + peer * peers + other * outside + gap * breaks;
    let mut x = ((viewport - used) * 0.5).max(0.);
    let mut previous = None;
    tabs.into_iter()
        .map(|(id, row)| {
            if previous.is_some_and(|p| p != row) {
                x += gap;
            }
            previous = Some(row);
            let same_row = row == active;
            let width = if id == selected {
                title
            } else if same_row {
                peer
            } else {
                other
            };
            let left = x;
            x += width;
            Slot {
                id,
                left,
                width,
                focus: f32::from(id == selected),
                same_row,
            }
        })
        .collect()
}

/// The finger interpolates between two complete fitted layouts. On release a
/// tap, commit or cancellation continues from the last paint, not an estimate.
#[derive(Default)]
pub struct Motion {
    viewport: f32,
    selected: u64,
    from: Vec<Slot>,
    last: Vec<Slot>,
    dragging: bool,
    settle: Option<Instant>,
}

impl Motion {
    /// Returns whether a settling animation needs another frame. Do not morph
    /// unrelated slots after discovery, closing a tab or changing orientation.
    pub fn animate(
        &mut self,
        slots: &mut [Slot],
        viewport: f32,
        selected: u64,
        drag: Option<f32>,
        now: Instant,
        reduce_motion: bool,
    ) -> bool {
        let compatible = !reduce_motion
            && self.viewport == viewport
            && self.last.len() == slots.len()
            && self
                .last
                .iter()
                .zip(slots.iter())
                .all(|(a, b)| a.id == b.id && a.same_row == b.same_row);
        let progress = if !compatible {
            self.settle = None;
            self.from.clear();
            1.
        } else if let Some(p) = drag {
            if !self.dragging {
                self.from.clone_from(&self.last);
            }
            self.settle = None;
            // The panel recognizes a swipe after the initial direction lock.
            let lock = crate::swipe::LOCK / crate::swipe::COMMIT;
            ((p - lock) / (1. - lock)).clamp(0., 1.)
        } else {
            if self.dragging || selected != self.selected {
                self.from.clone_from(&self.last);
                self.settle = (self.last != slots).then_some(now);
            }
            self.settle.map_or(1., |started| {
                let t = now.saturating_duration_since(started).as_secs_f32()
                    / crate::swipe::SETTLE.as_secs_f32();
                crate::swipe::ease_out_cubic(t)
            })
        };
        if progress < 1. {
            let blend = |a: f32, b: f32| a + (b - a) * progress;
            for (slot, old) in slots.iter_mut().zip(&self.from) {
                slot.left = blend(old.left, slot.left);
                slot.width = blend(old.width, slot.width);
                slot.focus = blend(old.focus, slot.focus);
            }
        } else {
            self.settle = None;
        }
        self.viewport = viewport;
        self.selected = selected;
        self.dragging = compatible && drag.is_some();
        self.last.clear();
        self.last.extend_from_slice(slots);
        self.settle.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_scrub_is_deliberate_reversible_and_clamped() {
        assert_eq!(scrub_index(2, 5, 43.), 2);
        assert_eq!(scrub_index(2, 5, 44.), 3);
        assert_eq!(scrub_index(2, 5, -44.), 1);
        assert_eq!(scrub_index(2, 5, 0.), 2);
        assert_eq!(scrub_index(2, 5, -10_000.), 0);
        assert_eq!(scrub_index(2, 5, 10_000.), 4);
        assert_eq!(scrub_index(0, 1, 500.), 0);
    }

    #[test]
    fn single_tab_is_capped_and_centered() {
        let slots = layout(300., vec![(1, 0)], 1);
        assert_eq!(slots[0].width, 208.);
        assert_eq!(slots[0].left, 46.);
    }

    #[test]
    fn groups_follow_map_order_and_give_the_active_row_priority() {
        let slots = layout(
            270.,
            vec![(9, 2), (8, 0), (7, 1), (6, 0), (5, 2), (4, 0)],
            6,
        );
        assert_eq!(
            slots.iter().map(|s| s.id).collect::<Vec<_>>(),
            [8, 6, 4, 7, 9, 5]
        );
        let gap = |i: usize| slots[i + 1].left - slots[i].left - slots[i].width;
        assert!(gap(0).abs() < 0.01 && gap(2) > 6. && gap(3) > 6.);
        assert!(
            slots[..3]
                .iter()
                .all(|s| s.same_row && s.width >= TITLE_WIDTH)
        );
        assert!(
            slots[3..]
                .iter()
                .all(|s| !s.same_row && s.width < TITLE_WIDTH)
        );
    }

    #[test]
    fn every_session_fits_even_with_many_workspaces() {
        for width in [40., 166., 200., 270., 310., 600., 1024.] {
            for n in [2, 3, 4, 6, 11, 39, 100, 300] {
                for groups in [1, 2, 6, n] {
                    for selected in [0, n / 2, n - 1] {
                        let slots = layout(
                            width,
                            (0..n).map(|id| (id, id % groups)).collect(),
                            selected,
                        );
                        assert_eq!(slots.len(), n as usize);
                        let mut end = 0.;
                        for s in slots {
                            assert!(s.width > 0. && s.width <= MAX_WIDTH + 0.01);
                            assert!(s.left >= end - 0.01);
                            end = s.left + s.width;
                            assert!(end <= width + 0.01, "{end} > {width} at {n} / {groups}");
                            if s.id == selected {
                                assert!(s.width >= 56f32.min(width * 0.4) - 0.01);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn changes_of_size_order_or_reduce_motion_snap_without_stale_slots() {
        let mut motion = Motion::default();
        let now = Instant::now();
        let mut tabs = (0..8).map(|id| (id, 0)).collect::<Vec<_>>();
        let mut paint = |width, id, tabs: &Vec<_>, reduced| {
            let mut slots = layout(width, tabs.clone(), id);
            let expected = slots.clone();
            let moving = motion.animate(&mut slots, width, id, None, now, reduced);
            assert_eq!(slots == expected, !moving);
            moving
        };
        assert!(!paint(270., 0, &tabs, false));
        assert!(paint(270., 1, &tabs, false));
        assert!(!paint(200., 1, &tabs, false));
        tabs.swap(0, 3);
        assert!(!paint(200., 3, &tabs, false));
        assert!(!paint(200., 6, &tabs, true));
    }
}
