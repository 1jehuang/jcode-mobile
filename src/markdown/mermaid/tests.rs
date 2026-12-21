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
