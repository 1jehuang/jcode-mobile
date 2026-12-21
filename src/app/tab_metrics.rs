//! The session mark describes the conversation. Focus and activity are
//! separate strokes so neither can change the apparent size or progress.
use crate::{tabs::Slot, theme::Theme};
use gpui::Hsla;
use jcode_mobile_core::{SessionState, mobile_sync::SyncedSession, todos};

#[derive(Debug, Default, PartialEq)]
pub(super) struct Metrics {
    bytes: u64,
    done: usize,
    total: usize,
}

impl Metrics {
    pub(super) fn read(session: &SessionState, computer: Option<&SyncedSession>) -> Self {
        // A synced window may contain just the last few messages. A zero
        // message count, on the other hand, means only metadata was uploaded.
        let stored = computer
            .filter(|row| row.message_count != Some(0))
            .and_then(|row| row.transcript_bytes)
            .unwrap_or_default();
        let bytes = stored.max(session.transcript_bytes());
        // Only pair whole-plan counts with the computer's own todo snapshot,
        // never with a fallback replay of a different history window.
        let (done, total) = session
            .todo_state
            .as_ref()
            .and_then(|_| computer?.todo_progress())
            .unwrap_or_else(|| {
                // The card can merge in a legacy title. The strip only needs
                // the items, so never clone a full plan just to get its title.
                let snapshot = session
                    .todo_state
                    .as_ref()
                    .map(std::borrow::Cow::Borrowed)
                    .unwrap_or_else(|| todos::snapshot(session));
                let mut done = 0;
                let mut total = 0;
                for item in &snapshot.todos {
                    match todos::mark(item) {
                        todos::Mark::Cancelled => continue,
                        todos::Mark::Done => done += 1,
                        _ => (),
                    }
                    total += 1;
                }
                (done, total)
            });
        Self { bytes, done, total }
    }

    pub(super) fn complete(&self) -> bool {
        self.total > 0 && self.done == self.total
    }

    pub(super) fn height(&self) -> f32 {
        // A fixed scale keeps an unrelated tab opening or closing from
        // resizing every mark. Leave clearance for the dot and underline.
        (8. + 1.5 * (1. + self.bytes as f32 / 1024.).log2()).min(26.)
    }

    pub(super) fn ink(&self, t: &Theme) -> Hsla {
        t.todo_ink(self.done, self.total)
    }

    pub(super) fn describe(&self, label: &mut String) {
        use std::fmt::Write;
        if self.bytes > 0 {
            let _ = write!(label, ", about {} KB of history", self.bytes.div_ceil(1024));
        }
        if self.total == 0 {
            label.push_str(", no todos");
        } else {
            let _ = write!(label, ", {} of {} todos complete", self.done, self.total);
        }
    }
}

pub(super) fn mark_width(slot: &Slot) -> f32 {
    // Transfer emphasis to the whole workspace, not just the selected mark.
    slot.width.min(10.) * (0.3 + 0.3 * slot.expansion)
}

