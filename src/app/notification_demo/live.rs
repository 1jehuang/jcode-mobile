//! Desktop projection of ios-ext/Sources/JcodeLive/LiveWidget.swift. iOS owns
//! the material, type metrics, cutout and size negotiation, not the app.
use super::*;
use art::{Mark, mark};
use jcode_mobile_core::agents::{AgentItem, AgentPosition, AgentState, AgentsState};
use std::time::Instant;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Surface {
    Lock,
    Compact,
    Expanded,
    Minimal,
    Banner,
}

pub(super) struct Live {
    cases: Vec<(String, AgentsState)>,
    pub(super) selection: usize,
    pub(super) surface: Surface,
    start: Instant,
    inspect_rows: bool,
    attached: bool,
}

impl Live {
    pub(super) fn new() -> Self {
        let data: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("activity.json")).unwrap();
        let cases = data
            .into_iter()
            .map(|mut sample| {
                let name = sample["name"].as_str().unwrap().to_owned();
                (
                    name,
                    serde_json::from_value(sample["state"].take()).unwrap(),
                )
            })
            .collect();
        Self {
            cases,
            selection: 0,
            surface: Surface::Lock,
            start: Instant::now(),
            inspect_rows: false,
            attached: false,
        }
    }

    pub(super) fn current(&self) -> &AgentsState {
        &self.cases[self.selection].1
    }

    fn computer_items(&self) -> impl Iterator<Item = &AgentItem> {
        self.cases
            .iter()
            .flat_map(|(_, state)| &state.items)
            .filter(|item| item.origin.as_deref() == Some("Laptop"))
    }

    pub(super) fn is_computer(&self, id: &str) -> bool {
        self.computer_items().any(|item| item.id == id)
    }

    pub(super) fn computers(&self) -> Vec<jcode_mobile_core::mobile_sync::SyncedSession> {
        let mut seen = std::collections::HashSet::new();
        self.computer_items().filter(|item| seen.insert(&item.id)).map(|item| {
            serde_json::from_value(serde_json::json!({
                "session_id":item.id, "source":"local", "title":item.title, "host":"Laptop", "live":true,
                "layout":item.position.map(|tile| serde_json::json!({
                    "output":tile.output, "workspace":tile.workspace, "column":tile.column, "row":tile.row,
                    "active":false, "focused":false
                }))
            })).unwrap()
        }).collect()
    }

    pub(super) fn ticking(&self) -> bool {
        matches!(
            self.surface,
            Surface::Lock | Surface::Expanded | Surface::Banner
        ) && self.current().items.iter().any(|item| item.since.is_some())
    }

    fn change_case(&mut self, forward: bool) {
        let n = self.cases.len();
        self.selection = (self.selection + if forward { 1 } else { n - 1 }) % n;
        self.start = Instant::now();
        self.inspect_rows = false;
    }

    fn elapsed(&self, item: &AgentItem) -> Option<String> {
        let since = item.since.filter(|v| *v > 0)?;
        let s = self.current().updated_at.saturating_sub(since).max(0) as u64
            + self.start.elapsed().as_secs();
        Some(if s >= 3600 {
            format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
        } else {
            format!("{}:{:02}", s / 60, s % 60)
        })
    }

    fn row(
        &self,
        i: usize,
        island: bool,
        cx: &mut Context<MobileApp>,
    ) -> gpui::Stateful<gpui::Div> {
        let item = &self.current().items[i];
        let solo = total(self.current()) == 1;
        let tint = color(item.state);
        let size = if solo { 44. } else { 32. };
        let name = session_name(item);
        let location = location(item, solo);
        let status = label(item.state);
        let stacked = !solo && row_limit() == 1;
        let title = div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(if solo { 3. } else { 0. }))
            .child(
                div()
                    .w_full()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(scaled(if solo { 20. } else { 15. }))
                    .line_height(scaled(if solo { 24. } else { 18. }))
                    .child(name.to_owned()),
            )
            .child(
                div()
                    .flex()
                    .w_full()
                    .items_center()
                    .when(stacked, |d| d.flex_col().items_start())
                    .when(!stacked, |d| d.gap(px(5.)))
                    .when(!solo, |d| {
                        d.child(caption(status).flex_none().text_color(tint))
                    })
                    .when(!location.is_empty(), |d| {
                        d.when(!solo && !stacked, |d| d.child(caption("·")))
                            .child(caption(location).min_w_0().truncate())
                    }),
            );
        let mark = if let Some(tile) = grid_position(item) {
            tile_mark(tile, tint, size).debug_selector(move || format!("live-tile-{i}"))
        } else {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(size))
                .rounded(px(size * 0.31))
                .bg(tint.opacity(0.13))
                .child(mark(
                    Mark::Status(item.state),
                    tint,
                    if solo { 22. } else { 15. },
                ))
        };
        let main = div()
            .flex()
            .w_full()
            .items_center()
            .gap(px(if solo { 12. } else { 9. }))
            .child(mark)
            .child(title)
            .when(!solo || island, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .items_end()
                        .gap(px(1.))
                        .when(!solo, |d| d.children(task_progress(item, false)))
                        .when_some(self.elapsed(item), |d, time| d.child(caption(time))),
                )
            });
        div()
            .id(("live-row", i))
            .debug_selector(move || format!("live-row-{i}"))
            .a11y_button(spoken(item))
            .cursor_pointer()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(10.))
            .w_full()
            .child(main)
            .when(solo, |d| d.children(task_progress(item, true)))
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                app.open_activity_row(i, cx);
            }))
    }

    fn header(&self, island: bool, visible: usize) -> gpui::Div {
        let state = self.current();
        let count = total(state) as usize;
        let hidden = count.saturating_sub(visible);
        let heading = div()
            .flex()
            .items_center()
            .gap(px(7.))
            .w_full()
            .flex_none()
            .when(island, |d| d.h(px(36.)).px(px(5.)))
            .child(
                div()
                    .text_size(scaled(15.))
                    .line_height(scaled(18.))
                    .font_weight(FontWeight::BOLD)
                    .child("Jcode"),
            );
        let spacer = || div().flex_1().min_w_0();
        let ring = || progress(state).map(|p| mark(Mark::Ring(p), color(AgentState::Running), 14.));
        if count == 1
            && let Some(item) = state.items.first()
        {
            return heading
                .when(island, |d| d.child(spacer()).children(ring()))
                .child(caption(label(item.state)).text_color(color(item.state)))
                .when(!island, |d| {
                    d.child(spacer())
                        .when_some(self.elapsed(item), |d, time| d.child(caption(time)))
                });
        }
        let summary = match (hidden, island) {
            (0, _) => format!("{count} agents"),
            (_, true) => format!("+{hidden} more"),
            (_, false) => format!("{visible} of {count} agents"),
        };
        heading
            .when(island, |d| d.child(spacer()).children(ring()))
            .child(
                caption(summary)
                    .debug_selector(|| "live-count".into())
                    .flex_none(),
            )
            .when(!island, |d| {
                d.child(spacer()).children(ring()).when_some(
                    state.todos_total.filter(|n| *n > 0),
                    |d, n| {
                        d.child(
                            caption(task_count(state.todos_done.unwrap_or(0), n))
                                .min_w_0()
                                .truncate(),
                        )
                    },
                )
            })
    }

    fn lock(&self, cx: &mut Context<MobileApp>) -> impl IntoElement {
        let state = self.current();
        let visible = if self.inspect_rows {
            state.items.len()
        } else {
            state.items.len().min(row_limit())
        };
        let card = div()
            .id("live-lock")
            .debug_selector(|| "live-lock".into())
            .w_full()
            .flex()
            .flex_col()
            .flex_none()
            .px(px(16.))
            .py(px(10.))
            .gap(px(6.))
            .bg(gpui::rgba(0x11141bf5))
            .rounded(px(26.));
        if state.is_empty() {
            return card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .py(px(6.))
                    .child(mark(Mark::Check, rgb(0x75deb5).into(), 19.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(scaled(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("All agents idle"),
                    )
                    .child(caption("Jcode")),
            );
        }
        card.a11y_text_button()
            .cursor_pointer()
            .child(self.header(false, visible))
            .children((0..visible).map(|i| self.row(i, false, cx)))
            .on_click(cx.listener(|app, _, _, cx| app.open_activity_row(0, cx)))
    }

    fn island(&self, cx: &mut Context<MobileApp>) -> AnyElement {
        let state = self.current();
        let top = priority(state);
        let tint = color(top);
        let pill = div()
            .id("live-island")
            .debug_selector(|| "live-island".into())
            .a11y_button(
                state
                    .items
                    .first()
                    .map(spoken)
                    .unwrap_or_else(|| "Jcode".into()),
            )
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .bg(gpui::black())
            .cursor_pointer()
            .text_size(px(12.))
            .text_color(tint)
            .h(px(36.))
            .rounded_full()
            .on_click(cx.listener(|app, _, _, cx| app.open_activity_row(0, cx)));
        if self.surface == Surface::Expanded {
            let visible = state.items.len().min(row_limit());
            return pill
                .flex_col()
                .w_full()
                .h_auto()
                .rounded(px(36.))
                .px(px(19.))
                .pb(px(11.))
                .gap(px(3.))
                .text_color(gpui::white())
                .child(self.header(true, visible))
                .children((0..visible).map(|i| self.row(i, true, cx)))
                .into_any_element();
        }
        let leading = if let Some(tile) = state.items.first().and_then(grid_position) {
            tile_mark(tile, tint, 22.).debug_selector(|| "island-tile".into())
        } else if let Some(tile) = state.items.first().and_then(position)
            && tile.column.get() < 100
            && tile.row.get() < 100
        {
            div()
                .size(px(24.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .text_size(px(9.))
                .line_height(px(10.))
                .font_weight(FontWeight::BOLD)
                .child(format!("C{}", tile.column))
                .child(format!("R{}", tile.row))
        } else {
            let fraction = progress(state);
            div()
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .flex_none()
                .size(px(24.))
                .when_some(fraction, |d, value| {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(mark(Mark::Ring(value), tint, 23.)),
                    )
                })
                .when(self.surface == Surface::Minimal, |d| {
                    d.text_size(px(if fraction.is_some() { 9. } else { 12. }))
                        .font_weight(FontWeight::BOLD)
                        .child(
                            state
                                .items
                                .first()
                                .map(|item| initials(session_name(item)))
                                .unwrap_or_else(|| "J".into()),
                        )
                })
                .when(self.surface != Surface::Minimal, |d| {
                    d.child(mark(
                        Mark::Status(top),
                        tint,
                        if fraction.is_some() { 11. } else { 17. },
                    ))
                })
        };
        let pill = pill.child(hold_to_expand(Hold::Island, cx)).on_mouse_down(
            gpui::MouseButton::Right,
            cx.listener(|app, _, _, cx| Hold::Island.expand(app, cx)),
        );
        if self.surface == Surface::Minimal {
            // iOS can put either app next to the sensors. The waveform is an
            // inert placeholder for the other app, not another Jcode session.
            let other = div()
                .h(px(36.))
                .w(px(if self.attached { 36. } else { 156. }))
                .rounded_full()
                .bg(gpui::black())
                .flex()
                .items_center()
                .pl(px(10.))
                .gap(px(2.))
                .children(
                    [6., 14., 10., 16., 7.]
                        .map(|h| div().w(px(2.)).h(px(h)).rounded_full().bg(rgb(0xc7c7cc))),
                );
            let badge = pill
                .w(px(if self.attached { 156. } else { 36. }))
                .pl(px(if self.attached { 9. } else { 6. }))
                .child(leading);
            let pair = div().flex().gap(px(5.));
            return if self.attached {
                pair.child(badge).child(other)
            } else {
                pair.child(other).child(badge)
            }
            .into_any_element();
        }
        pill.w(px(201.))
            .pl(px(8.))
            .pr(px(11.))
            .justify_between()
            .child(leading)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .max_w(px(54.))
                    .when(
                        total(state) > 1 && state.items.first().and_then(position).is_some(),
                        |d| d.text_size(px(11.)),
                    )
                    .child(div().min_w_0().truncate().child(trailing(state)))
                    .when(total(state) > 1, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_color(rgb(0xb5bfd1))
                                .child(format!("+{}", total(state) - 1)),
                        )
                    }),
            )
            .into_any_element()
    }

    fn controls(&self, cx: &mut Context<MobileApp>) -> gpui::Div {
        let state = self.current();
        let row = || div().flex().w_full().items_center().justify_between();
        let arrow = |id, title, forward| {
            control(id, title)
                .w(px(48.))
                .text_size(px(25.))
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(demo) = &mut app.notification_demo {
                        demo.live.change_case(forward);
                        cx.notify();
                    }
                }))
        };
        let cases = row()
            .child(arrow("live-prev", "‹", false))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!(
                "{}   ·   {} of {}",
                self.cases[self.selection].0,
                self.selection + 1,
                self.cases.len()
            )))
            .child(arrow("live-next", "›", true));
        let tabs = row()
            .rounded_full()
            .bg(gpui::rgba(0xffffff15))
            .p(px(2.))
            .children(
                [
                    (Surface::Lock, "live-tab-lock", "Lock"),
                    (Surface::Compact, "live-tab-compact", "Compact"),
                    (Surface::Expanded, "live-tab-expanded", "Expanded"),
                    (Surface::Minimal, "live-tab-minimal", "Minimal"),
                    (Surface::Banner, "live-tab-banner", "Banner"),
                ]
                .map(|(surface, id, label)| {
                    control(id, label)
                        .flex_auto()
                        .min_w_0()
                        .text_size(px(12.))
                        .rounded_full()
                        .when(self.surface == surface, |d| {
                            d.bg(gpui::rgba(0xffffff32))
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(demo) = &mut app.notification_demo {
                                demo.live.surface = surface;
                                demo.live.inspect_rows = false;
                                cx.notify();
                            }
                        }))
                }),
            );
        let hint = match self.surface {
            Surface::Lock if state.is_empty() => {
                "Ended · Final Lock Screen snapshot before dismissal"
            }
            _ if state.is_empty() => "Ended · No active island or banner",
            Surface::Lock => "Lock Screen · Tap a row to open its chat",
            Surface::Compact => "Dynamic Island · Hold to expand, tap to open",
            Surface::Expanded => "Expanded · Tap a row to open its chat",
            Surface::Minimal if self.attached => "Minimal · Jcode is attached on the left",
            Surface::Minimal => "Minimal · Jcode is the bubble on the right",
            Surface::Banner => "Activity alert on a phone without Dynamic Island",
        };
        let show_limit = matches!(self.surface, Surface::Lock | Surface::Banner)
            && state.items.len() > row_limit();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .px(px(10.))
            .pb(px(10.))
            .rounded(px(26.))
            .bg(gpui::rgba(0x080e1ddb))
            .border_1()
            .border_color(gpui::rgba(0xffffff30))
            .child(
                row()
                    .px(px(7.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(rgb(0xc6ccda))
                            .child("Offline preview"),
                    )
                    .child(
                        control("live-alerts", "Notifications")
                            .text_color(rgb(0x93caff))
                            .on_click(
                                cx.listener(|app, _, _, cx| {
                                    app.notification_page(Page::Center, cx)
                                }),
                            ),
                    ),
            )
            .child(tabs)
            .child(cases)
            .child(
                div()
                    .text_center()
                    .text_size(px(12.))
                    .text_color(rgb(0xc6ccda))
                    .child(hint),
            )
            .when(self.surface == Surface::Minimal && !state.is_empty(), |d| {
                d.child(
                    control(
                        "live-side",
                        if self.attached {
                            "Show detached"
                        } else {
                            "Show attached"
                        },
                    )
                    .text_color(rgb(0x93caff))
                    .on_click(cx.listener(|app, _, _, cx| {
                        if let Some(demo) = &mut app.notification_demo {
                            demo.live.attached = !demo.live.attached;
                            cx.notify();
                        }
                    })),
                )
            })
            .when(show_limit, |d| {
                d.child(
                    control(
                        "live-clip",
                        if self.inspect_rows {
                            "Show device layout"
                        } else {
                            "Inspect all supplied rows"
                        },
                    )
                    .text_color(rgb(0x93caff))
                    .on_click(cx.listener(|app, _, _, cx| {
                        if let Some(demo) = &mut app.notification_demo {
                            demo.live.inspect_rows = !demo.live.inspect_rows;
                            cx.notify();
                        }
                    })),
                )
            })
    }

    pub(super) fn render(&self, safe: SafeArea, cx: &mut Context<MobileApp>) -> AnyElement {
        let lock = self.surface == Surface::Lock;
        let banner = self.surface == Surface::Banner;
        let active = !self.current().is_empty();
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .text_color(gpui::white())
            .child(
                div()
                    .id("live-stage")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .px(px(12.))
                    .py(px(14.))
                    .gap(px(10.))
                    .when(lock, |d| {
                        d.child(clock()).child(div().flex_1()).child(self.lock(cx))
                    })
                    .when(banner && active, |d| d.child(self.lock(cx)))
                    .when(!lock, |d| {
                        d.child(div().flex_1().min_h(px(
                            if self.surface == Surface::Expanded && active {
                                165. - safe.top
                            } else {
                                10.
                            },
                        )))
                    })
                    .child(self.controls(cx)),
            )
            .when(!lock && !banner && active, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(10.))
                        .right(px(10.))
                        .top(px(10. - safe.top))
                        .flex()
                        .justify_center()
                        .child(self.island(cx)),
                )
            })
            .into_any_element()
    }
}

