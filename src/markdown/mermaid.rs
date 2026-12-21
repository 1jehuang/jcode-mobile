//! A Mermaid fence remains ordinary, scrollable source until a complete
//! diagram is ready. Never run Form during transcript measurement or paint.
mod flow;
mod paint;
#[cfg(test)]
mod tests;
mod view;

use super::literal_code;
use crate::theme::Theme;
use form_mermaid::{Edge, Label, Point as GridPoint, Scene};
use gpui::{App, Entity, Global, RenderOnce, SharedString, Window, canvas, div, prelude::*};
use std::{
    collections::VecDeque,
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

#[derive(IntoElement)]
pub(super) struct Diagram {
    pub language: SharedString,
    pub source: SharedString,
    pub theme: Theme,
    pub index: usize,
    pub tail: std::rc::Rc<std::cell::Cell<gpui::Pixels>>,
}

// Only the immutable geometry is shared. Theme and interaction state belong
// to each mounted occurrence, even if the cache evicts its layout.
const RECENT: usize = 4;
#[derive(Default)]
struct Cache {
    entries: VecDeque<(SharedString, Entity<Layout>)>,
    worker: Arc<futures::lock::Mutex<()>>,
}
impl Global for Cache {}

struct Layout(Option<flow::Graph>);

impl Cache {
    fn lookup(&mut self, request: &SharedString) -> Option<Entity<Layout>> {
        let index = self.entries.iter().position(|(key, _)| key == request)?;
        let entry = self.entries.remove(index)?;
        let layout = entry.1.clone();
        self.entries.push_front(entry);
        Some(layout)
    }

    fn request(request: SharedString, cx: &mut App) -> Entity<Layout> {
        let cache = cx.default_global::<Self>();
        if let Some(layout) = cache.lookup(&request) {
            return layout;
        }
        let worker = cache.worker.clone();
        let source = request.clone();
        let layout = cx.new(|cx| {
            cx.spawn(async move |this, cx| {
                // Only one evaluator arena at a time.
                // A scrolled-away, evicted request can be skipped altogether.
                let _permit = worker.lock().await;
                if this.upgrade().is_none() {
                    return;
                }
                let scene = cx
                    .background_spawn(
                        async move { form_mermaid::layout(&source).map(flow::Graph::new) },
                    )
                    .await;
                let _ = this.update(cx, |layout: &mut Layout, cx| {
                    layout.0 = scene;
                    cx.notify();
                });
            })
            .detach();
            Layout(None)
        });
        let cache = cx.default_global::<Self>();
        cache.entries.push_front((request, layout.clone()));
        cache.entries.truncate(RECENT);
        layout
    }
}

#[derive(Default)]
struct Mounted {
    binding: Option<(Entity<Layout>, gpui::Subscription)>,
    space: Option<flow::Space>,
    fit: Option<flow::Fit>,
}

impl Mounted {
    fn bind(&mut self, layout: Entity<Layout>, cx: &mut gpui::Context<Self>) {
        let watch = cx.observe(&layout, |mounted, _, cx| mounted.reflow(cx));
        self.binding = Some((layout, watch));
        self.reflow(cx);
    }

    fn reflow(&mut self, cx: &mut gpui::Context<Self>) {
        if let Some((layout, _)) = &self.binding
            && let Some(graph) = &layout.read(cx).0
            && let Some(space) = self.space
        {
            self.fit = Some(graph.fit(space));
            cx.notify();
        }
    }
}

impl RenderOnce for Diagram {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            language,
            source,
            theme,
            index,
            tail,
        } = self;
        let mut key = DefaultHasher::new();
        (index, &source).hash(&mut key);
        let id = key.finish();
        let slot = window.use_keyed_state(("markdown-mermaid", id), cx, |_, cx| {
            let mut mounted = Mounted::default();
            if let Some(layout) = cx.default_global::<Cache>().lookup(&source) {
                mounted.bind(layout, cx);
            }
            mounted
        });
        let body = match slot.read(cx).fit.clone() {
            Some(fit) => view::figure(fit, id, index, theme, window, cx),
            None => literal_code(&language, &source, &theme, index),
        };
        // A cold chat can measure thousands of rows. Start work only from
        // the first visible paint, and never on an unfinished streamed fence.
        div().w_full().min_w_0().relative().child(body).child(
            canvas(
                |bounds, window, _| {
                    // This sibling is OUTSIDE the plot's clip. In prepaint
                    // the mask is the scroll reader, excluding the composer
                    // and keyboard, before glass underpaint expands it. Do
                    // not use the shrinking visible fraction of this row.
                    let reader = window.content_mask().bounds;
                    (!bounds.is_empty() && bounds.intersects(&reader)).then_some(reader.size.height)
                },
                move |bounds, reader, _, cx| {
                    let Some(reader) = reader else { return };
                    // By paint the Markdown column has measured the following
                    // paragraph too. Only dimensions, never scroll offsets,
                    // participate in this occurrence's fit.
                    let space = view::space(bounds.size.width, reader, tail.get());
                    let mounted = slot.read(cx);
                    let cold = mounted.binding.is_none();
                    if !cold && mounted.space == Some(space) {
                        return;
                    }
                    let request = cold.then(|| Cache::request(source, cx));
                    slot.update(cx, |mounted, cx| {
                        mounted.space = Some(space);
                        if let Some(layout) = request {
                            mounted.bind(layout, cx);
                        } else {
                            mounted.reflow(cx);
                        }
                    });
                },
            )
            .absolute()
            .inset_0(),
        )
    }
}

