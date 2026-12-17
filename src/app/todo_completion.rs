//! A completed plan is part of the conversation, not another pinned panel.
//! Keep it outside the API history and message hit targets. Both the focused
//! chat and its inert swipe preview place it under the same answer.
use super::*;
use jcode_mobile_core::todos::{self, FinishedLane, Mark};

#[derive(Default)]
pub(super) struct Placement {
    pub pinned: Option<AnyElement>,
    after: Option<u64>,
    report: Option<AnyElement>,
}

impl Placement {
    pub fn pinned(card: AnyElement) -> Self {
        Self {
            pinned: Some(card),
            ..Default::default()
        }
    }

    pub fn completed(entries: &[TranscriptEntry], card: AnyElement) -> Self {
        // Lazy computer tabs can have an authoritative snapshot before the
        // first page arrives. Do not manufacture a fake transcript entry.
        let Some(last) = entries.last() else {
            return Self::pinned(card);
        };
        let anchor = todos::last_change(entries)
            .map(|index| {
                entries[index + 1..]
                    .iter()
                    .take_while(|e| !crate::transcript_notice::is_prompt(e))
                    .last()
                    .unwrap_or(&entries[index])
            })
            .unwrap_or(last);
        Self {
            pinned: None,
            after: Some(anchor.id),
            report: Some(card),
        }
    }

    /// The message's cached height excludes the report. Treat that one row
    /// as variable so a prepend or expansion cannot cull visible neighbors.
    pub fn height(&self, id: u64, height: Option<gpui::Pixels>) -> Option<gpui::Pixels> {
        if self.after == Some(id) { None } else { height }
    }

    pub fn take_after(&mut self, id: u64) -> Option<AnyElement> {
        if self.after == Some(id) {
            self.report.take()
        } else {
            None
        }
    }
}

