//! Fixed session slots. Only the viewport and focus colors move, so text,
//! ink outlines, spinners and hit targets never reflow under the finger.

use std::time::Instant;

const TAB_GAP: f32 = 6.;
pub const TAB_HEIGHT: f32 = 28.;
const TAB_MIN: f32 = 80.;
const TAB_MAX: f32 = 208.;

/// Hold then slide one session per 44px, anchored to the original tab.
pub fn scrub_index(origin: usize, count: usize, dx: f32) -> usize {
    let steps = (dx / 44.).trunc() as isize;
    origin
        .saturating_add_signed(steps)
        .min(count.saturating_sub(1))
}

#[derive(Clone, Copy, Debug)]
pub struct Strip {
    viewport: f32,
    count: usize,
    start: f32,
    pub track: f32,
    pub width: f32,
}

impl Strip {
    pub fn new(viewport: f32, count: usize) -> Self {
        let gaps = TAB_GAP * count.saturating_sub(1) as f32;
        let width = ((viewport - gaps) / count.max(1) as f32).clamp(TAB_MIN, TAB_MAX);
        let used = width * count as f32 + gaps;
        Self {
            viewport,
            count,
            start: (viewport - used).max(0.) / 2.,
            track: viewport.max(used),
            width,
        }
    }

    pub fn left(self, index: usize) -> f32 {
        self.start + index as f32 * (self.width + TAB_GAP)
    }

    /// Center the selection, or a pair on phones too narrow to fit both
    /// neighbors. Clamping at the end exposes the last tab's predecessor.
    fn reveal(self, index: usize) -> f32 {
        let pair = 2. * self.width + TAB_GAP;
        let span = if index + 1 < self.count
            && self.viewport >= pair
            && self.viewport < pair + TAB_GAP + self.width
        {
            pair
        } else {
            self.width
        };
        (self.left(index) + (span - self.viewport) / 2.).clamp(0., self.track - self.viewport)
    }
}

/// The native handle remains the sole source of truth for pans and flings.
/// Remember what we *painted*, not just the logical selection's reveal point.
pub struct Anchor {
    viewport: f32,
    selected: usize,
    offset: f32,
    motion: Motion,
}

#[derive(Clone, Copy)]
enum Motion {
    Rest,
    Drag {
        origin: f32,
        landed: Option<usize>,
    },
    Settle {
        from: f32,
        to: f32,
        started: Instant,
    },
}

#[derive(Default)]
pub struct Highlight {
    from: f32,
    value: f32,
}

pub struct Frame {
    pub offset: f32,
    pub moving: bool,
    target: usize,
    restart: bool,
    progress: f32,
}

impl Frame {
    /// Cross-fade the same stable pills over the same curve as the viewport.
    /// Retarget from the last painted weight even on rapid taps or reversals.
    pub fn emphasis(&self, index: usize, highlight: &mut Highlight) -> f32 {
        if self.restart {
            highlight.from = highlight.value;
        }
        let to = if index == self.target { 1. } else { 0. };
        highlight.value = interpolate(highlight.from, to, self.progress);
        highlight.value
    }
}

fn interpolate(from: f32, to: f32, progress: f32) -> f32 {
    if progress >= 1. {
        to
    } else {
        from + (to - from) * progress
    }
}