// Use Form IDs rather than text as identity. Equal node names, parallel links
// and loops each need a distinct accessible control and selection.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Target {
    Node(usize),
    Edge(usize),
}

impl Target {
    fn all(scene: &Scene) -> impl Iterator<Item = Self> {
        (0..scene.edges.len())
            .map(Self::Edge)
            .chain((0..scene.nodes.len()).map(Self::Node))
    }

    fn touches(self, edge: &Edge, id: usize) -> bool {
        match self {
            Self::Node(i) => edge.from == i || edge.to == i,
            Self::Edge(i) => id == i,
        }
    }

    fn label(self, scene: &Scene) -> Option<&Label> {
        match self {
            Self::Node(i) => Some(&scene.nodes[i]),
            Self::Edge(i) => scene.edges[i].label.as_ref(),
        }
    }

    fn describe(self, scene: &Scene) -> String {
        match self {
            Self::Node(i) => scene.nodes[i].text.clone(),
            Self::Edge(i) => {
                let edge = &scene.edges[i];
                let link = match (edge.start_arrow, edge.end_arrow) {
                    (true, true) => "↔",
                    (true, false) => "←",
                    (false, true) => "→",
                    (false, false) => "─",
                };
                let path = format!(
                    "{} {link} {}",
                    scene.nodes[edge.from].text, scene.nodes[edge.to].text
                );
                match &edge.label {
                    Some(label) => format!("{}: {path}", label.text),
                    None => path,
                }
            }
        }
    }

    // Copy just the original label, including punctuation and spaces, not
    // its inspector caption. A plain link has only its endpoints to copy.
    fn text(self, scene: &Scene) -> String {
        self.label(scene)
            .map(|l| l.text.clone())
            .unwrap_or_else(|| self.describe(scene))
    }

    // Give unlabeled routes a semantic button on the longest straight run.
    // Pointer input can also reach the rest of the route via edge_at.
    fn anchor(self, scene: &Scene) -> GridPoint {
        if let Some(label) = self.label(scene) {
            return label.center;
        }
        let Self::Edge(i) = self else { unreachable!() };
        let length = |p: &[GridPoint]| (p[1].x - p[0].x).abs() + (p[1].y - p[0].y).abs();
        let span = scene.edges[i]
            .points
            .windows(2)
            .max_by(|a, b| length(a).total_cmp(&length(b)))
            .expect("Form route has two endpoints");
        GridPoint {
            x: (span[0].x + span[1].x) / 2.,
            y: (span[0].y + span[1].y) / 2.,
        }
    }
}
