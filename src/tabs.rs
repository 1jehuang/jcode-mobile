//! A single fitted row, in the same reading order as the zoomed-out map.
//! Only a workspace change moves the marks. Paging within it moves the ink.

use std::time::{Duration, Instant};

const OPEN_PITCH: f32 = 28.;
const COMPACT_PITCH: f32 = 14.;
const OUTER_HALF: f32 = 22.;
const GROUP_GAP: f32 = 6.;
pub const WORKSPACE_SETTLE: Duration = Duration::from_millis(240);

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
    /// The first slot in this workspace, independent of which tab is selected.
    pub group_start: usize,
    pub left: f32,
    pub width: f32,
    /// The edge marks get extra touch area on their outside, not between tabs.
    pub center: f32,
    pub focus: f32,
    pub expansion: f32,
}

/// Stable sorting preserves column/stack order and the order of manually
/// created tabs within each phone strip. Never reorder the underlying tabs.
pub fn layout<K: Ord + Copy>(
    viewport: f32,
    mut tabs: Vec<(u64, K)>,
    selected: u64,
    number_width: f32,
) -> Vec<Slot> {
    let Some(&(_, active)) = tabs.iter().find(|&&(id, _)| id == selected) else {
        return vec![];
    };
    tabs.sort_by_key(|&(_, row)| row);
    let breaks = tabs
        .windows(2)
        .filter(|pair| pair[0].1 != pair[1].1)
        .count() as f32;
    let count = tabs.len() as f32;
    let open = tabs.iter().filter(|&&(_, row)| row == active).count() as f32;
    // Each group has two full outside half-targets and one pitch per pair
    // of neighbors. Use the whitespace for touch, not just decoration.
    let natural = 2. * OUTER_HALF * (breaks + 1.)
        + (open - 1.) * OPEN_PITCH
        + (count - open - breaks) * COMPACT_PITCH;
    let available = viewport - number_width;
    let gap = ((available - 22. * count) / breaks.max(1.)).clamp(0., GROUP_GAP);
    let scale = ((available - gap * breaks) / natural).min(1.);
    let mut x = ((available - natural * scale - gap * breaks) * 0.5).max(0.);
    let mut slots = Vec::with_capacity(tabs.len());
    for group in tabs.chunk_by(|a, b| a.1 == b.1) {
        let group_start = slots.len();
        let expanded = group[0].1 == active;
        let half = if expanded { OPEN_PITCH } else { COMPACT_PITCH } / 2.;
        if group_start != 0 {
            x += gap;
        }
        if expanded {
            x += number_width;
        }
        for (i, &(id, _)) in group.iter().enumerate() {
            let left = x;
            x += scale * if i == 0 { OUTER_HALF } else { half };
            let center = x;
            x += scale
                * if i + 1 == group.len() {
                    OUTER_HALF
                } else {
                    half
                };
            slots.push(Slot {
                id,
                group_start,
                left,
                width: x - left,
                center,
                focus: f32::from(id == selected),
                expansion: f32::from(expanded),
            });
        }
    }
    slots
}

pub enum Input {
    Idle,
    Press,
    Swipe { target: u64, progress: f32 },
}

/// A tap, commit or cancellation continues from the last paint, not an estimate.
#[derive(Default)]
pub struct Motion {
    viewport: f32,
    selected: u64,
    from: Vec<Slot>,
    last: Vec<Slot>,
    dragging: bool,
    settle: Option<(Instant, Duration)>,
}