fn priority(state: &AgentsState) -> AgentState {
    if state.waiting > 0 {
        AgentState::Waiting
    } else if state.errored > 0 {
        AgentState::Error
    } else {
        AgentState::Running
    }
}
fn color(state: AgentState) -> Hsla {
    rgb(match state {
        AgentState::Waiting => 0xffc763,
        AgentState::Error => 0xff8282,
        AgentState::Running => 0x7dc7ff,
    })
    .into()
}
fn total(s: &AgentsState) -> u32 {
    s.waiting + s.running + s.errored
}
fn label(state: AgentState) -> &'static str {
    match state {
        AgentState::Waiting => "Needs input",
        AgentState::Error => "Failed",
        AgentState::Running => "Running",
    }
}

fn session_name(item: &AgentItem) -> &str {
    [
        item.title.as_str(),
        item.plan.as_deref().unwrap_or_default(),
    ]
    .into_iter()
    .map(str::trim)
    .find(|s| !s.is_empty())
    .unwrap_or("Jcode")
}

fn position(item: &AgentItem) -> Option<AgentPosition> {
    item.position.filter(|_| {
        !item
            .origin
            .as_deref()
            .is_some_and(|o| o.trim().eq_ignore_ascii_case("Cloud"))
    })
}

fn grid_position(item: &AgentItem) -> Option<AgentPosition> {
    position(item).filter(|p| p.column.get() <= 4 && p.row.get() <= 2)
}

