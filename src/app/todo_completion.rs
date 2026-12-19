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

pub(super) enum Completion {
    Lanes(Vec<FinishedLane>),
    Count(usize),
}

pub(super) fn finished(
    snapshot: &jcode_mobile_core::jcode_sdk::todo::TodoSnapshot,
    progress: Option<(usize, usize)>,
) -> Option<Completion> {
    // A projected completion carries only the tail. Don't present those
    // lanes as the whole plan or build thousands of dots for full SDK lists.
    if let Some((done, total)) = progress {
        return (done == total).then_some(Completion::Count(done));
    }
    if snapshot.todos.len() <= 64 {
        return todos::finished_lanes(snapshot).map(Completion::Lanes);
    }
    let mut done = 0;
    for item in &snapshot.todos {
        match todos::mark(item) {
            Mark::Done => done += 1,
            Mark::Cancelled => (),
            _ => return None,
        }
    }
    Some(Completion::Count(done))
}

pub(super) fn summary(
    title: Option<&str>,
    completion: &Completion,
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
    let lanes = match completion {
        Completion::Count(done) => {
            let (text, color) = if *done == 0 {
                ("Cancelled".to_owned(), t.text_secondary)
            } else {
                (format!("✓ {done}/{done} completed"), green)
            };
            return report
                .child(label(text, color, 12.5).debug_selector(|| "todo-completion-count".into()));
        }
        Completion::Lanes(lanes) => lanes,
    };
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

    fn projected_plan(done: usize) -> SyncedSession {
        let first = if done == 5027 { 5027 - 8 } else { done };
        let items: Vec<_> = (first..5027).map(|i| json!({
            "id":i.to_string(), "content":format!("Task {i}"), "priority":"high",
            "status":if i < done { "completed" } else if i == done { "in_progress" } else { "pending" },
            "group":format!("Lane {}", i % 7), "stage":(i % 7) % 4 + 1
        })).collect();
        serde_json::from_value(json!({
            "source":"local", "session_id":"left", "live":true,
            "todo_plan":{"title":"Fixture", "user_intention":"Check the leftmost plan"},
            "todo_progress":{"done":done,"total":5027}, "todos":items
        }))
        .unwrap()
    }

    #[gpui::test]
    fn full_sdk_plan_has_the_same_compact_count_as_the_projected_window(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1.6, true, true);
        let (view, cx) = mount(cx);
        cx.simulate_resize(gpui::size(px(320.), px(568.)));
        view.update(cx, |app, cx| {
            app.device = Some((320., 568.));
            let mut snapshot = projected_plan(5005).todo_snapshot().unwrap();
            let mut task = snapshot.todos[0].clone();
            task.status = "completed".into();
            snapshot.todos.splice(..0, vec![task; 5005]);
            app.session.todo_state = Some(snapshot);
            cx.notify();
        });
        draw(cx);
        let count = cx.debug_bounds("pinned-todo-count").unwrap();
        assert!(count.right() <= cx.debug_bounds("pinned-todo-chevron").unwrap().left());
        assert!(cx.debug_bounds("pinned-todos").unwrap().size.height < px(180.));
        view.update(cx, |app, cx| {
            let state = app.session.todo_state.as_mut().unwrap();
            for item in &mut state.todos[5005..] {
                item.status = "completed".into();
            }
            assert!(matches!(
                finished(state, None),
                Some(Completion::Count(5027))
            ));
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("todo-completion-count").is_some());
        assert!(cx.debug_bounds("todo-completion").unwrap().size.height < px(120.));
        view.update(cx, |app, cx| {
            app.offline = true;
            app.open_local_chat(projected_plan(5005), None, cx);
        });
        draw(cx);
        assert_eq!(
            cx.debug_bounds("pinned-todo-count").unwrap().size,
            count.size
        );
    }

    #[gpui::test]
    fn projected_leftmost_plan_stays_with_its_tab_and_completes(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.offline = true;
            app.open_local_chat(projected_plan(5005), None, cx);
            app.close_tab(0, cx);
            assert_eq!(app.tab_order[0], app.active_tab);
            let row = app.computer_session(app.active_tab).unwrap();
            assert_eq!(row.todo_progress(), Some((5005, 5027)));
            let state = app.session.todo_state.as_ref().unwrap();
            assert_eq!(state.todos.len(), 22);
            assert_eq!(
                state.plan.user_intention.as_deref(),
                Some("Check the leftmost plan")
            );
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("pinned-todo-intention").is_some());
        let count = cx.debug_bounds("pinned-todo-count").unwrap();
        assert!(cx.debug_bounds("pinned-todo-window").is_none());
        tap(cx, "pinned-todo-chevron");
        draw(cx);
        assert!(cx.debug_bounds("pinned-todo-window").is_some());
        assert!(cx.debug_bounds("pinned-todo-lane").is_some());
        assert_eq!(
            cx.debug_bounds("pinned-todo-count").unwrap().size,
            count.size
        );
        view.update(cx, |app, cx| {
            app.new_tab(cx);
            app.todos_expanded = true;
            // A held touch must not time out between test frames on a busy host.
            app.swipe.touch_phase(gpui::TouchPhase::Started);
            assert!(app.swipe.feed(160., 0., std::time::Instant::now()));
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("preview-pinned-todos").is_some());
        assert!(cx.debug_bounds("pinned-todos").is_none());
        assert!(cx.debug_bounds("pinned-todo-window").is_some());
        assert_eq!(
            cx.debug_bounds("pinned-todo-count").unwrap().size,
            count.size
        );
        view.update(cx, |app, cx| {
            let completed = jcode_mobile_core::mobile_sync::SyncedTranscript {
                session: projected_plan(5027),
                messages: Vec::new(),
            };
            app.apply_local_poll(1, Ok(completed), None);
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("preview-todo-completion").is_some());
        assert!(cx.debug_bounds("todo-completion-count").is_some());
        view.update(cx, |app, cx| {
            app.swipe = Default::default();
            app.focus_tab(1, cx);
            assert_eq!(app.session.todo_state.as_ref().unwrap().todos.len(), 8);
        });
        draw(cx);
        tap(cx, "todo-completion");
        draw(cx);
        assert!(cx.debug_bounds("pinned-todo-window").is_some());
        assert!(cx.debug_bounds("todo-completion-count").is_none());
    }

    #[gpui::test]
    fn sideways_drag_over_tall_board_moves_only_the_panel(cx: &mut TestAppContext) {
        use gpui::{ScrollDelta, ScrollWheelEvent, TouchPhase, VisualTestContext, point};
        let _settings = crate::system::settings_fixture(1., true, false);
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.new_tab(cx);
            app.focus_tab(0, cx);
            app.session.todo_state = projected_plan(5005).todo_snapshot();
            app.todos_expanded = true;
            cx.notify();
        });
        draw(cx);
        let card = cx.debug_bounds("pinned-todos").unwrap();
        let heading = cx.debug_bounds("pinned-todo-progress").unwrap();
        let wheel = |cx: &mut VisualTestContext, phase, x, y| {
            cx.simulate_event(ScrollWheelEvent {
                position: card.center(),
                delta: ScrollDelta::Pixels(point(px(x), px(y))),
                modifiers: Default::default(),
                touch_phase: phase,
            });
            draw(cx);
        };
        wheel(cx, TouchPhase::Started, 0., 0.);
        for (dx, dy) in [(-35., 0.), (17., -2.), (12., 1.)] {
            wheel(cx, TouchPhase::Moved, dx, dy);
            let moved = cx.debug_bounds("pinned-todos").unwrap();
            let progress = cx.debug_bounds("pinned-todo-progress").unwrap();
            assert!(moved.left() < card.left());
            assert_eq!(moved.size, card.size);
            assert_eq!(progress.origin - moved.origin, heading.origin - card.origin);
        }
        wheel(cx, TouchPhase::Cancelled, 0., 0.);
        wheel(cx, TouchPhase::Started, 0., 0.);
        wheel(cx, TouchPhase::Moved, 0., -26.);
        assert!(cx.debug_bounds("pinned-todo-progress").unwrap().top() < heading.top());
        wheel(cx, TouchPhase::Ended, 0., 0.);

        // Leave a scrolled card, then reveal and land on it again. The other
        // tab has no card so all progress bounds belong to the tall board.
        let scrolled = cx.debug_bounds("pinned-todo-progress").unwrap();
        wheel(cx, TouchPhase::Started, 0., 0.);
        wheel(cx, TouchPhase::Moved, -140., 0.);
        wheel(cx, TouchPhase::Ended, 0., 0.);
        view.read_with(cx, |app, _| {
            assert_eq!(app.active_tab, 1);
            assert!(!app.todos_expanded);
            assert_eq!(app.todo_scroll.offset().y, px(0.));
        });
        wheel(cx, TouchPhase::Started, 0., 0.);
        wheel(cx, TouchPhase::Moved, 140., 0.);
        let preview = cx.debug_bounds("preview-pinned-todos").unwrap();
        let progress = cx.debug_bounds("pinned-todo-progress").unwrap();
        assert_eq!(preview.size, card.size);
        assert_eq!(progress.origin - preview.origin, scrolled.origin - card.origin);
        wheel(cx, TouchPhase::Ended, 0., 0.);
        assert_eq!(cx.debug_bounds("pinned-todos"), Some(card));
        assert_eq!(cx.debug_bounds("pinned-todo-progress"), Some(scrolled));
    }

    #[gpui::test]
    fn expanded_board_and_compact_neighbor_keep_their_own_height(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.seed_todo_demo(false);
            cx.notify();
        });
        draw(cx);
        let compact = cx.debug_bounds("pinned-todos").unwrap();
        view.update(cx, |app, cx| {
            app.new_tab(cx);
            app.seed_todo_demo(true);
            app.swipe.touch_phase(gpui::TouchPhase::Started);
            assert!(app.swipe.feed(80., 0., std::time::Instant::now()));
            cx.notify();
        });
        draw(cx);
        let expanded = cx.debug_bounds("pinned-todos").unwrap();
        assert!(expanded.size.height > compact.size.height);
        assert_eq!(cx.debug_bounds("preview-pinned-todos").unwrap().size, compact.size);
        view.update(cx, |app, cx| {
            app.swipe = Default::default();
            app.focus_tab(0, cx);
            app.swipe.touch_phase(gpui::TouchPhase::Started);
            assert!(app.swipe.feed(-80., 0., std::time::Instant::now()));
            cx.notify();
        });
        draw(cx);
        assert_eq!(cx.debug_bounds("pinned-todos").unwrap().size, compact.size);
        assert_eq!(cx.debug_bounds("preview-pinned-todos").unwrap().size, expanded.size);
    }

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
