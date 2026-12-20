//! The inset stays fixed in canvas space. Only the viewport moves with the camera.
use super::*;

const EDGE: f32 = 12.;
const GUTTER: f32 = 6.;

/// Includes both gutters, but not the outer margin.
fn inset_size(layout: &Layout, screen: (f32, f32)) -> (f32, f32) {
    let width = (screen.0 * 0.29).min(132.).floor();
    let height = (screen.1 * 0.22).min(108.).floor();
    let scale = ((width - 2. * GUTTER) / layout.size.0).min((height - 2. * GUTTER) / layout.size.1);
    if scale <= 0. {
        return (0., 0.);
    }
    (
        layout.size.0 * scale + 2. * GUTTER,
        layout.size.1 * scale + 2. * GUTTER,
    )
}

/// Only shrink Fit if the inset would cover the centered layout. Workspace
/// titles span the screen even when the cards fit beside the inset.
pub(super) fn fit(layout: &Layout, screen: (f32, f32)) -> View {
    let (width, height) = inset_size(layout, screen);
    let centered = View::fit(layout.size, screen);
    if -centered.offset.1 >= EDGE + height
        || (-centered.offset.0 >= EDGE + width && layout.tracks.iter().all(|t| t.title.is_none()))
    {
        return centered;
    }
    let reserve = (EDGE + height).min(screen.1 * 0.32);
    let mut view = View::fit(layout.size, (screen.0, screen.1 - reserve));
    view.offset.1 -= reserve;
    view
}

/// Undo the final transform, including any pan or landing correction. Clip to
/// the canvas so letterboxing never shifts the frame or extends it past Fit.
fn viewport(layout: &Layout, motion: &Transform, screen: (f32, f32)) -> Bounds<f32> {
    let (left, top) = motion.at(0., 0.);
    let camera =
        Bounds::new(point(-left, TOOLBAR - top), size(screen.0, screen.1)) * motion.scale.recip();
    let canvas = Bounds::new(point(0., 0.), size(layout.size.0, layout.size.1));
    canvas.intersect(&camera)
}