/// Left edge and opacity of the single workspace number. A long incoming
/// number waits for space between the actual strokes, not their tap targets.
pub(super) fn workspace_label(slots: &[Slot], start: usize, width: f32) -> (f32, f32) {
    let first = &slots[start];
    let right = first.center - mark_width(first) / 2.;
    let previous = slots[..start].last();
    let left = previous.map_or(0., |s| s.center + mark_width(s) / 2.);
    let space = (right - left - width).max(0.);
    let gap = if previous.is_some() {
        space / 2.
    } else {
        space
    };
    let x = (right - width - gap.min(9.)).max(0.);
    // Even a very dense strip should reach full contrast at rest.
    let fade = (space / (right - first.left).min(6.)).min(1.);
    (x, first.expansion * fade)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_long_workspace_label_fades_in_only_as_room_opens() {
        use crate::tabs::{Input, Motion, layout};
        use std::time::{Duration, Instant};
        let mut motion = Motion::default();
        let now = Instant::now();
        let rows = (0..11).map(|i| (i, i)).collect::<Vec<_>>();
        let mut before = layout(264., rows.clone(), 0, 8.);
        motion.animate(&mut before, 264., 0, Input::Idle, now, false);
        let mut previous = 0.;
        for ms in (0..=240).step_by(4) {
            let mut slots = layout(264., rows.clone(), 10, 40.);
            motion.animate(
                &mut slots,
                264.,
                10,
                Input::Idle,
                now + Duration::from_millis(ms),
                false,
            );
            let (x, opacity) = workspace_label(&slots, 10, 40.);
            if opacity > 0. {
                assert!(x >= slots[9].center + mark_width(&slots[9]) / 2.);
                assert!(x + 40. <= slots[10].center - mark_width(&slots[10]) / 2.);
            }
            assert!((0.0..0.25).contains(&(opacity - previous)));
            previous = opacity;
        }
        assert_eq!(previous, 1.);
    }

    #[test]
    fn heights_are_bounded_and_distinguish_history_across_orders_of_magnitude() {
        let heights = [0, 1024, 16 << 10, 256 << 10, 4 << 20, u64::MAX].map(|bytes| {
            Metrics {
                bytes,
                ..Default::default()
            }
            .height()
        });
        assert_eq!(heights[0], 8.);
        assert!(heights[..5].windows(2).all(|w| w[1] > w[0]));
        assert_eq!(heights[5], 26.);
        assert_eq!(heights[4], heights[5]);
    }

    #[test]
    fn empty_through_complete_uses_the_theme_metric_ramp() {
        use jcode_gpui_components::pinned_todo::Decorations;
        for theme in [Theme::pure_black(), Theme::paper(), Theme::light_neutral()] {
            let (green, amber, red) = theme.metric_colors();
            let color = |done, total| {
                Metrics {
                    bytes: 0,
                    done,
                    total,
                }
                .ink(&theme)
            };
            assert_eq!(color(0, 0), red);
            assert_eq!(color(0, 4), red);
            assert_eq!(color(2, 4), amber);
            assert_eq!(color(4, 4), green);
            assert_eq!(color(1, 4), red.blend(amber.opacity(0.5)));
            assert_eq!(color(3, 4), amber.blend(green.opacity(0.5)));
            for (done, total) in [(0, 0), (0, 4), (1, 4), (2, 4), (5005, 5027), (4, 4)] {
                assert_eq!(theme.progress_color(done, total), Some(color(done, total)));
            }
        }
    }

    #[test]
    fn computer_uses_whole_history_and_plan_not_the_projected_window() {
        let mut computer: SyncedSession = serde_json::from_value(json!({
            "source":"local", "session_id":"work", "live":true,
            "message_count":240, "transcript_bytes":65536,
            "todo_progress":{"done":40,"total":50},
            "todos":[{"id":"1","content":"Next step","status":"pending","priority":"high"}]
        }))
        .unwrap();
        let mut session = SessionState::default();
        session.todo_state = computer.todo_snapshot();
        let metrics = Metrics::read(&session, Some(&computer));
        assert_eq!(
            metrics,
            Metrics {
                bytes: 65536,
                done: 40,
                total: 50
            }
        );
        let mut label = String::from("Work");
        metrics.describe(&mut label);
        assert_eq!(
            label,
            "Work, about 64 KB of history, 40 of 50 todos complete"
        );

        computer.message_count = Some(0);
        session.todo_state = None;
        assert_eq!(Metrics::read(&session, Some(&computer)), Metrics::default());
    }

    #[test]
    fn replay_and_snapshot_exclude_cancelled_todos_and_respect_explicit_clear() {
        let mut session = SessionState::default();
        session.apply_synced_messages(
            serde_json::from_value(json!([
                {"seq":1,"role":"assistant","text":"","tool_calls":[{
                    "id":"t","name":"todo","input":{"todos":[
                        {"name":"Ship","status":"completed"},
                        {"name":"Skip","status":"cancelled"}
                    ]}
                }]},
                {"seq":2,"role":"tool","text":"","tool_results":[{
                    "tool_use_id":"t","content":"ok","is_error":false
                }]}
            ]))
            .unwrap(),
        );
        let replay = Metrics::read(&session, None);
        assert_eq!((replay.done, replay.total), (1, 1));
        assert!(replay.bytes > 0);
        session.todo_state = Some(todos::snapshot(&session).into_owned());
        assert_eq!(Metrics::read(&session, None), replay);
        session.todo_state = Some(Default::default());
        let cleared = Metrics::read(&session, None);
        assert_eq!((cleared.done, cleared.total), (0, 0));
    }
}
