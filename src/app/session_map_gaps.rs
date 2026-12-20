//! Gap buttons are not cards. They follow the camera but never participate
//! in selection, toolbar counts, or the pan and pinch recognizers.
use super::*;

pub(super) struct Gap {
    source: u64,
    next: u64,
    center: (f32, f32),
    hit: (f32, f32),
    arm: f32,
}

impl Layout {
    /// Each track has one insertion point per pair in swipe order: between
    /// stack members, or between whole columns (bottom left to top right).
    pub(super) fn gaps(&self, motion: &Transform, screen: (f32, f32)) -> impl Iterator<Item = Gap> {
        let aspect = self.panel.0 / self.panel.1;
        self.tracks.iter().flat_map(move |track| {
            self.panels[track.panels.clone()]
                .windows(2)
                .filter_map(move |pair| {
                    let (source, x, _, h) = pair[0];
                    let (next, x2, y2, h2) = pair[1];
                    let narrow = h.min(h2) * aspect;
                    let vertical = x == x2;
                    let center = if vertical {
                        motion.at(x + narrow / 2., y2 - GAP / 2.)
                    } else {
                        motion.at(x2 - GAP / 2., track.top + track.height / 2.)
                    };
                    if !(0.0..screen.0).contains(&center.0)
                        || !(TOOLBAR..screen.1 + TOOLBAR).contains(&center.1)
                    {
                        return None;
                    }
                    // Grow the touch region into the edges of the cards, never
                    // their centers. At a stack junction split the distance with
                    // the perpendicular + so neither button can steal the other.
                    let w = if h.min(h2) < track.height {
                        (narrow + GAP) / 2.
                    } else {
                        narrow / 2. + GAP
                    };
                    let height = if vertical { h / 2. + GAP } else { track.height };
                    let hit = (
                        (w * motion.scale).min(44.),
                        (height * motion.scale).min(44.),
                    );
                    let arm = (GAP * motion.scale * 0.6)
                        .clamp(7., 14.)
                        .min(hit.0.min(hit.1) * 0.75);
                    Some(Gap {
                        source,
                        next,
                        center,
                        hit,
                        arm,
                    })
                })
        })
    }
}

impl MobileApp {
    pub(super) fn render_map_gap(
        &self,
        gap: Gap,
        chrome: f32,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Gap {
            source,
            next,
            center: (x, y),
            hit: (w, h),
            arm,
        } = gap;
        // Capture the destination now. A heartbeat, a catalog replacement or
        // a new account between down and up must not change where a tap goes.
        let computer = self.computer_session(source).is_some()
            || self
                .tab_session(source)
                .is_some_and(|s| s.computer_draft.is_some());
        let shortcut = self.tab_shortcut(source, SessionShortcut::Repo);
        let shortcut = if shortcut.needs_repo() {
            self.tab_shortcut(source, SessionShortcut::Home)
        } else {
            shortcut
        };
        let destination = if computer { "computer" } else { "Cloud" };
        let title = |id| {
            self.tab_session(id)
                .and_then(|s| s.session_title.as_deref())
                .unwrap_or("New session")
        };
        let supported = shortcut.available() && (!computer || shortcut.targets_computer());
        let color = if supported { t.accent } else { t.text_muted };
        let stroke = (arm / 7.).max(1.);
        let bar = |width, height| {
            div()
                .absolute()
                .left(px((w - width) / 2.))
                .top(px((h - height) / 2.))
                .w(px(width))
                .h(px(height))
                .rounded(px(stroke / 2.))
                .bg(color)
        };
        div()
            .id(gpui::SharedString::from(format!("map-gap-{source}-{next}")))
            .debug_selector(move || format!("map-gap-{source}-{next}"))
            .a11y_button(format!(
                "New {destination} session between {} and {}",
                title(source),
                title(next)
            ))
            .absolute()
            .left(px(x - w / 2.))
            .top(px(y - h / 2.))
            .w(px(w))
            .h(px(h))
            .opacity(chrome)
            .cursor_pointer()
            .child(bar(arm, stroke))
            .child(bar(stroke, arm))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                if !this.map.interactive() {
                    return;
                }
                let neighbor = this
                    .workspace_tabs(source)
                    .skip_while(|&id| id != source)
                    .nth(1);
                if neighbor != Some(next) {
                    return;
                }
                this.map.set_open(false);
                if supported {
                    this.run_shortcut(&shortcut, window, cx);
                } else {
                    this.toast("Connect a computer that supports starting sessions");
                }
                cx.notify();
            }))
    }
}
