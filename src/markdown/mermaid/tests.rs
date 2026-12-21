use super::*;
use crate::markdown::{Source, StreamFade, render, render_streaming};
use gpui::{Context, Modifiers, Render, TestAppContext, VisualTestContext, px};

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
    let request = Request {
        source: "graph LR; A-->B".into(),
        dark: true,
    };
    let fence = format!("~~~mermaid\n{}\n~~~", request.source);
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
    let bitmap = |i| -> &'static str {
        Box::leak(format!("inline-bitmap-{}", request.occurrence(i)).into_boxed_str())
    };
    let (a, b) = (bitmap(0), bitmap(1));
    cx.simulate_click(first.center(), Modifiers::default());
    draw(cx);
    assert_eq!(
        cx.debug_bounds(a).unwrap().size.width,
        first.size.width * 2.
    );
    assert_eq!(cx.debug_bounds(b), Some(second));
    assert_eq!(cx.debug_bounds("mermaid-figure-0"), Some(first));
    cx.simulate_click(first.center(), Modifiers::default());
    draw(cx);
    assert_eq!(cx.debug_bounds(a), Some(first));

    // Finalizing a streamed message must not rerender or lose its figure.
    view.update(cx, |chat, cx| {
        chat.live = false;
        cx.notify();
    });
    draw(cx);
    assert_eq!(cx.debug_bounds(a), Some(first));
    cx.update(|_, cx| assert_eq!(cx.global::<Cache>().entries.len(), 1));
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
                .all(|(_, picture)| picture.read(cx).0.is_none())
        );
    });
}