fn location(item: &AgentItem, solo: bool) -> String {
    let origin = item.origin.as_deref().unwrap_or_default();
    if let Some(p) = position(item) {
        let mut caption = format!("W{} D{} · C{} R{}", p.workspace, p.output, p.column, p.row);
        if solo && !origin.is_empty() {
            caption.push_str(&format!(" · {origin}"));
        }
        return caption;
    }
    if !solo {
        return origin.to_owned();
    }
    let detail = if item.state == AgentState::Running {
        item.detail.as_str()
    } else {
        ""
    };
    let text = [origin, detail]
        .into_iter()
        .filter(|s| !s.is_empty() && *s != session_name(item))
        .collect::<Vec<_>>()
        .join(" · ");
    if text.is_empty() {
        "Jcode".into()
    } else {
        text
    }
}

fn spoken(item: &AgentItem) -> String {
    let mut text = format!("{}, {}", session_name(item), label(item.state));
    if let Some(origin) = &item.origin {
        text.push_str(&format!(", {origin}"));
    }
    if let Some(p) = position(item) {
        text.push_str(&format!(
            ", workspace {}, display {}, column {}, row {}",
            p.workspace, p.output, p.column, p.row
        ));
    }
    if let Some(n) = item.total.filter(|&n| n > 0) {
        text.push_str(&format!(
            ", {} of {n} tasks completed",
            item.done.unwrap_or(0)
        ));
    }
    text
}

