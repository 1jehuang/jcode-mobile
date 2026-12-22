use super::paint::Projection;
use super::*;
use crate::inline_zoom::Zoom;
use crate::markdown::{Source, StreamFade, render, render_streaming};
use gpui::{
    Bounds, Context, Modifiers, PinchEvent, Render, ScrollDelta, ScrollWheelEvent, TestAppContext,
    TouchPhase, VisualTestContext, div, point, px, size,
};

struct Chat {
    src: String,
    live: bool,
}

impl Render for Chat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let reply = if self.live {
            render_streaming(&self.src, &theme, StreamFade::default())
        } else {
            render(&self.src, &theme, Source::Reply)
        };
        div().w(px(310.)).child(reply)
    }
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

#[gpui::test]
fn closed_fences_share_work_not_zoom_or_attachments(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(Theme::pure_black()));
    let fence = "~~~mermaid\ngraph LR; A-->B\n~~~";
    let (view, cx) = cx.add_window_view(|_, _| Chat {
        src: fence.trim_end_matches('~').to_string(),
        live: true,
    });
    draw(cx);
    assert!(cx.debug_bounds("markdown-code-0").is_some());
    assert!(cx.debug_bounds("mermaid-figure-0").is_none());
    cx.update(|_, cx| assert!(cx.default_global::<Cache>().entries.is_empty()));

    view.update(cx, |chat, cx| {
        chat.src = format!("{fence}\n\n{fence}\n\nMore text");
        cx.notify();
    });
    draw(cx);
    let first = cx
        .debug_bounds("mermaid-figure-0")
        .expect("finished streaming diagram");
    let second = cx.debug_bounds("mermaid-figure-1").unwrap();
    assert_eq!(first.size.width, px(310.));
    assert!(second.top() >= first.bottom());
    assert!(cx.debug_bounds("markdown-code-0").is_none());
    cx.update(|_, cx| assert_eq!(cx.global::<Cache>().entries.len(), 1));
    let node = cx.debug_bounds("mermaid-0-node-0").unwrap();
    let neighbor = cx.debug_bounds("mermaid-1-node-0").unwrap();
    tap(cx, "mermaid-0-edge-0");
    assert_copy(cx, "A → B");
    tap(cx, "mermaid-0-node-0");
    assert!(cx.debug_bounds("mermaid-0-copy").is_some());
    assert!(cx.debug_bounds("mermaid-1-copy").is_none());
    tap(cx, "mermaid-0-zoom");
    let enlarged = cx.debug_bounds("mermaid-0-node-0").unwrap();
    assert!((enlarged.size.width - node.size.width * 2.).abs() <= px(2.));
    assert_eq!(cx.debug_bounds("mermaid-1-node-0"), Some(neighbor));
    assert_eq!(cx.debug_bounds("mermaid-figure-0"), Some(first));
    assert_eq!(cx.debug_bounds("mermaid-figure-1"), Some(second));

    // Theme changes and streaming finalization keep one immutable layout,
    // and don't reset the per-occurrence transform or selection.
    cx.update(|_, cx| cx.set_global(Theme::light_neutral()));
    view.update(cx, |chat, cx| {
        chat.live = false;
        cx.notify();
    });
    draw(cx);
    assert_eq!(cx.debug_bounds("mermaid-0-node-0"), Some(enlarged));
    assert!(cx.debug_bounds("mermaid-0-copy").is_some());
    cx.update(|_, cx| assert_eq!(cx.global::<Cache>().entries.len(), 1));
    tap(cx, "mermaid-0-zoom");
    assert_eq!(cx.debug_bounds("mermaid-0-node-0"), Some(node));
    tap(cx, "mermaid-0-node-0");
    assert!(cx.debug_bounds("mermaid-0-copy").is_none());
}

fn tap(cx: &mut VisualTestContext, selector: &'static str) {
    let at = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    cx.simulate_click(at.center(), Modifiers::default());
    draw(cx);
}

fn assert_copy(cx: &mut VisualTestContext, expected: &str) {
    tap(cx, "mermaid-0-copy");
    let text = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(text.as_deref(), Some(expected));
}