pub(super) fn render(
    layout: &Layout,
    motion: &Transform,
    screen: (f32, f32),
    cursor: u64,
    active: u64,
    chrome: f32,
    t: &Theme,
) -> gpui::Div {
    let (width, height) = inset_size(layout, screen);
    if width == 0. || chrome <= 0. {
        return div().absolute();
    }
    let scale = (width - 2. * GUTTER) / layout.size.0;

    // No occlusion, cursor or event handlers: even a card directly beneath
    // the inset must still receive taps and the map's normal gestures.
    let mut inset = div()
        .debug_selector(|| "map-minimap".into())
        .absolute()
        .right(px(EDGE))
        .top(px(TOOLBAR + EDGE))
        .w(px(width))
        .h(px(height))
        .opacity(chrome)
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(9.))
                .border_1()
                .border_color(t.text_muted.opacity(0.5))
                .bg(t.raised.opacity(0.92)),
        );
    let rect = |bounds: Bounds<f32>, stroke: f32| {
        let b = bounds * scale;
        let short = b.size.width.min(b.size.height);
        div()
            .absolute()
            .left(px(GUTTER + b.left()))
            .top(px(GUTTER + b.top()))
            .w(px(b.size.width))
            .h(px(b.size.height))
            .rounded(px((short * 0.2).min(2.)))
            // Borders participate in layout. Never let them inflate a dense row.
            .border(px(stroke.min(short / 2.)))
    };
    let ring = ring_color(t);
    let aspect = layout.panel.0 / layout.panel.1;
    for &(id, x, y, h) in &layout.panels {
        let (color, fill) = if id == cursor {
            (ring, 0.72)
        } else if id == active {
            (t.accent, 0.42)
        } else {
            (t.text_secondary.opacity(0.75), 0.25)
        };
        let card = Bounds::new(point(x, y), size(h * aspect, h));
        inset = inset.child(
            rect(card, 1.)
                .debug_selector(move || format!("map-mini-card-{id}"))
                .border_color(color)
                .bg(color.opacity(fill)),
        );
    }
    inset.child(
        rect(viewport(layout, motion, screen), 1.5)
            .debug_selector(|| "map-minimap-viewport".into())
            .border_color(t.text_strong.opacity(0.92))
            .bg(t.text_strong.opacity(0.08)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::navigation_coverage::{draw, mount, tap, touch_at};
    use crate::system::settings_fixture;
    use gpui::TestAppContext;

    #[test]
    fn fit_ignores_letterboxing_on_either_axis() {
        for (screen, count) in [
            ((390., 760.), 1),
            ((390., 760.), 4),
            ((320., 480.), 128),
            ((740., 240.), 3),
        ] {
            let l = layout(&(0..count).collect::<Vec<_>>(), |_| 0, screen);
            let view = fit(&l, screen);
            if count == 1 || count == 128 {
                assert_eq!(view, View::fit(l.size, screen), "use the existing margin");
            }
            let motion = l.transform(0, screen, view, 1.);
            let v = viewport(&l, &motion, screen);
            assert!(v.left().abs() < 0.001 && v.top().abs() < 0.001);
            assert!((v.right() - l.size.0).abs() < 0.001);
            assert!((v.bottom() - l.size.1).abs() < 0.001);
            let (width, height) = inset_size(&l, screen);
            assert!(
                motion.at(l.size.0, 0.).0 <= screen.0 - EDGE - width + 0.001
                    || motion.at(0., 0.).1 >= TOOLBAR + EDGE + height - 0.001
            );
            assert!(motion.at(l.size.0, l.size.1).1 <= TOOLBAR + screen.1 + 0.001);
            assert!(width > 0. && width <= screen.0 * 0.29);
            assert!(height > 0. && height <= screen.1 * 0.22);
        }
    }

    #[test]
    fn viewport_inverts_the_anchor_pan_and_zoom_below_the_toolbar() {
        let screen = (400., 720.);
        let l = layout(&[0, 1, 2, 3, 4, 5], |_| 0, screen);
        let mut motion = Transform {
            origin: (100., 160.),
            destination: (0., TOOLBAR),
            scale: 2.,
        };
        let mut pan = Pan::default();
        for (dx, dy, x, y) in [(40., 100., 80., 110.), (-80., -200., 120., 210.)] {
            pan.shift(point(px(dx), px(dy)));
            pan.apply(&mut motion, screen, l.size, 1.);
            assert_eq!(
                viewport(&l, &motion, screen),
                Bounds::new(point(x, y), size(200., 360.))
            );
        }
        motion.scale *= 2.;
        assert_eq!(viewport(&l, &motion, screen).size, size(100., 180.));
        pan.shift(point(px(5000.), px(5000.)));
        pan.apply(&mut motion, screen, l.size, 1.);
        assert_eq!(
            viewport(&l, &motion, screen),
            Bounds::new(point(0., 0.), size(PAD + 50., PAD + 90.))
        );
    }

    #[gpui::test]
    fn small_light_phone_shows_real_stacks_inside_the_fit_frame(cx: &mut TestAppContext) {
        const SCREEN: (f32, f32) = (320., 568. - TOOLBAR);
        struct Stack(Layout);
        impl Render for Stack {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let motion = self.0.transform(0, SCREEN, fit(&self.0, SCREEN), 1.);
                div().size_full().child(render(
                    &self.0,
                    &motion,
                    SCREEN,
                    2,
                    1,
                    1.,
                    &Theme::light_neutral(),
                ))
            }
        }
        let tiles = [(1, 1), (1, 2), (2, 1)].map(|(column, row)| {
            let session = serde_json::from_value(serde_json::json!({
                "source": "local", "live": true, "session_id": format!("{column}-{row}"),
                "layout": {"output": 1, "workspace": 1, "column": column, "row": row,
                    "focused": false, "active": false}
            }))
            .unwrap();
            Tile::from_session(&session).unwrap()
        });
        let cards: Vec<_> = tiles
            .iter()
            .enumerate()
            .map(|(i, anchor)| WorkspaceCard {
                id: i as u64 + 1,
                anchor,
                has_window: true,
            })
            .collect();
        let (_, cx) =
            cx.add_window_view(|_, _| Stack(workspace_layout(&cards, &[], |_| 0, SCREEN)));
        cx.simulate_resize(size(px(320.), px(568.)));
        draw(cx);
        let inset = cx.debug_bounds("map-minimap").unwrap();
        assert_eq!(inset.right(), px(320. - EDGE));
        assert_eq!(inset.top(), px(TOOLBAR + EDGE));
        assert!(inset.size.width <= px(320. * 0.29));
        let frame = cx.debug_bounds("map-minimap-viewport").unwrap();
        assert_eq!(frame, inset.inset(px(GUTTER)));
        let top = cx.debug_bounds("map-mini-card-1").unwrap();
        let bottom = cx.debug_bounds("map-mini-card-2").unwrap();
        let right = cx.debug_bounds("map-mini-card-3").unwrap();
        assert_eq!(top.left(), bottom.left());
        assert!(top.bottom() < bottom.top() && top.right() < right.left());
        assert!(top.size.width < right.size.width);
        assert!((bottom.bottom() - right.bottom()).abs() <= px(1.));
        for card in [top, bottom, right] {
            assert_eq!(frame.intersect(&card), card);
        }
    }

    #[gpui::test]
    fn inset_tracks_zoom_and_pan_without_stealing_a_card_tap(cx: &mut TestAppContext) {
        use TouchPhase::*;
        let _settings = settings_fixture(1., true, false);
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            for id in 1..16 {
                app.new_tab(cx);
                app.map.set_row(id, (id / 4) as usize);
            }
            app.focus_tab(1, cx);
            app.map.show_for_test();
            cx.notify();
        });
        draw(cx);
        let inset = cx.debug_bounds("map-minimap").unwrap();
        let fit = cx.debug_bounds("map-minimap-viewport").unwrap();
        let far = cx.debug_bounds("map-mini-card-15").unwrap();
        view.update(cx, |app, cx| {
            app.map.settle_to(0.5);
            cx.notify();
        });
        draw(cx);
        let zoom = cx.debug_bounds("map-minimap-viewport").unwrap();
        assert!(zoom.size.width < fit.size.width && zoom.size.height < fit.size.height);
        assert!(cx.debug_bounds("map-card-15").is_none());
        assert_eq!(cx.debug_bounds("map-mini-card-15"), Some(far));

        // Drag this card under the inset, then start a second drag and a tap there.
        let start = cx.debug_bounds("map-card-5").unwrap().center();
        let at = inset.center();
        assert!(cx.debug_bounds("session-map").unwrap().contains(&start));
        assert!(start.x < at.x && start.y > at.y);
        touch_at(cx, 1, Started, start);
        touch_at(cx, 1, Moved, at);
        touch_at(cx, 1, Ended, at);
        let moved = cx.debug_bounds("map-minimap-viewport").unwrap();
        assert!(moved.center().x < zoom.center().x && moved.center().y > zoom.center().y);
        let end = at + point(px(-24.), px(30.));
        touch_at(cx, 2, Started, at);
        touch_at(cx, 2, Moved, end);
        touch_at(cx, 2, Ended, end);
        let reversed = cx.debug_bounds("map-minimap-viewport").unwrap();
        assert!(reversed.center().x > moved.center().x && reversed.center().y < moved.center().y);
        assert_eq!(cx.debug_bounds("map-minimap"), Some(inset));
        assert!(cx.debug_bounds("map-card-5").unwrap().contains(&at));
        tap(cx, "map-minimap");
        view.read_with(cx, |app, _| assert!(!app.map.open() && app.active_tab == 5));
    }
}