fn trailing(s: &AgentsState) -> String {
    let Some(item) = s.items.first() else {
        return total(s).to_string();
    };
    if let Some(p) = position(item) {
        return format!("W{} D{}", p.workspace, p.output);
    }
    let name = session_name(item);
    if total(s) == 1 {
        if name.graphemes(true).count() <= 10 {
            return name.to_owned();
        }
        if let Some(first) = name.split_whitespace().next()
            && (3..=7).contains(&first.graphemes(true).count())
        {
            return first.to_owned();
        }
    }
    initials(name)
}

fn initials(name: &str) -> String {
    let mut words = name.split_whitespace();
    match (words.next(), words.next()) {
        (Some(a), Some(b)) => [a, b]
            .into_iter()
            .filter_map(|s| s.graphemes(true).next())
            .collect::<String>(),
        _ => name.graphemes(true).take(2).collect::<String>(),
    }
    .to_uppercase()
}

fn tile_mark(tile: AgentPosition, tint: Hsla, size: f32) -> gpui::Div {
    let gap = if size >= 30. { 2. } else { 1.5 };
    div()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(gap))
        .children((1..=2).map(|row| {
            div()
                .flex()
                .gap(px(gap))
                .children((1..=4).map(move |column| {
                    let selected = row == tile.row.get() && column == tile.column.get();
                    div()
                        .w(px((size - 3. * gap) / 4.))
                        .h(px(size * 0.30))
                        .rounded(px(gap))
                        .bg(if selected {
                            tint
                        } else {
                            gpui::rgba(0xffffff36).into()
                        })
                }))
        }))
}

