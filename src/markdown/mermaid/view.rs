//! A figure occupies one measured transcript row. Interaction never resizes it.
//! The graph is shared, but every occurrence owns its own zoom and selection.
use super::{
    Target,
    flow::{self, Fit, Space},
    paint::{self, Ink, Projection},
};
use crate::{
    inline_zoom::{self, Zoom},
    theme::{FONT, Theme},
};
use form_mermaid::Scene;
use gpui::{
    App, AvailableSpace, Bounds, ClipboardItem, Div, Entity, FontWeight, Pixels, Role, Window,
    canvas, div, prelude::*, px, size,
};
use std::sync::Arc;

const MAX_ZOOM: f32 = 12.;
const TOOLBAR: f32 = 44.;

pub(super) fn space(column: Pixels, reader: Pixels, tail: Pixels) -> Space {
    // Reserve the pinned prompt, its feather, and the reader's end padding.
    // Leave the next sentence in view, but a long essay must not shrink the
    // graph to nothing. Never vary the reserve as a prompt scrolls into view.
    let line = crate::system::fs(21.);
    let pin_lines = if reader < crate::system::fs(240.) {
        1.
    } else {
        2.
    };
    let pin = line * pin_lines + px(50.);
    let surrounding = (pin + tail.min(line * 2. + px(12.))).min(reader * 0.4);
    let card = (reader * 0.87).min(reader - surrounding);
    Space {
        width: column.into(),
        height: f32::from(card - px(TOOLBAR)).floor().max(44.),
        body: crate::system::fs(13.5).into(),
    }
}

#[derive(Default)]
struct Inspector {
    selected: Option<Target>,
    copied: bool,
    viewport: Bounds<Pixels>,
}

#[derive(Clone)]
struct Figure {
    index: usize,
    scene: Arc<Scene>,
    wrap: usize,
    ink: Ink,
    zoom: Entity<Zoom>,
    inspector: Entity<Inspector>,
}

impl Figure {
    fn select(&self, target: Option<Target>, cx: &mut App) {
        self.inspector.update(cx, |s, cx| {
            s.selected = target.filter(|t| Some(*t) != s.selected);
            s.copied = false;
            cx.notify();
        });
    }

    fn toggle_zoom(&self, cx: &mut App) {
        let inspector = self.inspector.read(cx);
        let bounds = inspector.viewport;
        let focus = inspector.selected.map(|t| t.anchor(&self.scene));
        self.zoom.update(cx, |zoom, cx| {
            if zoom.zoom > 1. {
                zoom.fit();
            } else {
                // A dense overview can need more than 2x to reach body size.
                let fitted = Projection::new(&self.scene, bounds, *zoom);
                zoom.zoom = (f32::from(crate::system::fs(13.5)) / (flow::BODY * fitted.scale))
                    .clamp(2., MAX_ZOOM);
                if let Some(p) = focus {
                    let view = Projection::new(&self.scene, bounds, *zoom);
                    zoom.offset = bounds.center() - view.at(p);
                    zoom.clamp(bounds, self.scene.width / self.scene.height);
                }
            }
            cx.notify();
        });
    }