#[gpui::test]
fn node_and_edge_taps_copy_decoded_text_not_markup(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(Theme::pure_black()));
    let (_, cx) = cx.add_window_view(|_, _| Chat {
        src: r#"~~~mermaid
graph LR; A["x < y & z"] -->|"a > b & c"| B("It's [OK]!")
~~~"#
            .into(),
        live: false,
    });
    draw(cx);
    let frame = cx.debug_bounds("mermaid-figure-0").unwrap();
    tap(cx, "mermaid-0-node-0");
    assert_copy(cx, "x < y & z");
    tap(cx, "mermaid-0-edge-0");
    assert_copy(cx, "a > b & c");
    tap(cx, "mermaid-0-node-1");
    assert_copy(cx, "It's [OK]!");
    tap(cx, "mermaid-0-zoom");
    assert_copy(cx, "It's [OK]!");
    tap(cx, "mermaid-0-node-1");
    assert!(cx.debug_bounds("mermaid-0-copy").is_none());
    assert_eq!(cx.debug_bounds("mermaid-figure-0"), Some(frame));
}

#[gpui::test]
fn pinch_pan_and_refit_transform_native_hit_targets(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(Theme::pure_black()));
    let (_, cx) = cx.add_window_view(|_, _| Chat {
        src: "~~~mermaid\ngraph LR; A-->B-->C\n~~~".into(),
        live: false,
    });
    draw(cx);
    let frame = cx.debug_bounds("mermaid-figure-0").unwrap();
    let middle = cx.debug_bounds("mermaid-0-node-1").unwrap();
    let position = frame.center();
    for (phase, delta) in [
        (TouchPhase::Started, 0.),
        (TouchPhase::Moved, 4.),
        (TouchPhase::Ended, 0.),
    ] {
        cx.simulate_event(PinchEvent {
            phase,
            position,
            delta,
            ..Default::default()
        });
        draw(cx);
    }
    let magnified = cx.debug_bounds("mermaid-0-node-1").unwrap();
    assert!((magnified.size.width - middle.size.width * 5.).abs() < px(4.));
    assert!(
        cx.debug_bounds("mermaid-0-node-2").is_none(),
        "off-screen labels must not intercept events"
    );
    cx.simulate_event(ScrollWheelEvent {
        position,
        touch_phase: TouchPhase::Started,
        delta: ScrollDelta::Pixels(point(px(-60.), px(0.))),
        ..Default::default()
    });
    draw(cx);
    let moved = cx.debug_bounds("mermaid-0-node-1").unwrap();
    assert_eq!(moved.left(), magnified.left() - px(60.));
    tap(cx, "mermaid-0-node-1");
    assert_copy(cx, "B");
    tap(cx, "mermaid-0-zoom");
    assert_eq!(cx.debug_bounds("mermaid-0-node-1"), Some(middle));
    assert_eq!(cx.debug_bounds("mermaid-figure-0"), Some(frame));
}

#[test]
fn magnified_thick_link_keeps_its_entire_stroke_tappable() {
    let scene = form_mermaid::layout("graph LR; A ==> B").unwrap();
    let frame = Bounds::new(point(px(0.), px(0.)), size(px(360.), px(140.)));
    let mut zoom = Zoom::default();
    zoom.zoom = 12.;
    let view = Projection::new(&scene, frame, zoom);
    let hit = |dy| view.edge_at(&scene, frame.center() + point(px(0.), px(dy)));
    assert_eq!(hit(21.), Some(Target::Edge(0)));
    assert_eq!(hit(30.), None);
}

#[test]
fn route_hit_testing_follows_parallel_links_and_self_loops() {
    let scene = form_mermaid::layout(include_str!(
        "../../../crates/form-mermaid/tests/fixtures/labels.mmd"
    ))
    .unwrap();
    let frame = Bounds::new(point(px(10.), px(21.)), size(px(364.), px(248.)));
    let view = Projection::new(&scene, frame, Zoom::default());
    for (i, edge) in scene.edges.iter().enumerate() {
        let center = view.at(edge.label.as_ref().unwrap().center);
        assert_eq!(view.edge_at(&scene, center), Some(Target::Edge(i)));
        // Still in the caption, but beyond the wire's 8pt touch slop.
        let bottom = center + point(px(0.), px(10.));
        assert_eq!(view.edge_at(&scene, bottom), Some(Target::Edge(i)));
        assert!(Target::Node(edge.from).touches(edge, i));
        assert!(Target::Node(edge.to).touches(edge, i));
        assert!(!Target::Edge(i + 1).touches(edge, i));
    }
    assert!(!Target::Node(0).touches(&scene.edges[2], 2));
    assert_eq!(Target::Edge(1).text(&scene), "Again");
    assert_eq!(Target::Edge(2).text(&scene), "Retry");
    assert_eq!(view.edge_at(&scene, frame.origin), None);
}