fn progress(s: &AgentsState) -> Option<f32> {
    s.todos_total
        .filter(|t| *t > 0)
        .map(|t| (s.todos_done.unwrap_or(0) as f32 / t as f32).min(1.))
}
fn row_limit() -> usize {
    if fs(12.) > px(16.) {
        1
    } else if fs(12.) > px(12.) {
        2
    } else {
        3
    }
}

fn scaled(size: f32) -> gpui::Pixels {
    fs(size).min(px(size * 1.25))
}

fn caption(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(scaled(11.5))
        .line_height(scaled(14.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(0xb5bfd1))
        .child(text.into())
}

fn task_count(done: u32, total: u32) -> String {
    // Native ViewThatFits removes just the noun when horizontal space runs out.
    let suffix = if row_limit() < 3 || total >= 100 {
        ""
    } else {
        " tasks"
    };
    format!("{done}/{total}{suffix}")
}

fn task_progress(item: &AgentItem, wide: bool) -> Option<gpui::Div> {
    let total = item.total.filter(|n| *n > 0)?;
    let done = item.done.unwrap_or(0).min(total);
    let bar = div()
        .h(px(if wide { 5. } else { 4. }))
        .rounded_full()
        .bg(gpui::rgba(0xffffff2b))
        .when(wide, |d| d.flex_1())
        .when(!wide, |d| d.w(px(37.)))
        .child(
            div()
                .h_full()
                .rounded_full()
                .w(gpui::relative(done as f32 / total as f32))
                .bg(color(item.state)),
        );
    let suffix = if wide { " tasks" } else { "" };
    Some(
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(if wide { 10. } else { 5. }))
            .when(wide, |d| d.w_full())
            .child(bar)
            .child(caption(format!("{done}/{total}{suffix}")).text_color(gpui::white())),
    )
}