    fn controls(&self, view: Projection, cx: &App) -> impl IntoElement {
        let index = self.index;
        let selected = self.inspector.read(cx).selected;
        let figure = self.clone();
        let mut layer = div()
            .id("mermaid-surface")
            .role(Role::Group)
            .aria_label("Mermaid flowchart")
            .relative()
            .size_full()
            .cursor_pointer()
            .on_click(move |event, _, cx| {
                cx.stop_propagation();
                let hit = view.edge_at(&figure.scene, event.position());
                if hit.is_some() || selected.is_some() {
                    figure.select(hit, cx);
                } else {
                    figure.toggle_zoom(cx);
                }
            });
        // Create one real GPUI control per visible object, not one button
        // for the whole image. Put nodes above line targets at junctions.
        for target in Target::all(&self.scene) {
            let label = target.label(&self.scene);
            let bounds = match label {
                Some(l) => view.bounds(l),
                None => {
                    Bounds::centered_at(view.at(target.anchor(&self.scene)), size(px(14.), px(14.)))
                }
            };
            if !bounds.intersects(&view.viewport) {
                continue;
            }
            let (kind, id) = match target {
                Target::Node(i) => ("node", i),
                Target::Edge(i) => ("edge", i),
            };
            let here = self.clone();
            let origin = bounds.origin - view.viewport.origin;
            let control = div()
                .id((kind, id))
                .debug_selector(move || format!("mermaid-{index}-{kind}-{id}"))
                .role(Role::Button)
                .aria_label(target.describe(&self.scene))
                .aria_selected(Some(target) == selected)
                .absolute()
                .left(origin.x)
                .top(origin.y)
                .w(bounds.size.width)
                .h(bounds.size.height)
                .flex()
                .justify_center()
                .items_center()
                .cursor_pointer()
                .when_some(label, |d, label| {
                    // The plan reserves these very line boxes. Preserve breaks
                    // while zooming. The accessible label stays unwrapped.
                    let em = if kind == "node" {
                        flow::BODY
                    } else {
                        flow::CAPTION
                    };
                    let font = px((view.scale * em).clamp(1., 96.));
                    d.font_family(FONT)
                        .text_size(font)
                        .line_height(font * flow::LINE)
                        .font_weight(if kind == "node" {
                            FontWeight::BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(self.ink.text(target))
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .flex_col()
                                .items_center()
                                .whitespace_nowrap()
                                .children(
                                    flow::lines(&label.text, self.wrap)
                                        .map(|line| div().flex_none().child(line.to_owned())),
                                ),
                        )
                })
                .on_click(move |event, _, cx| {
                    cx.stop_propagation();
                    // Plain links have 14pt semantic buttons. In a dense
                    // overview their boxes can cover other routes. Resolve
                    // taps against the ink, not the order of the buttons.
                    // Keyboard activation still addresses this exact ID.
                    let hit = if target.label(&here.scene).is_none()
                        && !matches!(event, gpui::ClickEvent::Keyboard(_))
                    {
                        view.edge_at(&here.scene, event.position())
                            .unwrap_or(target)
                    } else {
                        target
                    };
                    here.select(Some(hit), cx);
                });
            layer = layer.child(control);
        }
        layer
    }

    fn plot(&self) -> impl IntoElement {
        let prepare = self.clone();
        let figure = self.clone();
        canvas(
            move |viewport, window, cx| {
                if viewport.size.width <= px(0.)
                    || viewport.size.height <= px(0.)
                    || !viewport.intersects(&window.content_mask().bounds)
                {
                    return None;
                }
                let resized = prepare.inspector.update(cx, |s, _| {
                    let changed = s.viewport.size != viewport.size;
                    s.viewport = viewport;
                    changed
                });
                if resized && prepare.zoom.read(cx).zoom > 1. {
                    // Pixel offsets from the old layout do not address the new
                    // tracks. Keep the selection but restore the new overview.
                    prepare.zoom.update(cx, |zoom, cx| {
                        zoom.fit();
                        cx.notify();
                    });
                }
                let view = Projection::new(&prepare.scene, viewport, *prepare.zoom.read(cx));
                // Measure and position native labels at the final column size,
                // without allowing them to resize the transcript or each other.
                let mut controls = prepare.controls(view, cx).into_any_element();
                controls.prepaint_as_root(
                    viewport.origin,
                    viewport.size.map(AvailableSpace::Definite),
                    window,
                    cx,
                );
                Some((view, controls))
            },
            move |_, prepared, window, cx| {
                if let Some((view, mut controls)) = prepared {
                    paint::scene(
                        &figure.scene,
                        view,
                        figure.ink,
                        figure.inspector.read(cx).selected,
                        window,
                    );
                    controls.paint(window, cx);
                }
            },
        )
        .absolute()
        .inset_0()
    }

    fn toolbar(&self, theme: Theme, cx: &App) -> Div {
        let index = self.index;
        let inspector = self.inspector.read(cx);
        let selected = inspector.selected;
        let zoomed = self.zoom.read(cx).zoom > 1.;
        let action = if zoomed { "Fit" } else { "Zoom" };
        let caption = match selected {
            Some(target) => target.describe(&self.scene),
            None if self.scene.edges.is_empty() => "Tap a node".into(),
            None => "Tap a node or line".into(),
        };
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || format!("mermaid-{index}-{id}"))
                .role(Role::Button)
                .aria_label(label)
                .cursor_pointer()
                .h_full()
                .min_w(px(44.))
                .px(px(7.))
                .flex_none()
                .flex()
                .justify_center()
                .items_center()
                .text_color(self.ink.accent())
                .font_weight(FontWeight::BOLD)
                .child(label)
        };
        let figure = self.clone();
        div()
            .h(px(TOOLBAR))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .pl(px(10.))
            .pr(px(4.))
            .border_t_1()
            .border_color(theme.input_border)
            .font_family(FONT)
            // Keep all three phone actions reachable on narrow screens.
            .text_size(crate::system::fs(12.).min(px(15.)))
            .line_height(crate::system::fs(18.).min(px(24.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if selected.is_some() {
                        theme.text_strong
                    } else {
                        theme.text_secondary
                    })
                    .child(caption),
            )
            .when_some(selected, |d, target| {
                let text = target.text(&self.scene);
                let state = self.inspector.clone();
                d.when(cfg!(any(target_os = "ios", target_os = "android")), |d| {
                    let text = text.clone();
                    d.child(button("select", "Select").on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        window.blur(cx);
                        window.dismiss_virtual_keyboard();
                        crate::text_selection::present(&text);
                    }))
                })
                .child(
                    button("copy", if inspector.copied { "Copied" } else { "Copy" })
                        .aria_label(format!("Copy {text}"))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                            state.update(cx, |s, cx| {
                                s.copied = true;
                                cx.notify();
                            });
                        }),
                )
            })
            .child(
                button("zoom", action)
                    .aria_label(format!("{action} flowchart"))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        figure.toggle_zoom(cx);
                    }),
            )
    }
}

pub(super) fn figure(
    fit: Fit,
    id: u64,
    index: usize,
    theme: Theme,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let Fit {
        scene,
        height,
        wrap,
    } = fit;
    let aspect = scene.width / scene.height;
    let ink = Ink {
        dark: theme.background.l < 0.5,
    };
    let zoom = window.use_keyed_state(("mermaid-zoom", id), cx, |_, _| Zoom::default());
    let inspector =
        window.use_keyed_state(("mermaid-inspector", id), cx, |_, _| Inspector::default());
    let figure = Figure {
        index,
        scene,
        wrap,
        ink,
        zoom: zoom.clone(),
        inspector,
    };
    div().w_full().min_w_0().child(
        div()
            .id(("mermaid", id))
            .relative()
            .w_full()
            .min_w_0()
            .rounded(px(8.))
            .overflow_hidden()
            .bg(theme.code_bg)
            .child(
                div()
                    .debug_selector(move || format!("mermaid-figure-{index}"))
                    .relative()
                    .w_full()
                    .h(px(height))
                    .overflow_hidden()
                    .child(figure.plot())
                    .child(inline_zoom::gestures(zoom, aspect, MAX_ZOOM)),
            )
            .child(figure.toolbar(theme, cx))
            .child(crate::ink_border::ink_frame(8., theme.input_border)),
    )
}