#[gpui::test]
fn tall_flowchart_uses_the_whole_column_and_keeps_line_hits(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(Theme::pure_black()));
    let source = include_str!("../../../crates/form-mermaid/tests/fixtures/build.mmd");
    let (_, cx) = cx.add_window_view(|_, _| Chat {
        src: format!("~~~mermaid\n{source}\n~~~"),
        live: false,
    });
    cx.simulate_resize(size(px(390.), px(844.)));
    draw(cx);
    let frame = cx.debug_bounds("mermaid-figure-0").unwrap();
    assert_eq!(frame.size.width, px(310.));
    let button = cx.debug_bounds("mermaid-0-zoom").unwrap();
    assert!(button.bottom() - frame.top() <= px(844. * 0.87 + 1.));
    let left = cx.debug_bounds("mermaid-0-node-1").unwrap();
    let right = cx.debug_bounds("mermaid-0-node-3").unwrap();
    let caption = cx.debug_bounds("mermaid-0-edge-7").unwrap();
    assert!(left.left() > frame.left() && right.right() < frame.right());
    // Center the actual marks, including the outside return rail, rather
    // than the asymmetrical blank margins of the original SVG page.
    assert!((caption.right() + left.left() - frame.center().x * 2.).abs() <= px(2.));
    assert!(right.right() - left.left() > frame.size.width * 0.6);

    // Follow the long return rail, well away from its caption. Use the
    // actual reflowed positions, not a second projection of the source.
    let test = cx.debug_bounds("mermaid-0-node-2").unwrap();
    let wire = point(caption.center().x, test.center().y);
    cx.simulate_click(wire, Modifiers::default());
    draw(cx);
    assert_copy(cx, "No");
    let blank = frame.origin + point(px(10.), px(10.));
    cx.simulate_click(blank, Modifiers::default());
    draw(cx);
    assert!(cx.debug_bounds("mermaid-0-copy").is_none());
    cx.simulate_click(blank, Modifiers::default());
    draw(cx);
    assert!(cx.debug_bounds("mermaid-0-node-3").unwrap().size.width > right.size.width);
    tap(cx, "mermaid-0-zoom");
    assert_eq!(cx.debug_bounds("mermaid-0-node-3"), Some(right));
}

const LONG: &str = "flowchart LR
A[Run the full integration test suite] --> B[Review the deployment report]
B --> C[Publish the signed release build]";

#[gpui::test]
fn reflow_is_per_column_and_wraps_only_display_text(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, false);
    cx.update(|cx| cx.set_global(Theme::pure_black()));
    let (_, cx) = cx.add_window_view(|_, _| Chat {
        src: format!("~~~mermaid\n{LONG}\n~~~"),
        live: false,
    });
    // The window is wide, but Markdown has a 310pt column.
    cx.simulate_resize(size(px(900.), px(640.)));
    draw(cx);
    let frame = cx.debug_bounds("mermaid-figure-0").unwrap();
    let a = cx.debug_bounds("mermaid-0-node-0").unwrap();
    let b = cx.debug_bounds("mermaid-0-node-1").unwrap();
    assert_eq!(frame.size.width, px(310.));
    assert!(a.left() > frame.left() && a.right() < b.left());
    assert!(a.size.height > px(50.), "native multiline label: {a:?}");
    tap(cx, "mermaid-0-node-0");
    assert_copy(cx, "Run the full integration test suite");
    tap(cx, "mermaid-0-zoom");
    assert_copy(cx, "Run the full integration test suite");
    tap(cx, "mermaid-0-zoom");
    assert_eq!(cx.debug_bounds("mermaid-0-node-0"), Some(a));
}

