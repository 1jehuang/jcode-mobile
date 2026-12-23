//! Read-only usage shares the route's spare width. Never borrow Cloud token
//! counts for a computer transcript, even in the spoken detail.
use super::composer_context::{FONT_SIZE, line_height};
use super::*;
use jcode_mobile_core::{account_usage::UsageWindow, session::ContextWindow};

const SEPARATOR: &str = " · ";

pub(super) struct Usage {
    pub(super) inline: Option<gpui::Stateful<gpui::Div>>,
    pub(super) detail: String,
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
    width: f32,
}

impl Line {
    /// Compact the context before dropping a limit. If only one window fits,
    /// show the most constrained one, never a clipped percentage.
    fn fit(context: ContextWindow, windows: &[&UsageWindow], available: f32) -> Option<Self> {
        if available <= 0. {
            return None;
        }
        // Match the route's JetBrains Mono advance, rounding up each label
        // separately because they are laid out as distinct flex children.
        let cell = f32::from(crate::system::fs(FONT_SIZE)) * 0.6;
        let measure = |s: &str| (s.chars().count() as f32 * cell).ceil();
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
                .join(SEPARATOR);
            if !limits.is_empty() {
                limits.push_str(" left");
            }
            let limits_width = measure(&limits);
            for reading in &readings {
                let mut width = measure(reading) + limits_width;
                if !reading.is_empty() && !limits.is_empty() {
                    width += measure(SEPARATOR);
                }
                // GPUI rounds each child at the device scale. Keep a pixel
                // per run so the first or last digit cannot be clipped.
                if width > 0. && width + 3. <= available {
                    return Some(Self {
                        context: reading.clone(),
                        limits,
                        least_left: selected.iter().map(|w| w.left_pct).min(),
                        width: width + 3.,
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
        available: f32,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Usage> {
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
        // The route can still expose the full detail when no reading fits.
        // Its limits need to expire on an idle screen in that case too.
        if !preview && let Some(report) = &report {
            composer_context::expire_at("composer-expiry", now, report.expires_at_ms, window, cx);
        }
        let detail = spoken(context, windows);
        let inline = Line::fit(context, windows, available).map(|line| {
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
            div()
                .id("chat-usage")
                .debug_selector(|| selector("chat-usage"))
                .when(!preview, |d| {
                    d.role(gpui::Role::Label).aria_label(detail.clone())
                })
                .w(px(line.width))
                .h(px(line_height()))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .line_height(px(line_height()))
                .whitespace_nowrap()
                .overflow_hidden()
                .when(!line.context.is_empty(), |d| {
                    d.child(
                        label(line.context, t.text_secondary, FONT_SIZE)
                            .debug_selector(|| selector("usage-context")),
                    )
                    .when(!line.limits.is_empty(), |d| {
                        d.child(label(SEPARATOR, t.text_muted, FONT_SIZE))
                    })
                })
                .when(!line.limits.is_empty(), |d| {
                    d.child(
                        label(line.limits, color, FONT_SIZE)
                            .debug_selector(|| selector("usage-limits")),
                    )
                })
        });
        Some(Usage { inline, detail })
    }
}

#[cfg(test)]
#[path = "composer_usage_tests.rs"]
mod tests;
