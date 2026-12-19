//! A second, non-interactive metadata line. Never reserve a placeholder or
//! borrow Cloud token counts for a computer transcript.
use super::*;
use jcode_mobile_core::{account_usage::UsageWindow, session::ContextWindow};

const SIZE: f32 = composer_context::FONT_SIZE;

pub(super) fn height() -> f32 {
    (f32::from(crate::system::fs(SIZE)) * 1.35).ceil()
}

fn tokens(n: u64) -> String {
    let (unit, suffix) = match n {
        0..1000 => return n.to_string(),
        1000..1_000_000 => (1_000, "k"),
        _ => (1_000_000, "M"),
    };
    let value = format!("{:.1}", n as f64 / unit as f64);
    format!("{}{suffix}", value.trim_end_matches(".0"))
}

struct Line {
    context: String,
    limits: String,
    least_left: Option<u8>,
}

impl Line {
    /// Budget whole facts, not clipped percentages. At large text sizes try a
    /// short context reading, then just the most constrained provider window.
    fn fit(context: ContextWindow, windows: &[&UsageWindow], cells: usize) -> Option<Self> {
        let readings = match (context.used, context.budget) {
            (Some(used), Some(budget)) if budget > 0 => {
                let pct = u128::from(used) * 100 / budget as u128;
                let pct = match pct {
                    0 => "<1%".into(),
                    _ if used > budget as u64 => ">100%".into(),
                    _ => format!("{pct}%"),
                };
                let counts = format!("{}/{}", tokens(used), tokens(budget as u64));
                vec![
                    format!("Context {counts} ({pct})"),
                    format!("Context {counts}"),
                    format!("Ctx {pct}"),
                ]
            }
            (Some(used), _) => vec![
                format!("Context {} tokens", tokens(used)),
                format!("Ctx {}", tokens(used)),
            ],
            (None, Some(cap)) => vec![
                format!("Context cap {}", tokens(cap as u64)),
                format!("Cap {}", tokens(cap as u64)),
            ],
            (None, None) => vec![String::new()],
        };
        let tightest = windows.iter().min_by_key(|w| w.left_pct).copied();
        for count in (0..=windows.len().min(2)).rev() {
            let selected = match count {
                2 => &windows[..2],
                1 => tightest.as_slice(),
                _ => &[],
            };
            let mut limits = selected
                .iter()
                .map(|w| format!("{} {}%", w.label, w.left_pct))
                .collect::<Vec<_>>()
                .join(" · ");
            if !limits.is_empty() {
                limits.push_str(" left");
            }
            let width = limits.chars().count();
            for reading in &readings {
                let sep = if !reading.is_empty() && width > 0 {
                    3
                } else {
                    0
                };
                let len = reading.len() + sep + width;
                if len > 0 && len <= cells {
                    return Some(Self {
                        context: reading.clone(),
                        limits,
                        least_left: selected.iter().map(|w| w.left_pct).min(),
                    });
                }
            }
        }
        None
    }
}

fn spoken(context: ContextWindow, windows: &[&UsageWindow]) -> String {
    let mut facts = Vec::new();
    match (context.used, context.budget) {
        (Some(n), Some(cap)) => facts.push(format!("Context: {n} of {cap} tokens used")),
        (Some(n), None) => facts.push(format!("Context: {n} tokens used")),
        (None, Some(cap)) => facts.push(format!("Context cap: {cap} tokens")),
        _ => {}
    }
    facts.extend(
        windows
            .iter()
            .map(|w| format!("{}: {}% left", w.label, w.left_pct)),
    );
    facts.join(". ")
}

impl MobileApp {
    pub(super) fn render_composer_usage(
        &self,
        session: &SessionState,
        preview_tab: Option<u64>,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        self.account.as_ref()?;
        session.session_id.as_deref().filter(|id| !id.is_empty())?;
        let tab = preview_tab.unwrap_or(self.active_tab);
        let preview = preview_tab.is_some();
        let context = if self.computer_session(tab).is_none()
            && session.phase == ConnectionPhase::Connected
        {
            session.context_window
        } else {
            ContextWindow::default()
        };
        let now = sidebar::now_ms();
        let report = self.composer_limits(session, tab, now);
        let windows = report.as_ref().map_or(&[][..], |r| r.windows.as_slice());
        if context == ContextWindow::default() && windows.is_empty() {
            return None;
        }
        // Match the route row's JetBrains Mono advance and 12pt editor insets.
        let cell = f32::from(crate::system::fs(SIZE)) * 0.6;
        let cells = ((self.content_width() - 24. - 4.) / cell) as usize;
        let line = Line::fit(context, windows, cells)?;
        if !preview && let Some(report) = &report {
            // Drop the label even on an idle screen. Coalesce sub-frame clock
            // differences between monotonic report age and wall reset times.
            // This never requests a refresh or wakes a parked workspace.
            let next = report.expires_at_ms.div_ceil(100) * 100;
            window.use_keyed_state(("composer-expiry", next), cx, |_, cx| {
                cx.spawn(async move |clock, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(next - now))
                        .await;
                    let _ = clock.update(cx, |_, cx| cx.notify());
                })
            });
        }
        let color = match line.least_left {
            Some(0) => t.error,
            Some(1..=25) => t.warning,
            _ => t.text_secondary,
        };
        let selector = |id: &str| {
            if preview {
                format!("preview-{id}")
            } else {
                id.to_owned()
            }
        };
        Some(
            div()
                .id("chat-usage")
                .debug_selector(|| selector("chat-usage"))
                .when(!preview, |d| {
                    d.role(gpui::Role::Label)
                        .aria_label(spoken(context, windows))
                })
                .w_full()
                .min_w_0()
                .h(px(height()))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .line_height(px(height()))
                .whitespace_nowrap()
                .overflow_hidden()
                .when(!line.context.is_empty(), |d| {
                    d.child(
                        label(line.context, t.text_secondary, SIZE)
                            .debug_selector(|| selector("usage-context")),
                    )
                    .when(!line.limits.is_empty(), |d| {
                        d.child(label(" · ", t.text_muted, SIZE))
                    })
                })
                .when(!line.limits.is_empty(), |d| {
                    d.child(
                        label(line.limits, color, SIZE).debug_selector(|| selector("usage-limits")),
                    )
                }),
        )
    }
}

#[cfg(test)]
#[path = "composer_usage_tests.rs"]
mod tests;
