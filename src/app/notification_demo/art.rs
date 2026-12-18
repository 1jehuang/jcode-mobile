//! Small vector stand-ins for the widget's SF Symbols. The progress path uses
//! the same 16pt circle, 2.5pt stroke, rounded ends and 12 o'clock start.
use super::*;
use gpui::{PathBuilder, point};
use jcode_mobile_core::agents::AgentState;

#[derive(Copy, Clone)]
pub(super) enum Mark {
    Cloud,
    Laptop,
    Status(AgentState),
    Ring(f32),
}

pub(super) fn mark(kind: Mark, color: Hsla, size: f32) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let p = |x, y| point(px(x), px(y));
            let mut paint = |mut path: PathBuilder, tint: Hsla| {
                path.scale(size / 16.);
                path.translate(bounds.origin);
                if let Ok(path) = path.build() {
                    window.paint_path(path, tint);
                }
            };
            let mut pen = PathBuilder::stroke(px(1.35));
            match kind {
                Mark::Ring(fraction) => {
                    let at = |t: f32| {
                        let (s, c) = (t * std::f32::consts::TAU).sin_cos();
                        p(8. + 8. * s, 8. - 8. * c)
                    };
                    let arc = |amount| {
                        let mut path = PathBuilder::stroke(px(2.5));
                        path.move_to(at(0.));
                        for i in 1..=64 {
                            path.line_to(at(amount * i as f32 / 64.));
                        }
                        path
                    };
                    paint(arc(1.), gpui::rgba(0xffffff33).into());
                    if fraction > 0. {
                        paint(arc(fraction), color);
                        for t in [0., fraction] {
                            let mut cap = PathBuilder::fill();
                            let tip = at(t);
                            cap.move_to(tip + p(1.25, 0.));
                            for i in 1..=12 {
                                let (s, c) = (std::f32::consts::TAU * i as f32 / 12.).sin_cos();
                                cap.line_to(tip + p(c * 1.25, s * 1.25));
                            }
                            cap.close();
                            paint(cap, color);
                        }
                    }
                    return;
                }
                Mark::Cloud => {
                    pen = PathBuilder::fill();
                    pen.move_to(p(3., 13.));
                    pen.cubic_bezier_to(p(2.8, 7.), p(-0.8, 13.), p(-1., 7.5));
                    pen.cubic_bezier_to(p(12.5, 6.), p(3.3, 1.), p(11., 1.2));
                    pen.cubic_bezier_to(p(12., 13.), p(17., 6.5), p(17., 13.));
                    pen.close();
                }
                Mark::Laptop => {
                    pen.add_polygon(&[p(2., 12.), p(2., 3.), p(14., 3.), p(14., 12.)], true);
                    pen.move_to(p(0., 13.));
                    pen.line_to(p(16., 13.));
                }
                Mark::Status(AgentState::Running) => {
                    pen.add_polygon(&[p(7., 7.), p(1., 13.), p(3., 15.), p(9., 9.)], false);
                    pen.move_to(p(3., 3.5));
                    pen.curve_to(p(10., 3.), p(7., 0.));
                    pen.add_polygon(
                        &[
                            p(10., 3.),
                            p(12., 5.),
                            p(12.8, 4.3),
                            p(15., 6.5),
                            p(11.8, 9.7),
                            p(9.6, 7.5),
                            p(10.2, 6.8),
                            p(7., 4.),
                        ],
                        false,
                    );
                }
                Mark::Status(AgentState::Waiting) => {
                    pen.move_to(p(4., 12.));
                    pen.curve_to(p(4., 2.), p(-2., 8.));
                    pen.curve_to(p(13., 3.), p(10., -0.4));
                    pen.cubic_bezier_to(p(7., 13.), p(18., 7.), p(14., 14.));
                    pen.line_to(p(3., 15.));
                    pen.close();
                    pen.move_to(p(6.4, 6.));
                    pen.cubic_bezier_to(p(9.5, 6.), p(6.5, 3.6), p(10., 4.));
                    pen.curve_to(p(8., 8.7), p(8., 7.3));
                    pen.move_to(p(8., 9.7));
                    pen.line_to(p(8., 11.));
                }
                Mark::Status(AgentState::Error) => {
                    pen.add_polygon(&[p(8., 1.5), p(15., 14.), p(1., 14.)], true);
                    pen.move_to(p(8., 5.8));
                    pen.line_to(p(8., 10.));
                    pen.move_to(p(8., 11.));
                    pen.line_to(p(8., 12.4));
                }
            }
            paint(pen, color);
        },
    )
    .size(px(size))
    .flex_none()
}

/// Fixed sample indicators, not readings from the user's device. The expanded
/// island replaces the status bar and the Lock Screen has its own large clock.
pub(super) fn status_bar(safe: SafeArea, lock: bool) -> gpui::Div {
    let bars = div()
        .flex()
        .items_end()
        .gap(px(1.5))
        .children([4., 6., 9., 12.].map(|height| {
            div()
                .w(px(3.))
                .h(px(height))
                .rounded(px(0.9))
                .bg(gpui::white())
        }));
    let battery = div()
        .flex()
        .items_center()
        .gap(px(1.))
        .child(
            div()
                .w(px(25.))
                .h(px(12.))
                .border_1()
                .border_color(gpui::rgba(0xffffff99))
                .p(px(1.))
                .rounded(px(4.))
                .child(div().w(px(18.)).h_full().rounded(px(2.)).bg(gpui::white())),
        )
        .child(
            div()
                .w(px(1.5))
                .h(px(4.))
                .rounded_full()
                .bg(gpui::rgba(0xffffff99)),
        );
    div()
        .absolute()
        .left(px(35.))
        .right(px(29.))
        .top(px(10. - safe.top))
        .h(px(36.))
        .flex()
        .items_center()
        .justify_between()
        .text_size(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(gpui::white())
        .child(div().child(if lock { "" } else { "9:41" }))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(bars)
                .child(battery),
        )
}
