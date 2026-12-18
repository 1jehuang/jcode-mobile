//! Desktop projection of ios-ext/Sources/JcodeLive/LiveWidget.swift. iOS owns
//! the material, type metrics, cutout and size negotiation, not the app.
use super::*;
use art::{Mark, mark};
use jcode_mobile_core::agents::{self, AgentItem, AgentState, AgentsState};
use std::time::Instant;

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
    uncropped: bool,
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
            uncropped: false,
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
                "session_id":item.id, "source":"local", "title":item.title, "host":"Laptop", "live":true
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
        self.uncropped = false;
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
        compact: bool,
        cx: &mut Context<MobileApp>,
    ) -> gpui::Stateful<gpui::Div> {
        let item = &self.current().items[i];
        let tint = color(item.state);
        let name = item
            .plan
            .as_ref()
            .filter(|p| !p.is_empty())
            .unwrap_or(&item.title);
        let host = div()
            .w(px(18.))
            .flex_none()
            .flex()
            .justify_center()
            .items_center();
        let host = match item.origin.as_deref() {
            None | Some("") => host.child(div().size(px(9.)).rounded_full().bg(tint)),
            Some(origin) if origin.to_lowercase().contains("cloud") => {
                host.child(mark(Mark::Cloud, tint, 15.))
            }
            _ => host.child(mark(Mark::Laptop, tint, 15.)),
        };
        let title = div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(1.))
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(fs(if compact { 12. } else { 15. }))
                    .line_height(fs(if compact { 16. } else { 20. }))
                    .child(name.clone()),
            )
            .when(!compact && item.state != AgentState::Running, |d| {
                d.child(
                    caption(if item.state == AgentState::Waiting {
                        "Needs input"
                    } else {
                        "Failed"
                    })
                    .text_color(tint),
                )
            });
        div()
            .id(("live-row", i))
            .debug_selector(move || format!("live-row-{i}"))
            .a11y_text_button()
            .cursor_pointer()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .w_full()
            .child(host)
            .child(title)
            .when_some(self.elapsed(item), |d, elapsed| {
                d.child(caption(elapsed).max_w(px(44.)).truncate())
            })
            .when_some(item.total.filter(|n| *n > 0), |d, total| {
                d.child(todo_progress(item, total, compact))
            })
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                app.open_activity_row(i, cx);
            }))
    }

    fn lock(&self, cx: &mut Context<MobileApp>) -> impl IntoElement {
        let state = self.current();
        let title = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .flex_none()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(fs(12.))
                    .line_height(fs(16.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(color(priority(state)))
                    .child(agents::headline(state)),
            )
            .when_some(state.todos_total.filter(|n| *n > 0), |d, total| {
                d.child(caption(format!(
                    "{} of {total} todos",
                    state.todos_done.unwrap_or(0)
                )))
            });
        let hidden = state
            .more
            .unwrap_or_else(|| total(state).saturating_sub(state.items.len() as u32));
        // Model a common OS truncation limit, not a redesign of the six-row
        // widget. The inspector also lets us see the full requested content.
        div()
            .id("live-lock")
            .debug_selector(|| "live-lock".into())
            .a11y_text_button()
            .cursor_pointer()
            .w_full()
            .flex()
            .flex_col()
            .flex_none()
            .p(px(14.))
            .gap(px(6.))
            .bg(gpui::rgba(0x000000d9))
            .rounded(px(32.))
            .overflow_hidden()
            .when(!self.uncropped, |d| d.max_h(px(160.)))
            .child(title)
            .children((0..state.items.len()).map(|i| self.row(i, false, cx)))
            .when(hidden > 0, |d| d.child(caption(format!("+{hidden} more"))))
            .when(!state.is_empty(), |d| {
                d.on_click(cx.listener(|app, _, _, cx| app.open_activity_row(0, cx)))
            })
    }

    fn island(&self, cx: &mut Context<MobileApp>) -> AnyElement {
        let state = self.current();
        let top = priority(state);
        let tint = color(top);
        let pill = div()
            .id("live-island")
            .debug_selector(|| "live-island".into())
            .a11y_text_button()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .bg(gpui::black())
            .cursor_pointer()
            .text_size(px(11.))
            .text_color(tint)
            .h(px(36.))
            .rounded_full()
            .on_click(cx.listener(|app, _, _, cx| app.open_activity_row(0, cx)));
        if self.surface == Surface::Expanded {
            let header = div()
                .w_full()
                .h(px(36.))
                .flex()
                .items_center()
                .justify_between()
                .px(px(5.))
                .child(mark(Mark::Status(top), tint, 19.))
                .child(
                    div()
                        .text_color(rgb(0xa0a0a5))
                        .child(total(state).to_string()),
                );
            return pill
                .flex_col()
                .w_full()
                .h_auto()
                .max_h(px(160.))
                .overflow_hidden()
                .rounded(px(38.))
                .px(px(18.))
                .pb(px(16.))
                .gap(px(2.))
                .text_color(gpui::white())
                .child(
                    div()
                        .w_full()
                        .flex_none()
                        .text_size(fs(17.))
                        .line_height(fs(22.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(header)
                        .child(
                            div()
                                .w_full()
                                .truncate()
                                .text_center()
                                .child(agents::headline(state)),
                        ),
                )
                .children((0..state.items.len().min(3)).map(|i| self.row(i, true, cx)))
                .into_any_element();
        }
        let ring = progress(state).map(|p| mark(Mark::Ring(p), tint, 16.).into_any_element());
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
            let badge =
                pill.w(px(if self.attached { 156. } else { 36. }))
                    .pl(px(10.))
                    .child(ring.unwrap_or_else(|| {
                        div().child(total(state).to_string()).into_any_element()
                    }));
            let pair = div().flex().gap(px(5.));
            return if self.attached {
                pair.child(badge).child(other)
            } else {
                pair.child(other).child(badge)
            }
            .into_any_element();
        }
        let leading = ring.unwrap_or_else(|| mark(Mark::Status(top), tint, 16.).into_any_element());
        pill.w(px(194.))
            .px(px(10.))
            .justify_between()
            .child(leading)
            .child(trailing(state))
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
                                demo.live.uncropped = false;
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
            && (state.items.len() > 3 || fs(12.) > px(12.));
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
                        if self.uncropped {
                            "Preview 160 pt limit"
                        } else {
                            "Inspect full widget layout"
                        },
                    )
                    .text_color(rgb(0x93caff))
                    .on_click(cx.listener(|app, _, _, cx| {
                        if let Some(demo) = &mut app.notification_demo {
                            demo.live.uncropped = !demo.live.uncropped;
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
        AgentState::Waiting => 0xffbf4d,
        AgentState::Error => 0xff7373,
        AgentState::Running => 0x8cb3ff,
    })
    .into()
}
fn total(s: &AgentsState) -> u32 {
    s.waiting + s.running + s.errored
}
fn trailing(s: &AgentsState) -> String {
    if s.waiting > 0 {
        format!("{}?", s.waiting)
    } else {
        total(s).to_string()
    }
}
fn progress(s: &AgentsState) -> Option<f32> {
    s.todos_total
        .filter(|t| *t > 0)
        .map(|t| (s.todos_done.unwrap_or(0) as f32 / t as f32).min(1.))
}
fn caption(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .flex_none()
        .text_size(fs(11.))
        .line_height(fs(13.))
        .text_color(rgb(0x8e8e93))
        .child(text.into())
}
fn todo_progress(item: &AgentItem, total: u32, compact: bool) -> gpui::Div {
    let done = item.done.unwrap_or(0);
    let active = item.active.unwrap_or(0);
    let tint = color(item.state);
    let dim = gpui::rgba(0xffffff2e);
    let lane = div().flex_none().flex().items_center();
    if total > if compact { 6 } else { 8 } {
        return lane
            .gap(px(4.))
            .child(
                div().w(px(44.)).h(px(5.)).rounded_full().bg(dim).child(
                    div()
                        .h_full()
                        .rounded_full()
                        .w(px(44. * done as f32 / total as f32))
                        .bg(tint),
                ),
            )
            .child(caption(format!("{done}/{total}")));
    }
    lane.gap(px(3.)).children((0..total).map(|i| {
        let dot = div().size(px(7.)).rounded_full();
        if i < done {
            dot.bg(tint)
        } else if i < done + active {
            dot.border(px(1.5)).border_color(tint)
        } else {
            dot.bg(dim)
        }
    }))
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
    #[test]
    fn activity_projection_matches_swift_contract() {
        let mut live = Live::new();
        for (name, headline, top, trailing_text, fraction) in [
            (
                "Mixed",
                "1 needs input, 1 failed, 1 running",
                Waiting,
                "1?",
                Some(10. / 19.),
            ),
            ("Running", "1 running", Running, "1", None),
            ("Waiting", "1 needs input", Waiting, "1?", None),
            ("Failed", "1 failed", Error, "1", None),
            ("Plan", "1 running", Running, "1", Some(3. / 7.)),
            (
                "Busy",
                "2 need input, 6 running",
                Waiting,
                "2?",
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