impl MobileApp {
    fn open_activity_row(&mut self, i: usize, cx: &mut Context<Self>) {
        if !self.offline || self.account.is_none() {
            return;
        }
        let Some(demo) = &self.notification_demo else {
            return;
        };
        let Some(item) = demo.live.current().items.get(i).cloned() else {
            return;
        };
        let Some(link) = crate::ios_ext::parse(&format!("jcode://session/{}", item.id)) else {
            return;
        };
        self.on_deep_link(link, cx);
        if self.session.session_id.as_ref() == Some(&item.id)
            && self.session.phase != ConnectionPhase::Connected
        {
            seed_chat(&mut self.session, item.id, item.title, item.detail);
        }
        self.notification_page(Page::Chat, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AgentState::*;
    use jcode_mobile_core::agents;
    #[test]
    fn compact_identity_and_location_do_not_invent_or_wrap_positions() {
        let mut live = Live::new();
        live.selection = 3;
        let mut item = live.current().items[0].clone();
        item.position.as_mut().unwrap().column = 42.try_into().unwrap();
        assert!(grid_position(&item).is_none());
        assert_eq!(location(&item, false), "W2 D1 · C42 R2");
        item.origin = Some("Cloud".into());
        item.detail = "private error".into();
        assert!(position(&item).is_none());
        assert_eq!(location(&item, true), "Cloud");
        assert_eq!(initials("Release notes"), "RN");
        assert_eq!(initials("👩🏽‍💻 checks"), "👩🏽‍💻C");
        let _settings = crate::system::settings_fixture(2., true, true);
        assert_eq!(task_count(10, 19), "10/19");
    }

    #[test]
    fn activity_projection_matches_swift_contract() {
        let mut live = Live::new();
        for (name, headline, top, trailing_text, fraction) in [
            (
                "Mixed",
                "1 needs input, 1 failed, 1 running",
                Waiting,
                "RN",
                Some(10. / 19.),
            ),
            ("Running", "1 running", Running, "Watch CI", None),
            ("Waiting", "1 needs input", Waiting, "Release", None),
            ("Failed", "1 failed", Error, "W2 D1", None),
            ("Plan", "1 running", Running, "Fix login", Some(3. / 7.)),
            (
                "Workspace",
                "1 needs input, 1 failed, 1 running",
                Waiting,
                "W2 D1",
                Some(6. / 14.),
            ),
            (
                "Busy",
                "2 need input, 6 running",
                Waiting,
                "RN",
                Some(19. / 36.),
            ),
        ] {
            let s = live.current();
            assert_eq!(live.cases[live.selection].0, name);
            assert_eq!(agents::headline(s), headline);
            assert_eq!(priority(s), top);
            assert_eq!(trailing(s), trailing_text);
            assert_eq!(progress(s), fraction);
            assert_eq!(total(s), s.items.len() as u32 + s.more.unwrap_or_default());
            assert!(s.items.len() <= agents::MAX_ITEMS);
            for item in &s.items {
                assert!(item.id.starts_with("session_preview_"));
                assert_eq!(live.elapsed(item).is_some(), item.since.is_some());
            }
            live.change_case(true);
        }
        assert_eq!(agents::headline(live.current()), "All agents idle");
        assert!(live.current().is_empty() && !live.ticking());
        live.change_case(true);
        assert_eq!(live.selection, 0);
    }
}