impl Strip {
    pub fn frame(
        self,
        anchor: &mut Option<Anchor>,
        selected: usize,
        preview: Option<(usize, f32)>,
        native_offset: f32,
        now: Instant,
        reduce_motion: bool,
    ) -> Frame {
        let native = native_offset.clamp(0., self.track - self.viewport);
        let reveal = self.reveal(selected);
        let mut frame = Frame {
            offset: native,
            moving: false,
            target: selected,
            restart: false,
            progress: 1.,
        };
        let mut motion = Motion::Rest;
        if let Some(old) = anchor.as_ref().filter(|old| old.viewport == self.viewport) {
            let changed = old.selected != selected;
            let manual = (native_offset - old.offset).abs() > 0.01;
            // A distant jump from the session list need not fly through a
            // screenful of unrelated sessions. Adjacent switches always glide.
            let distant =
                old.selected.abs_diff(selected) > 1 && (reveal - native).abs() > self.viewport;
            if reduce_motion || distant {
                if changed || !matches!(old.motion, Motion::Rest) {
                    frame.offset = reveal;
                }
            } else if let Some((target, progress)) = preview {
                let origin = match old.motion {
                    Motion::Drag { origin, .. } => origin,
                    _ => {
                        frame.restart = true;
                        native
                    }
                };
                // Swipe::feed locks only after 24pt. Don't jump a fifth of a
                // slot on the first recognized sample, or on a reversal.
                let lock = 24. / crate::swipe::COMMIT;
                frame.progress = ((progress - lock) / (1. - lock)).clamp(0., 1.);
                frame.target = target;
                frame.offset = interpolate(origin, self.reveal(target), frame.progress);
                motion = Motion::Drag {
                    origin,
                    landed: (frame.progress == 1.).then_some(target),
                };
            } else {
                let settle = match old.motion {
                    Motion::Drag {
                        landed: Some(id), ..
                    } if selected == id => None,
                    _ if changed => Some(reveal),
                    Motion::Drag { origin, .. } => Some(if manual { native } else { origin }),
                    _ => None,
                };
                if let Some(to) = settle {
                    // A lift can arrive before the final drag frame. Never
                    // substitute the intended endpoint for the painted offset.
                    frame.restart = true;
                    frame.progress = 0.;
                    frame.moving = true;
                    motion = Motion::Settle {
                        from: native,
                        to,
                        started: now,
                    };
                } else if let Motion::Settle {
                    mut from,
                    mut to,
                    started,
                } = old.motion
                {
                    if manual {
                        // The first native delta wins permanently, including
                        // momentum. Finish only the color fade, not the reveal.
                        from = native;
                        to = native;
                    }
                    let t = now.saturating_duration_since(started).as_secs_f32()
                        / crate::swipe::SETTLE.as_secs_f32();
                    if t < 1. {
                        frame.progress = crate::swipe::ease_out_cubic(t);
                        frame.moving = true;
                        motion = Motion::Settle { from, to, started };
                    }
                    frame.offset = interpolate(from, to, frame.progress);
                }
            }
        } else {
            frame.offset = reveal;
        }
        // Background sessions may close while a reveal is in flight.
        frame.offset = frame.offset.clamp(0., self.track - self.viewport);
        *anchor = Some(Anchor {
            viewport: self.viewport,
            selected,
            offset: frame.offset,
            motion,
        });
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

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
        let strip = Strip::new(300., 1);
        assert_eq!(strip.width, 208.);
        assert_eq!(strip.left(0), 46.);
    }

    #[test]
    fn crowded_tabs_preserve_readable_labels_and_separate_hit_targets() {
        for viewport in [166., 200., 240., 252., 270., 390., 700.] {
            for count in 2..40 {
                let s = Strip::new(viewport, count);
                assert!(s.width >= TAB_MIN);
                for i in 0..count {
                    let x = s.reveal(i);
                    let visible =
                        |j| s.left(j) >= x - 0.01 && s.left(j) + s.width <= x + viewport + 0.01;
                    assert!(visible(i));
                    assert!((i + 1 < count && visible(i + 1)) || (i > 0 && visible(i - 1)));
                    if i > 0 {
                        assert!(s.left(i) - s.left(i - 1) >= s.width + TAB_GAP - 0.01);
                    }
                }
            }
        }
    }

