//! Per-frame glue for `crate::system`: re-read iOS settings, keep the orbs in
//! step with Reduce Motion and appearance, index sessions in Spotlight, open
//! sessions tapped there, and the persistent iPad sidebar on wide layouts.

use gpui::{AnyElement, Context, Window, div, prelude::*, px};

use super::MobileApp;
use crate::ink_border::InkBorder;
use crate::system;
use crate::theme::Theme;

/// Width at which the session list docks beside the chat (iPad, landscape).
pub(super) const WIDE_MIN: f32 = 700.;
const SIDEBAR_WIDTH: f32 = 300.;

impl MobileApp {
    /// Call at the top of `render`.
    pub(super) fn system_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let w = self.screen_width(window);
        // The preview bezel is part of the fixed device size, not the chat.
        // Using its outer width rewraps neighboring panels on tab activation.
        let bezel = if self.device.is_some() && std::env::var_os("JCODE_MOBILE_FRAMELESS").is_none() { 2. } else { 0. };
        let content = (if w >= WIDE_MIN && self.account.is_some() { w - SIDEBAR_WIDTH } else { w } - bezel).max(1.);
        self.content_width = content;
        let changed = system::poll(cx);
        // Setters are idempotent. Synchronize every entity, including newly
        // parked orbs, rather than a process-global "already synced" flag.
        {
            let reduce = system::reduce_motion();
            let theme = if system::is_light() {
                gpui_thinking_orbs::OrbTheme::Light
            } else {
                gpui_thinking_orbs::OrbTheme::Dark
            };
            for orb in [self.activity_orb.clone(), self.status_orb.clone()].into_iter()
                .chain(self.parked.iter().flat_map(|p| [p.preview_activity_orb.clone(), p.preview_status_orb.clone()])) {
                orb.update(cx, |o, cx| {
                    o.set_reduced_motion(reduce, cx);
                    o.set_theme(theme, cx);
                });
            }
        }
        if changed { window.refresh(); }
        for id in system::take_spotlight_opens() {
            self.open_session(id, None, cx);
        }
        if self.account.is_some() {
            system::index_sessions(
                (cx.entity_id(), self.auth_generation),
                self.session.session_list.iter()
                    .filter(|s| s.parent_session_id.is_none())
                    .map(|s| (s.session_id.as_str(), s.title.as_deref(), s.working_dir.as_deref())),
                || self.session.session_list.iter()
                    .filter(|s| s.parent_session_id.is_none())
                    .map(|s| (s.session_id.clone(), super::sidebar::session_title(s), s.working_dir.clone()))
                    .collect(),
            );
        }
        system::schedule_platform_retry(cx);
    }

    /// Width of the chat column: the phone screen, or what the iPad sidebar leaves.
    pub(super) fn content_width(&self) -> f32 {
        let w = self.content_width;
        if w > 0. { w } else { self.device.map_or(390., |(w, _)| w) }
    }

    /// Logical screen width (preview device or real viewport).
    pub(super) fn screen_width(&self, window: &Window) -> f32 {
        self.device.map_or_else(|| f32::from(window.viewport_size().width), |(w, _)| w)
    }

    /// iPad/wide: chat with the session list docked on the left. Narrow:
    /// `body` unchanged (the slide-in drawer serves phones).
    pub(super) fn wrap_wide(&mut self, body: AnyElement, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.screen_width(window) < WIDE_MIN || self.account.is_none() {
            return body;
        }
        let sidebar = div()
            .id("wide-sidebar")
            .flex_none()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .bg(t.background)
            .pr(px(1.))
            .ink_right(t.input_border)
            .child(self.render_quick_actions(t, cx))
            .child(self.render_drawer_search(t, cx))
            .child(self.render_session_list(t, window, cx))
            .child(self.render_account_footer(t, cx));
        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(sidebar)
            .child(div().flex().flex_col().flex_1().min_w_0().h_full().child(body))
            .into_any_element()
    }
}

/// Sign-out: drop the Spotlight entries for this account.
pub(super) fn forget_index() {
    system::clear_index();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::navigation_coverage::{draw, mount};

    #[gpui::test]
    fn interleaved_app_layouts_keep_their_own_content_width(cx: &mut gpui::TestAppContext) {
        let (view, cx) = mount(cx);
        draw(cx);
        let original = view.read_with(cx, |app, _| app.content_width());
        let other = cx.update(|window, cx| cx.new(|cx| {
            let mut app = MobileApp::new_offline(crate::app::SafeArea { top: 20., bottom: 0. }, window, cx);
            app.device = Some((320., 568.));
            app.system_tick(window, cx);
            app
        }));
        let narrow = other.read_with(cx, |app, _| app.content_width());
        assert_eq!(original - narrow, 70.);
        view.read_with(cx, |app, _| assert_eq!(app.content_width(), original,
            "another app's layout may not change header sizing or transcript cache keys"));
        draw(cx);
        other.read_with(cx, |app, _| assert_eq!(app.content_width(), narrow));
    }
}