#[gpui::test]
fn measured_following_paragraph_reserves_only_a_bounded_space(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, false);
    cx.update(|cx| cx.set_global(Theme::pure_black()));
    let fence = format!("~~~mermaid\n{}~~~", include_str!("release.mmd"));
    let (view, cx) = cx.add_window_view(|_, _| Chat {
        src: fence.clone(),
        live: false,
    });
    cx.simulate_resize(size(px(390.), px(540.)));
    let mut measure = |suffix: &str| {
        view.update(cx, |chat, cx| {
            chat.src = format!("{fence}\n\n{suffix}");
            cx.notify();
        });
        draw(cx);
        cx.debug_bounds("mermaid-figure-0").unwrap().size.height
    };
    let solo = measure("");
    let short = measure("Done.");
    let two = measure("Run all three checks after fixing the issue.");
    let long = measure(&"Longer explanation. ".repeat(60));
    assert!(solo > short && short > two, "{solo:?} {short:?} {two:?}");
    assert!((long - two).abs() < px(5.), "bound prose reservation");
    assert_eq!(measure(""), solo);
    cx.update(|_, cx| assert_eq!(cx.global::<Cache>().entries.len(), 1));
}

#[test]
fn reflow_preserves_ports_labels_and_loops_at_every_aspect() {
    use form_mermaid::Shape;
    for src in [
        include_str!("release.mmd"),
        LONG,
        include_str!("../../../crates/form-mermaid/tests/fixtures/build.mmd"),
        include_str!("../../../crates/form-mermaid/tests/fixtures/labels.mmd"),
        include_str!("../../../crates/form-mermaid/tests/fixtures/retry.mmd"),
    ] {
        let source = form_mermaid::layout(src).unwrap();
        let graph = flow::Graph::new(source.clone());
        for (width, height, body) in [
            (360., 450., 13.5),
            (290., 215., 13.5),
            (510., 92., 13.5),
            (700., 700., 21.),
            (145., 96., 17.),
            (262., 460., 12.),
        ] {
            let fit = graph.fit(flow::Space {
                width,
                height,
                body,
            });
            let scene = &fit.scene;
            let scale = fit.height / scene.height;
            assert!(fit.height <= height + 0.01 && scale * scene.width <= width + 0.01);
            if width == 360. {
                assert!(
                    (flow::BODY * scale - body).abs() < 0.2,
                    "{src}: body text at fit"
                );
            }
            for target in Target::all(scene) {
                assert_eq!(target.describe(scene), target.describe(&source));
                let Some(label) = target.label(scene) else {
                    continue;
                };
                let em = if matches!(target, Target::Node(_)) {
                    flow::BODY
                } else {
                    flow::CAPTION
                };
                let lines = flow::lines(&label.text, fit.wrap);
                let (mut rows, mut cells) = (0, 0);
                for line in lines {
                    rows += 1;
                    cells = cells.max(line.len());
                }
                let w = cells as f32 * em * 0.6 / label.width;
                let h = rows as f32 * em * flow::LINE / label.height;
                let occupancy = match label.shape {
                    Shape::Circle => {
                        assert_eq!(label.width, label.height);
                        w.hypot(h)
                    }
                    Shape::Diamond => w + h,
                    _ => w.max(h),
                };
                assert!(occupancy <= 1.001, "{target:?}: {label:?} clipped");
            }
            for edge in &scene.edges {
                let points = &edge.points;
                for (id, p) in [(edge.from, points[0]), (edge.to, *points.last().unwrap())] {
                    let node = &scene.nodes[id];
                    let x = (p.x - node.center.x).abs() / (node.width * 0.5);
                    let y = (p.y - node.center.y).abs() / (node.height * 0.5);
                    assert!((x.max(y) - 1.).abs() < 0.001, "{node:?} missed port {p:?}");
                    if matches!(node.shape, Shape::Circle | Shape::Diamond) {
                        assert!(x.min(y) < 0.001);
                    }
                }
                assert!(
                    points
                        .windows(2)
                        .all(|s| (s[0].x == s[1].x) ^ (s[0].y == s[1].y))
                );
                if let Some(label) = &edge.label {
                    let p = label.center;
                    assert!(points.windows(2).any(|s| {
                        let (a, b) = (s[0], s[1]);
                        p.x == p.x.clamp(a.x.min(b.x), a.x.max(b.x))
                            && p.y == p.y.clamp(a.y.min(b.y), a.y.max(b.y))
                    }));
                }
            }
        }
    }
}

