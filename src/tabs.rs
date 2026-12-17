//! A centered row of session tabs. Crowded rows scroll instead of hiding labels.

pub const TAB_GAP: f32 = 6.0;
pub const TAB_HEIGHT: f32 = 28.0;
const TAB_MIN: f32 = 80.0;
const ACTIVE_EXTRA: f32 = 8.0;
const ACTIVE_MAX: f32 = 208.0;

/// Hold then slide one session per 44px. Anchor to the original tab so
/// animated tab widths cannot cause selection to oscillate under the finger.
pub fn scrub_index(origin: usize, count: usize, dx: f32) -> usize {
    let steps = (dx / 44.0).trunc() as isize;
    origin.saturating_add_signed(steps).min(count.saturating_sub(1))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabGeometry {
    pub left: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, Debug)]
struct TabLayout {
    start: f32,
    active_width: f32,
    inactive_width: f32,
    step: f32,
}

/// Keep labels readable and each cell independently tappable on compact phones.
/// Only the tab viewport scrolls; the menu and new-session controls stay put.
pub fn strip_width(viewport: f32, count: usize, positioned: bool) -> f32 {
    // Give workspace captions extra room, but budget for a full pair including
    // the selected tab's growth and the gap between targets.
    let cell = if positioned {
        ((viewport - TAB_GAP - ACTIVE_EXTRA) / 2.).clamp(TAB_MIN, 112.)
    } else {
        TAB_MIN
    };
    viewport.max(count as f32 * cell + count.saturating_sub(1) as f32 * TAB_GAP)
}

/// Keep the selection centered when possible. If that would cut off both
/// neighbors, center the selected tab and its successor together instead.
/// Clamping at the end of the strip reveals the last tab's predecessor.
pub fn reveal_offset(viewport: f32, track: f32, tabs: &[TabGeometry], selected: usize) -> f32 {
    let Some(tab) = tabs.get(selected) else { return 0. };
    let mut x = tab.left + (tab.width - viewport) / 2.;
    if let Some(next) = tabs.get(selected + 1) {
        let right = next.left + next.width;
        if right > x + viewport && right - tab.left <= viewport {
            x = (tab.left + right - viewport) / 2.;
        }
    }
    x.clamp(0., track - viewport)
}

impl TabLayout {
    fn new(available: f32, count: usize) -> Self {
        let count = count.max(1);
        let cells = (available - TAB_GAP * (count - 1) as f32).max(0.);
        let extra = if count == 1 { 0. } else { ACTIVE_EXTRA.min(cells / count as f32 * 0.1) };
        let inactive_width = ((cells - extra) / count as f32).clamp(0., ACTIVE_MAX - extra);
        let active_width = inactive_width + extra;
        let step = inactive_width + TAB_GAP;
        let used = active_width + step * (count - 1) as f32;
        Self { start: (available - used).max(0.) / 2., active_width, inactive_width, step }
    }

    fn geometry(self, position: usize, selected: usize) -> TabGeometry {
        TabGeometry {
            left: self.start
                + self.step * position.min(selected) as f32
                + if position > selected {
                    self.active_width - self.inactive_width + self.step * (position - selected) as f32
                } else {
                    0.0
                },
            width: if position == selected { self.active_width } else { self.inactive_width },
            height: if position == selected { TAB_HEIGHT } else { TAB_HEIGHT - 2.0 },
        }
    }
}

pub fn layout(available: f32, count: usize, selected: usize) -> Vec<TabGeometry> {
    let l = TabLayout::new(available, count);
    (0..count).map(|i| l.geometry(i, selected)).collect()
}

/// Transfer the selected pill's size to its neighbor under the finger.
/// Interpolating whole layouts also keeps neighboring outlines in bounds.
pub fn swipe_layout(available: f32, count: usize, selected: usize, destination: usize, progress: f32) -> Vec<TabGeometry> {
    let progress = progress.clamp(0.0, 1.0);
    if progress == 0.0 {
        return layout(available, count, selected);
    }
    if progress == 1.0 {
        return layout(available, count, destination);
    }
    let target = layout(available, count, destination);
    layout(available, count, selected).into_iter().zip(target).map(|(from, to)| {
        TabGeometry {
            left: from.left + (to.left - from.left) * progress,
            width: from.width + (to.width - from.width) * progress,
            height: from.height + (to.height - from.height) * progress,
        }
    }).collect()
}

/// Left tabs first, right tabs from the far end inward, focused tab on top.
pub fn paint_order(count: usize, selected: usize) -> Vec<usize> {
    (0..selected).chain((selected + 1..count).rev()).chain(std::iter::once(selected)).collect()
}

/// Critically damped-ish easing toward targets; returns true while moving.
pub fn step_toward(current: &mut TabGeometry, target: TabGeometry, dt: f32) -> bool {
    if crate::system::reduce_motion() {
        *current = target;
        return false;
    }
    let k = 1.0 - (-dt * 18.0).exp();
    let mut moving = false;
    for (c, t) in [
        (&mut current.left, target.left),
        (&mut current.width, target.width),
        (&mut current.height, target.height),
    ] {
        let d = t - *c;
        if d.abs() < 0.3 {
            *c = t;
        } else {
            *c += d * k;
            moving = true;
        }
    }
    moving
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
    fn swipe_morph_transfers_size_and_stays_bounded_in_both_directions() {
        for viewport in [40., 240., 500.] {
            for count in 2_usize..20 {
                let width = strip_width(viewport, count, false);
                for selected in 0..count {
                    for destination in [selected.saturating_sub(1), (selected + 1).min(count - 1)] {
                        let from = layout(width, count, selected);
                        let to = layout(width, count, destination);
                        assert_eq!(swipe_layout(width, count, selected, destination, -1.), from);
                        assert_eq!(swipe_layout(width, count, selected, destination, 2.), to);
                        for progress in [0.25, 0.5, 0.75] {
                            let geometry = swipe_layout(width, count, selected, destination, progress);
                            for (i, g) in geometry.iter().enumerate() {
                                assert!(g.left >= -0.01 && g.left + g.width <= width + 0.01);
                                assert!((g.width - (from[i].width + (to[i].width - from[i].width) * progress)).abs() < 0.001);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn single_tab_is_capped_and_centered() {
        let g = layout(300.0, 1, 0);
        assert_eq!(g[0].width, 208.0);
        assert_eq!(g[0].left, 46.0);
    }

    #[test]
    fn crowded_tabs_preserve_readable_labels_and_separate_hit_targets() {
        for (viewport, positioned) in [
            (200., false), (200., true), (270., false), (270., true), (390., false), (700., false),
        ] {
            for n in 2..40 {
                let track = strip_width(viewport, n, positioned);
                for sel in 0..n {
                    let g = layout(track, n, sel);
                    assert!(g.iter().all(|t| t.width >= 76. && t.left >= -0.01 && t.left + t.width <= track + 0.01));
                    assert!(g.windows(2).all(|w| w[1].left - w[0].left - w[0].width >= TAB_GAP - 0.01));
                    let x = reveal_offset(viewport, track, &g, sel);
                    let visible = |t: &TabGeometry| t.left >= x - 0.01 && t.left + t.width <= x + viewport + 0.01;
                    assert!(visible(&g[sel]));
                    assert!(g.get(sel + 1).is_some_and(visible) || (sel > 0 && visible(&g[sel - 1])));
                }
            }
        }
    }
}
