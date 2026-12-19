//! Desktop stand-ins for the SF Symbols registered by `notify::AppleAction`.
use super::*;
use gpui::{PathBuilder, point};

pub(super) fn icon(action: AppleAction, color: Hsla) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let p = |x, y| point(px(x), px(y));
            let mut pen = PathBuilder::stroke(px(1.6));
            match action {
                AppleAction::Reply => {
                    pen.move_to(p(8., 3.));
                    pen.line_to(p(1.5, 9.));
                    pen.line_to(p(8., 15.));
                    pen.line_to(p(8., 11.5));
                    pen.curve_to(p(18.5, 17.), p(15.5, 11.5));
                    pen.curve_to(p(8., 6.5), p(18.5, 6.5));
                    pen.close();
                }
                AppleAction::Answer => {
                    pen.move_to(p(5., 14.5));
                    pen.curve_to(p(1.5, 11.), p(1.5, 14.5));
                    pen.line_to(p(1.5, 6.));
                    pen.curve_to(p(5., 2.5), p(1.5, 2.5));
                    pen.line_to(p(15., 2.5));
                    pen.curve_to(p(18.5, 6.), p(18.5, 2.5));
                    pen.line_to(p(18.5, 11.));
                    pen.curve_to(p(15., 14.5), p(18.5, 14.5));
                    pen.line_to(p(9., 14.5));
                    pen.line_to(p(5., 17.5));
                    pen.close();
                    pen.move_to(p(5., 7.));
                    pen.line_to(p(15., 7.));
                    pen.move_to(p(5., 10.));
                    pen.line_to(p(12., 10.));
                }
                AppleAction::Continue => {
                    pen.move_to(p(2., 10.));
                    pen.line_to(p(17.5, 10.));
                    pen.add_polygon(&[p(11., 3.5), p(17.5, 10.), p(11., 16.5)], false);
                }
                AppleAction::Open => {
                    pen.move_to(p(10., 3.5));
                    pen.line_to(p(5., 3.5));
                    pen.curve_to(p(2., 6.5), p(2., 3.5));
                    pen.line_to(p(2., 15.));
                    pen.curve_to(p(5., 18.), p(2., 18.));
                    pen.line_to(p(13.5, 18.));
                    pen.curve_to(p(16.5, 15.), p(16.5, 18.));
                    pen.line_to(p(16.5, 10.));
                    pen.move_to(p(8.5, 11.5));
                    pen.line_to(p(18., 2.));
                    pen.add_polygon(&[p(12., 2.), p(18., 2.), p(18., 8.)], false);
                }
            }
            pen.translate(bounds.origin);
            if let Ok(path) = pen.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size(px(20.))
    .flex_none()
}