#[gpui::test]
fn rejection_replacement_and_eviction_do_not_leave_stale_images(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(Theme::light_neutral()));
    let (view, cx) = cx.add_window_view(|_, _| Chat {
        src: "~~~mermaid\ngraph LR; A-->B\n~~~".into(),
        live: false,
    });
    draw(cx);
    assert!(cx.debug_bounds("mermaid-figure-0").is_some());
    for source in [
        "sequenceDiagram",
        "graph TB; X-->",
        "classDiagram",
        "pie",
        "gantt",
    ] {
        view.update(cx, |chat, cx| {
            chat.src = format!("~~~mermaid\n{source}\n~~~\n\n~~~rust\nfn main() {{}}\n~~~");
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("mermaid-figure-0").is_none());
        assert!(cx.debug_bounds("markdown-code-0").is_some());
        assert!(cx.debug_bounds("markdown-code-1").is_some());
    }
    cx.update(|_, cx| {
        let entries = &cx.global::<Cache>().entries;
        assert_eq!(entries.len(), RECENT);
        assert!(
            entries
                .iter()
                .all(|(_, layout)| layout.read(cx).0.is_none())
        );
    });
}

#[gpui::test]
fn large_chat_flowchart_stays_interactive_after_reflow(cx: &mut TestAppContext) {
    let _settings = crate::system::settings_fixture(1., true, false);
    cx.update(|cx| cx.set_global(Theme::pure_black()));
    let source = include_str!("../../../crates/form-mermaid/tests/fixtures/chat.mmd");
    let (_, cx) = cx.add_window_view(|_, _| Chat {
        src: format!("```mermaid\n{source}```"),
        live: false,
    });
    // In a very short reader several plain-link buttons can overlap the
    // same point. Check the wire under the pointer and the Pinch caption.
    for (height, selector, expected) in [
        (220., "mermaid-0-edge-5", "Parse graph → Calculate layout"),
        (175., "mermaid-0-edge-9", "Pinch"),
        (
            175.,
            "mermaid-0-edge-13",
            "Copy label → Explore the diagram",
        ),
    ] {
        cx.simulate_resize(size(px(390.), px(height)));
        draw(cx);
        tap(cx, selector);
        assert_copy(cx, expected);
        tap(cx, selector);
    }
    for height in [844., 300.] {
        cx.simulate_resize(size(px(390.), px(height)));
        draw(cx);
        let plot = cx.debug_bounds("mermaid-figure-0").expect("native plot");
        assert!(cx.debug_bounds("markdown-code-0").is_none());
        assert!(cx.debug_bounds("mermaid-0-zoom").unwrap().bottom() <= px(height));
        let last = cx.debug_bounds("mermaid-0-node-13").unwrap();
        let rail = cx.debug_bounds("mermaid-0-edge-16").unwrap();
        // Hit the actual return rail away from its button.
        let wire = point(
            rail.center().x,
            cx.debug_bounds("mermaid-0-node-4").unwrap().center().y,
        );
        cx.simulate_click(wire, Modifiers::default());
        draw(cx);
        assert_copy(cx, "Continue chatting → You ask Jcode a question");
        tap(cx, "mermaid-0-edge-9");
        assert_copy(cx, "Pinch");
        tap(cx, "mermaid-0-node-13");
        assert_copy(cx, "Continue chatting");
        tap(cx, "mermaid-0-zoom");
        let enlarged = cx.debug_bounds("mermaid-0-node-13").unwrap();
        assert!(enlarged.size.width > last.size.width && plot.contains(&enlarged.center()));
        assert_eq!(cx.debug_bounds("mermaid-figure-0"), Some(plot));
        tap(cx, "mermaid-0-zoom");
        assert_eq!(cx.debug_bounds("mermaid-0-node-13"), Some(last));
        tap(cx, "mermaid-0-node-13");
        assert!(cx.debug_bounds("mermaid-0-copy").is_none());
    }
}