    #[test]
    fn drag_and_commit_transfer_focus_without_a_jump_or_a_second_animation() {
        let s = Strip::new(270., 10);
        let now = Instant::now();
        for destination in [3, 5] {
            let mut anchor = None;
            let mut current = Highlight::default();
            let mut next = Highlight::default();
            let start = s.frame(&mut anchor, 4, None, 0., now, false);
            assert_eq!(start.emphasis(4, &mut current), 1.);
            let from = start.offset;
            let to = s.reveal(destination);
            let mut x = from;
            for progress in [0.2, 0.6, 0.8, 1.] {
                let f = s.frame(&mut anchor, 4, Some((destination, progress)), x, now, false);
                let focus = f.emphasis(destination, &mut next);
                assert!((f.emphasis(4, &mut current) + focus - 1.).abs() < 0.001);
                assert!((f.offset - interpolate(from, to, focus)).abs() < 0.001);
                assert!((to - f.offset).abs() <= (to - x).abs());
                if progress == 0.2 {
                    assert_eq!(f.offset, from);
                }
                x = f.offset;
            }
            let commit = s.frame(&mut anchor, destination, None, x, now, false);
            assert_eq!(x, to);
            assert_eq!(commit.offset, x);
            assert_eq!(commit.emphasis(destination, &mut next), 1.);
            assert!(!commit.moving);
        }
    }

    #[test]
    fn interrupted_swipe_settles_from_last_paint_to_commit_or_manual_origin() {
        let s = Strip::new(200., 9);
        let now = Instant::now();
        for selection in [3, 4] {
            let mut anchor = None;
            s.frame(&mut anchor, 3, None, 0., now, false);
            let manual = 201.25;
            let drag = s.frame(&mut anchor, 3, Some((4, 0.6)), manual, now, false);
            let release = s.frame(&mut anchor, selection, None, drag.offset, now, false);
            assert_eq!(release.offset, drag.offset);
            assert!(release.moving);
            let target = if selection == 3 { manual } else { s.reveal(4) };
            let mut x = release.offset;
            for ms in [8, 16, 33, 60, 110, 160] {
                let f = s.frame(
                    &mut anchor,
                    selection,
                    None,
                    x,
                    now + Duration::from_millis(ms),
                    false,
                );
                assert!((target - f.offset).abs() < (target - x).abs());
                assert_eq!(f.moving, ms < 160);
                x = f.offset;
            }
            assert_eq!(x, target);
        }
    }

    #[test]
    fn retarget_is_continuous_and_native_scroll_and_momentum_win() {
        let s = Strip::new(270., 12);
        let mut anchor = None;
        let now = Instant::now();
        let mut frame = |selection, x, ms| {
            s.frame(
                &mut anchor,
                selection,
                None,
                x,
                now + Duration::from_millis(ms),
                false,
            )
        };
        let x = frame(4, 0., 0).offset;
        assert_eq!(frame(5, x, 1).offset, x);
        let mid = frame(5, x, 41).offset;
        assert!(mid > x && mid < s.reveal(5));
        assert_eq!(frame(4, mid, 45).offset, mid);
        let x = frame(4, mid, 65).offset;
        assert!(x < mid);
        for (dt, delta) in [
            (70, 12.),
            (80, 12.),
            (100, 24.),
            (120, 32.),
            (220, 35.),
            (500, 35.),
        ] {
            assert_eq!(frame(4, x + delta, dt).offset, x + delta);
        }
    }

    #[test]
    fn reduced_motion_skips_preview_and_reveals_only_on_focus_or_resize() {
        let s = Strip::new(270., 10);
        let mut anchor = None;
        let now = Instant::now();
        s.frame(&mut anchor, 3, None, 0., now, true);
        let drag = s.frame(&mut anchor, 3, Some((4, 0.8)), 91., now, true);
        assert_eq!(drag.offset, 91.);
        let end = s.frame(&mut anchor, 4, None, 91., now, true);
        assert_eq!(end.offset, s.reveal(4));
        assert!(!end.moving);
        let wide = Strip::new(390., 10);
        assert_eq!(
            wide.frame(&mut anchor, 4, None, end.offset, now, true)
                .offset,
            wide.reveal(4)
        );
    }
}