impl Motion {
    /// Returns whether a settling animation needs another frame. Do not morph
    /// unrelated slots after discovery, closing a tab or changing orientation.
    pub fn animate(
        &mut self,
        slots: &mut [Slot],
        viewport: f32,
        selected: u64,
        input: Input,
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
                .all(|(a, b)| a.id == b.id && a.group_start == b.group_start);
        let dragging = matches!(input, Input::Swipe { .. });
        if !compatible {
            self.settle = None;
            self.from.clear();
        } else if selected != self.selected
            || (self.dragging && !dragging)
            || (matches!(input, Input::Press) && self.settle.is_some())
        {
            // A press on a moving mark holds the previous frame in place.
            // On release or cancellation continue from that exact geometry.
            self.from.clone_from(&self.last);
            let regroup = self
                .last
                .iter()
                .zip(slots.iter())
                .any(|(a, b)| a.expansion != b.expansion);
            let duration = if regroup {
                WORKSPACE_SETTLE
            } else {
                crate::swipe::SETTLE
            };
            self.settle = (self.last != slots).then_some((now, duration));
        }
        let progress = self.settle.map_or(1., |(started, duration)| {
            let t = now.saturating_duration_since(started).as_secs_f32() / duration.as_secs_f32();
            crate::swipe::ease_out_cubic(t)
        });
        if progress < 1. {
            for (slot, old) in slots.iter_mut().zip(&self.from) {
                let mix = |a: f32, b: f32| a + (b - a) * progress;
                slot.left = mix(old.left, slot.left);
                slot.width = mix(old.width, slot.width);
                slot.center = mix(old.center, slot.center);
                slot.expansion = mix(old.expansion, slot.expansion);
                slot.focus = mix(old.focus, slot.focus);
            }
        } else {
            self.settle = None;
        }
        // Swiping only transfers focus within the selected workspace. Its
        // expansion keeps running even when a swipe stops or reverses.
        if compatible && let Input::Swipe { target, progress } = input {
            let lock = crate::swipe::LOCK / crate::swipe::COMMIT;
            let amount = ((progress - lock) / (1. - lock)).clamp(0., 1.);
            for slot in slots.iter_mut() {
                slot.focus += (f32::from(slot.id == target) - slot.focus) * amount;
            }
        }
        self.viewport = viewport;
        self.selected = selected;
        self.dragging = compatible && dragging;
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
    fn single_tab_and_its_number_are_centered_together() {
        let slots = layout(300., vec![(1, 0)], 1, 8.);
        assert_eq!(slots[0].width, 44.);
        assert_eq!(slots[0].center, 154.);
        assert!(layout(300., vec![(1, 0)], 99, 8.).is_empty());
    }

    #[test]
    fn groups_follow_map_order_and_only_reflow_on_workspace_changes() {
        let tabs = vec![(9, 2), (8, 0), (7, 1), (6, 0), (5, 2), (4, 0)];
        let slots = layout(270., tabs.clone(), 6, 8.);
        assert_eq!(
            slots.iter().map(|s| s.id).collect::<Vec<_>>(),
            [8, 6, 4, 7, 9, 5]
        );
        assert_eq!(
            slots.iter().map(|s| s.group_start).collect::<Vec<_>>(),
            [0, 0, 0, 3, 4, 4]
        );
        let step = |i: usize| slots[i + 1].center - slots[i].center;
        assert_eq!(step(0), OPEN_PITCH);
        assert_eq!(step(4), COMPACT_PITCH);
        assert!(step(4) <= step(0) / 2.);
        assert!(step(2) > step(0) && step(3) > step(0));
        for (a, b) in slots.iter().zip(layout(270., tabs.clone(), 4, 8.)) {
            assert_eq!(
                *a,
                Slot {
                    focus: a.focus,
                    ..b
                }
            );
        }
        let next = layout(270., tabs, 5, 8.);
        assert_eq!(next[1].center - next[0].center, COMPACT_PITCH);
        assert_eq!(next[5].center - next[4].center, OPEN_PITCH);
        assert!(next[4].left - (next[3].left + next[3].width) >= 8.);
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
                            16.,
                        );
                        assert_eq!(slots.len(), n as usize);
                        let mut end = 0.;
                        for s in &slots {
                            assert!(s.width > 0. && s.width <= 2. * OUTER_HALF + 0.01);
                            assert!(s.left < s.center && s.center < s.left + s.width);
                            assert_eq!(s.focus, f32::from(s.id == selected));
                            assert_eq!(s.expansion, f32::from(s.id % groups == selected % groups));
                            assert!(s.left >= end - 0.01);
                            end = s.left + s.width;
                            assert!(end <= width + 0.01, "{end} > {width} at {n} / {groups}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn workspace_retarget_starts_at_last_paint_and_settles_exactly() {
        let mut motion = Motion::default();
        let now = Instant::now();
        let items = (0..9).map(|id| (id, id / 3)).collect::<Vec<_>>();
        let mut paint = |ms, selected| {
            let mut slots = layout(270., items.clone(), selected, 8.);
            let moving = motion.animate(
                &mut slots,
                270.,
                selected,
                Input::Idle,
                now + Duration::from_millis(ms),
                false,
            );
            for pair in slots.windows(2) {
                assert!(pair[0].left + pair[0].width <= pair[1].left + 0.001);
                assert!(pair[0].center < pair[1].center);
            }
            assert!((slots.iter().map(|s| s.focus).sum::<f32>() - 1.).abs() < 0.001);
            (slots, moving)
        };
        let (initial, _) = paint(0, 1);
        assert_eq!(paint(1, 5), (initial, true));
        let (mid, moving) = paint(70, 5);
        assert!(moving && mid[1].expansion > 0. && mid[1].expansion < 1.);
        assert_eq!(mid[1].expansion + mid[5].expansion, 1.);
        assert_eq!(paint(70, 7), (mid, true));
        assert_eq!(paint(400, 7), (layout(270., items.clone(), 7, 8.), false));
    }

    #[test]
    fn a_reversed_panel_swipe_does_not_rewind_the_workspace() {
        let mut motion = Motion::default();
        let now = Instant::now();
        let rows = vec![(1, 0), (2, 0), (3, 1), (4, 1)];
        let mut paint = |ms, selected, input| {
            let mut slots = layout(270., rows.clone(), selected, 8.);
            motion.animate(
                &mut slots,
                270.,
                selected,
                input,
                now + Duration::from_millis(ms),
                false,
            );
            slots
        };
        paint(0, 1, Input::Idle);
        paint(1, 3, Input::Idle);
        let middle = paint(49, 3, Input::Idle);
        let drag = paint(
            49,
            3,
            Input::Swipe {
                target: 4,
                progress: 1.,
            },
        );
        assert_eq!(drag[3].focus, 1.);
        assert_eq!(drag[3].center, middle[3].center);
        let reversed = paint(
            300,
            3,
            Input::Swipe {
                target: 3,
                progress: 0.,
            },
        );
        assert_eq!(reversed, layout(270., rows.clone(), 3, 8.));
        assert_eq!(paint(301, 3, Input::Idle), reversed);
    }

    #[test]
    fn changes_of_size_order_or_reduce_motion_snap_without_stale_slots() {
        let mut motion = Motion::default();
        let now = Instant::now();
        let mut tabs = (0..8).map(|id| (id, 0)).collect::<Vec<_>>();
        let mut paint = |width, id, tabs: &Vec<_>, reduced| {
            let mut slots = layout(width, tabs.clone(), id, 8.);
            let expected = slots.clone();
            let moving = motion.animate(&mut slots, width, id, Input::Idle, now, reduced);
            assert_eq!(slots == expected, !moving);
            moving
        };
        assert!(!paint(270., 0, &tabs, false));
        assert!(paint(270., 1, &tabs, false));
        assert!(!paint(200., 1, &tabs, false));
        tabs.swap(0, 3);
        assert!(!paint(200., 3, &tabs, false));
        tabs[7].1 = 1;
        assert!(!paint(200., 7, &tabs, false));
        assert!(paint(200., 1, &tabs, false));
        assert!(!paint(200., 6, &tabs, true));
    }
}