pub(super) fn summary(
    title: Option<&str>,
    lanes: &[FinishedLane],
    finished_at_ms: Option<u64>,
    t: &Theme,
) -> gpui::Div {
    let dark = t.background.l < 0.5;
    let purple = gpui::rgb(if dark { 0xc4a8ee } else { 0x694293 }).into();
    let green: Hsla = gpui::rgb(if dark { 0x67bc70 } else { 0x318343 }).into();
    let now = sidebar::now_ms();
    let when = finished_at_ms
        .filter(|&ms| ms > 0 && ms <= now)
        .map(|ms| format!("finished {}", sidebar::time_ago(ms, now)))
        .unwrap_or_else(|| "finished".into());
    let title = title.map(str::trim).filter(|s| !s.is_empty());
    let title = title.unwrap_or("Todo completion");
    let mut report = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(8.))
                .pb(px(1.))
                .child(
                    label(title.to_owned(), purple, 13.)
                        .font_weight(gpui::FontWeight::BOLD)
                        .min_w_0()
                        .flex_1()
                        .truncate(),
                )
                .child(label(when, t.text_secondary, 10.5).flex_none()),
        );
    for lane in lanes {
        let cancelled = lane.marks.iter().all(|m| *m == Mark::Cancelled);
        let mut dots = div()
            .min_w_0()
            .flex_1()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(2.));
        for mark in &lane.marks {
            dots = dots.child(
                div()
                    .flex_none()
                    .size(px(7.))
                    .rounded_full()
                    .when(*mark == Mark::Cancelled, |d| {
                        d.border_1().border_color(t.text_muted)
                    })
                    .when(*mark == Mark::Done, |d| d.bg(green)),
            );
        }
        report = report.child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    label(
                        if cancelled { "○" } else { "✓" },
                        if cancelled { t.text_secondary } else { t.ok },
                        13.,
                    )
                    .flex_none()
                    .w(px(12.)),
                )
                .child(
                    label(lane.label.clone(), purple, 12.5)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .w(gpui::relative(0.49))
                        .min_w_0()
                        .truncate(),
                )
                .child(dots),
        );
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::navigation_coverage::{draw, mount, tap};
    use gpui::TestAppContext;
    use jcode_mobile_core::mobile_sync::SyncedSession;
    use serde_json::json;

    #[gpui::test]
    fn pinned_todo_keeps_intent_and_progress_when_tapped(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1.6, true, true);
        let (view, cx) = mount(cx);
        cx.simulate_resize(gpui::size(px(320.), px(568.)));
        view.update(cx, |app, cx| {
            app.device = Some((320., 568.));
            app.seed_todo_demo(false);
            cx.notify();
        });
        draw(cx);
        let compact = cx.debug_bounds("pinned-todos").unwrap();
        assert!(cx.debug_bounds("pinned-todo-intent-state").is_none());
        let text = cx.debug_bounds("pinned-todo-intention").unwrap();
        let progress = cx.debug_bounds("pinned-todo-count").unwrap();
        assert!(text.top() >= compact.top() && text.right() <= compact.right());
        assert!(progress.top() >= text.bottom() && progress.right() <= compact.right());
        assert!(cx.debug_bounds("pinned-todo-blocker").unwrap().bottom() <= compact.bottom());
        assert!(cx.debug_bounds("pinned-todo-phase-1").is_none());
        tap(cx, "pinned-todo-chevron");
        draw(cx);
        assert!(cx.debug_bounds("pinned-todo-phase-1").is_some());
        assert!(cx.debug_bounds("pinned-todo-intention").is_some());
        assert!(cx.debug_bounds("pinned-todo-intent-state").is_none());
        tap(cx, "pinned-todo-chevron");
        draw(cx);
        assert_eq!(cx.debug_bounds("pinned-todos").unwrap(), compact);
        assert!(cx.debug_bounds("pinned-todo-phase-1").is_none());
    }

    #[gpui::test]
    fn pinned_todo_limits_intent_and_long_plans_at_phone_widths(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        for (width, scale, light) in [(320., 1.6, true), (390., 1., false)] {
            let _settings = crate::system::settings_fixture(scale, true, light);
            cx.simulate_resize(gpui::size(px(width), px(640.)));
            view.update(cx, |app, cx| {
                app.device = Some((width, 640.));
                let mut snapshot = Default::default();
                todos::apply(&mut snapshot, r#"{"plan":{"title":"Fallback","user_intention":"Review","understands_user_intent":"partial"},"todos":[{"name":"Check layout","status":"in_progress"}]}"#);
                app.session.todo_state = Some(snapshot);
                cx.notify();
            });
            draw(cx);
            let short = cx.debug_bounds("pinned-todo-intention").unwrap();
            let single = cx.debug_bounds("todo-card-body").unwrap();
            view.update(cx, |app, cx| {
                let snapshot = app.session.todo_state.as_mut().unwrap();
                snapshot.plan.user_intention = Some(
                    "Review the mobile layout for accessibility\nand text wrapping.\n".repeat(12),
                );
                let mut task = snapshot.todos[0].clone();
                task.content = "Check the layout on narrow phones\n".repeat(20);
                task.group = Some("Long lane ".repeat(20));
                snapshot.todos = (1..=120)
                    .map(|i| {
                        let mut task = task.clone();
                        task.stage = Some(i);
                        task
                    })
                    .collect();
                cx.notify();
            });
            draw(cx);
            let card = cx.debug_bounds("pinned-todos").unwrap();
            let intent = cx.debug_bounds("pinned-todo-intention").unwrap();
            let progress = cx.debug_bounds("pinned-todo-progress").unwrap();
            let body = cx.debug_bounds("todo-card-body").unwrap();
            assert!(
                intent.size.height > short.size.height,
                "{intent:?} vs {short:?}"
            );
            assert!(
                intent.size.height <= short.size.height * 2. + px(1.),
                "{intent:?} vs {short:?}"
            );
            assert!(intent.bottom() <= progress.top() && progress.bottom() <= body.top());
            assert!(
                body.size.height <= single.size.height + px(1.),
                "{body:?} vs {single:?}"
            );
            assert!(body.bottom() <= card.bottom() && card.right() <= px(width));
            let mut left = progress.left();
            for key in [
                "pinned-todo-current",
                "pinned-todo-rail",
                "pinned-todo-count",
                "pinned-todo-chevron",
            ] {
                let bounds = cx.debug_bounds(key).unwrap();
                assert!(
                    bounds.left() >= left && bounds.right() <= progress.right(),
                    "{key} {bounds:?} in {progress:?}"
                );
                assert!(bounds.top() >= progress.top() && bounds.bottom() <= progress.bottom());
                left = bounds.right();
            }
        }
    }

    #[gpui::test]
    fn pinned_todo_legacy_title_does_not_invent_intent(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            let mut snapshot = Default::default();
            todos::apply(&mut snapshot, r#"{"plan":{"title":"Review"},"todos":[{"name":"Look at changes","status":"pending"}]}"#);
            app.session.todo_state = Some(snapshot);
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("pinned-todo-intention").is_some());
        assert!(cx.debug_bounds("pinned-todo-intent-state").is_none());
    }

    #[gpui::test]
    fn completed_report_follows_reply_toggles_details_and_reopens(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            let wire: SyncedSession = serde_json::from_value(json!({
                "source":"local", "session_id":"archive", "title":"Review mobile",
                "todos":[{"id":"1","content":"Check","group":"review","status":"completed","priority":"high"},
                    {"id":"2","content":"Release","group":"ship","status":"cancelled","priority":"high"}]
            })).unwrap();
            app.session.todo_state = wire.todo_snapshot();
            app.session.session_title = wire.title;
            app.session.apply_synced_messages(serde_json::from_value(json!([
                {"seq":1,"role":"assistant","text":"","tool_calls":[{"name":"todo","id":"a","input":{"update":[{"name":"Check","status":"completed"}]}}]},
                {"seq":2,"role":"tool","text":"","tool_results":[{"tool_use_id":"a","content":"ok"}]},
                {"seq":3,"role":"assistant","text":"Review complete"},
                {"seq":4,"role":"user","text":"Next project"}
            ])).unwrap());
            cx.notify();
        });
        draw(cx);
        let report = cx
            .debug_bounds("todo-completion")
            .expect("completed summary");
        assert!(cx.debug_bounds("pinned-todos").is_none());
        assert!(report.top() >= cx.debug_bounds("entry-3").unwrap().bottom());
        assert!(report.bottom() <= cx.debug_bounds("entry-4").unwrap().top());
        assert!(report.right() <= px(390.) && report.size.height >= px(44.));
        tap(cx, "todo-completion");
        draw(cx);
        assert!(cx.debug_bounds("todo-completion").unwrap().size.height > report.size.height);
        tap(cx, "todo-completion");
        draw(cx);
        assert_eq!(cx.debug_bounds("todo-completion").unwrap(), report);
        view.update(cx, |app, cx| {
            app.session.todo_state.as_mut().unwrap().todos[0].status = "in_progress".into();
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("todo-completion").is_none());
        tap(cx, "pinned-todos");
        view.update(cx, |app, cx| {
            assert!(app.todos_expanded);
            app.session.todo_state.as_mut().unwrap().todos.clear();
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("pinned-todos").is_none());
        assert!(cx.debug_bounds("todo-completion").is_none());
    }
}
