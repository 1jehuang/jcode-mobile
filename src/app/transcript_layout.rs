//! Measured-height windowing for the existing variable-height transcript.
//!
//! Keep the native ScrollHandle and exact full-document geometry. Native
//! layout measures all variable-height rows. Measured rows and fixed-height
//! tool runs use equal-height spacers outside the visible content.
use crate::session_scene::glass::{BOARD_UNDERPAINT, UNDERPAINT};
use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Window, px,
};
#[cfg(test)]
use jcode_mobile_core::ToolStatus;
use jcode_mobile_core::{Role, TranscriptEntry};
use std::{
    cell::RefCell,
    collections::HashMap,
    hash::{Hash, Hasher},
    rc::Rc,
};

const MAX_ROWS: usize = 4096;
const MAX_SHARED_ROWS: usize = 4096;
const OVERSCAN: f32 = 400.;

/// `height_after` is a lower bound because unmeasured suffix rows count zero.
/// The full window height safely bounds the transcript even during a resize.
pub(super) fn before_tail(height_after: Pixels, viewport: Pixels) -> bool {
    viewport > px(0.) && height_after > viewport + px(OVERSCAN)
}

/// A prepended or edited row has unknown height until prepaint. Later rows
/// still have a lower bound on their top: add known heights and all gaps.
/// This lets us skip the measured suffix below the reader without guessing
/// the new rows' heights or re-shaping the whole previously loaded history.
struct Reader {
    top: Pixels,
    exact: bool,
    before: Pixels,
    after: Pixels,
}

impl Reader {
    fn new(top: Pixels, min_height: Pixels, scroll: Pixels, viewport: Pixels) -> Self {
        // Native scrolling clamps against the *new* content in prepaint. If
        // an expanded result shrank, the prior offset may be far too high.
        let min_max = (min_height - viewport).max(px(0.));
        Self {
            top,
            exact: true,
            before: scroll.min(min_max) - px(OVERSCAN.max(BOARD_UNDERPAINT)),
            after: scroll + viewport + px(OVERSCAN),
        }
    }

    // On a history prepend StreamMotion moves the reader by the change in
    // native height, preserving distance from the document bottom. Walk in
    // reverse from bottom padding. Account for both native clamping before
    // the move and the clamp after it, even during a viewport resize.
    fn prepending(
        previous_height: Pixels,
        min_height: Pixels,
        scroll: Pixels,
        viewport: Pixels,
        has_footer: bool,
    ) -> Self {
        let min_max = (min_height - viewport).max(px(0.));
        let near = (previous_height - scroll).min(min_height);
        let far = (previous_height - scroll.min(min_max)).max(viewport);
        Self {
            top: px(12.),
            exact: !has_footer,
            before: near - viewport - px(OVERSCAN),
            after: far + px(OVERSCAN.max(BOARD_UNDERPAINT)),
        }
    }

    fn skip(&mut self, height: Option<Pixels>) -> bool {
        let skip = height.is_some_and(|height| {
            (self.exact && self.top + height < self.before) || self.top > self.after
        });
        self.top += height.unwrap_or(px(0.)) + px(14.);
        self.exact &= height.is_some();
        skip
    }
}

/// Inline rows, coalesced anchors and their swipe previews all advance the
/// same counter. An unknown prefix stays unknown, even on the first row.
pub(super) fn numbered_entries(
    session: &jcode_mobile_core::SessionState,
) -> impl Iterator<Item = (&TranscriptEntry, Option<usize>)> {
    let mut number = session.hidden_user_prompts;
    let mut queued = 0;
    session.transcript.iter().map(move |entry| {
        // Pending positions are local to this tab and do not advance the
        // delivered counter, even when the first loaded turn is unknown.
        if entry.is_queued {
            // An unconfirmed delivery or an editable failure isn't in the
            // queue. Neither should displace the next real Q1.
            if session.interrupt_unconfirmed(entry.id) {
                return (entry, None);
            }
            queued += 1;
            return (entry, Some(queued));
        }
        if crate::transcript_notice::is_prompt(entry) {
            number = number.and_then(|n| n.checked_add(1));
        }
        (entry, number)
    })
}

pub(super) struct Geometry {
    pub key: Key,
    pub prompt: Option<usize>,
    pub height: Option<Pixels>,
    pub skip: bool,
}

impl super::MobileApp {
    pub(super) fn window_rows(
        &self,
        rows: &mut [Geometry],
        top: Pixels,
        viewport: Pixels,
        parked: Option<&super::ParkedTab>,
    ) {
        #[cfg(test)]
        if self.disable_transcript_windowing {
            return;
        }
        if viewport <= px(0.) {
            return;
        }
        let (follow, handle) = parked.map_or((self.follow, &self.transcript_scroll), |p| {
            (p.follow, &p.scroll)
        });
        if follow {
            // Include the largest possible paint-only follow displacement.
            let extent = viewport + (viewport * 0.6).max(px(240.));
            let mut after = px(0.);
            for row in rows.iter_mut().rev() {
                row.skip = row.height.is_some() && before_tail(after, extent);
                after += row.height.unwrap_or(px(0.)) + px(14.);
            }
            return;
        }
        if parked.is_none()
            && let Some((entry, old_top)) = self.stream_motion.prepend_anchor()
            && let Some(index) = rows.iter().position(|row| row.key.entry == entry)
        {
            // The anchor moves with the reader, not the end of the document.
            // Count only known heights on each side, including a full screen
            // above it in case a shorter suffix clamps us to the new bottom.
            let inside = -handle.offset().y - old_top;
            let (before, after) = rows.split_at_mut(index);
            let mut distance = px(0.);
            for row in before.iter_mut().rev() {
                row.skip =
                    row.height.is_some() && before_tail(distance, viewport + (-inside).max(px(0.)));
                distance += row.height.unwrap_or(px(0.)) + px(14.);
            }
            distance = px(0.);
            for row in after {
                row.skip =
                    row.height.is_some() && before_tail(distance, viewport + inside.max(px(0.)));
                distance += row.height.unwrap_or(px(0.)) + px(14.);
            }
            return;
        }
        // Count the bottom padding but no gap after the final message.
        let min_height = rows.iter().fold(top + px(12.) - px(14.), |sum, row| {
            sum + row.height.unwrap_or(px(0.)) + px(14.)
        });
        let scroll = (-handle.offset().y).max(px(0.));
        if parked.is_none() && self.stream_motion.prepending() {
            let Some(previous) = self.transcript_scroll.bounds_for_item(0) else {
                return;
            };
            let has_footer = self.activity().is_some()
                || !self.session.notices.is_empty()
                || self.session.error_banner.is_some();
            let mut reader = Reader::prepending(
                previous.size.height,
                min_height,
                scroll,
                viewport,
                has_footer,
            );
            for row in rows.iter_mut().rev() {
                row.skip = reader.skip(row.height);
            }
        } else {
            let mut reader = Reader::new(top, min_height, scroll, viewport);
            for row in rows {
                row.skip = reader.skip(row.height);
            }
        }
    }
}

/// A tool is a single truncated line. Give the header and the
/// virtual run the very same Dynamic Type metric, including at fractional sizes.
pub(super) fn tool_header_height() -> Pixels {
    crate::system::fs(19.5)
}

pub(super) const TOOL_GAP: f32 = 6.;

fn collapsed_height(count: usize) -> Pixels {
    debug_assert!(count > 0);
    (tool_header_height() + px(TOOL_GAP)) * count as f32 - px(TOOL_GAP)
}

impl super::MobileApp {
    /// A successful preview uses measured geometry. All other commands
    /// retain the one-line height and long-run virtualization.
    pub(super) fn tool_rows(
        &self,
        key: Key,
        calls: &[jcode_mobile_core::ToolCall],
        theme: &crate::theme::Theme,
    ) -> Vec<AnyElement> {
        use gpui::prelude::*;
        // Interactive previews are measured cards, not one-line commands.
        // Keep ordinary runs virtualized on either side of a preview.
        if super::inline_html::available()
            && calls
                .iter()
                .any(|call| call.name == jcode_mobile_core::inline_html::NAME)
        {
            let mut elements = Vec::new();
            let mut start = 0;
            for (index, call) in calls.iter().enumerate() {
                let Some(doc) = call.inline_document() else {
                    continue;
                };
                elements.extend(self.tool_headers(&calls[start..index], theme));
                elements.push(
                    super::inline_html::Card {
                        tab: key.tab,
                        entry: key.entry,
                        host: self.html.clone(),
                        call: call.id.clone(),
                        doc,
                        theme: *theme,
                    }
                    .into_any_element(),
                );
                start = index + 1;
            }
            elements.extend(self.tool_headers(&calls[start..], theme));
            return elements;
        }
        self.tool_headers(calls, theme)
    }

    fn tool_headers(
        &self,
        calls: &[jcode_mobile_core::ToolCall],
        theme: &crate::theme::Theme,
    ) -> Vec<AnyElement> {
        use gpui::prelude::*;
        const MIN_RUN: usize = 16;
        let headers: Vec<_> = calls
            .iter()
            .map(|call| self.tool_line(call, theme))
            .collect();
        #[cfg(test)]
        if self.disable_transcript_windowing {
            return headers;
        }
        if headers.len() < MIN_RUN {
            return headers;
        }
        let step = tool_header_height() + px(TOOL_GAP);
        let height = collapsed_height(headers.len());
        vec![
            gpui::canvas(
                move |bounds, window, cx| {
                    let clip = window.content_mask().bounds;
                    // Only materialize the extra tool lines that could paint
                    // under the board or editor, never their hitboxes.
                    let top = (clip.top() - px(BOARD_UNDERPAINT)).max(px(0.));
                    let start = ((top - bounds.top()) / step).floor() as usize;
                    let bottom = clip.bottom() + px(UNDERPAINT);
                    let end = (((bottom - bounds.top()) / step).ceil() as usize).min(headers.len());
                    if start >= end {
                        return None;
                    }
                    let mut visible = gpui::div()
                        .w(bounds.size.width)
                        .flex()
                        .flex_col()
                        .gap(px(TOOL_GAP))
                        .children(headers.into_iter().skip(start).take(end - start))
                        .into_any_element();
                    visible.layout_as_root(
                        gpui::size(
                            gpui::AvailableSpace::Definite(bounds.size.width),
                            gpui::AvailableSpace::MaxContent,
                        ),
                        window,
                        cx,
                    );
                    visible.prepaint_at(
                        bounds.origin + gpui::point(px(0.), step * start as f32),
                        window,
                        cx,
                    );
                    Some(visible)
                },
                |_, visible, window, cx| {
                    if let Some(mut visible) = visible {
                        visible.paint(window, cx);
                    }
                },
            )
            .w_full()
            .h(height)
            .flex_none()
            .into_any_element(),
        ]
    }
}

/// Collapse contiguous hidden rows into one layout node. Preserve the internal
/// row gaps here, while the parent flex gap supplies gaps between runs.
#[derive(Default)]
pub(super) struct Rows {
    elements: Vec<gpui::AnyElement>,
    hidden: Option<Pixels>,
    pub prompts: Vec<PromptAnchor>,
    #[cfg(test)]
    pub uncoalesced: bool,
}

pub(super) struct PromptAnchor {
    pub entry: usize,
    pub number: Option<usize>,
    pub child: usize,
    pub inset: Pixels,
}

impl Rows {
    /// Record immediately after push/hide, before inserting any completion report.
    /// A spacer is entirely outside the viewport, so only its last prompt can
    /// be pinned. Keep the inset for jumping back without rendering the run.
    pub fn note_prompt(
        &mut self,
        index: usize,
        session: &jcode_mobile_core::SessionState,
        number: Option<usize>,
        height: Option<Pixels>,
    ) {
        let entry = &session.transcript[index];
        // An empty row must not evict the previous anchor from a coalesced
        // run. Photo-only prompts still have a caption and a real tap target.
        if !crate::transcript_notice::is_prompt(entry)
            || !jcode_mobile_core::session::user_prompt_text(&entry.text).is_some_and(|text| {
                !text.trim().is_empty() || !session.images_for(entry.id).is_empty()
            })
        {
            return;
        }
        let (child, inset) = match self.hidden.zip(height) {
            Some((run, height)) => (self.elements.len(), run - height),
            None => (self.elements.len() - 1, px(0.)),
        };
        if self.prompts.last().is_some_and(|p| p.child == child) {
            self.prompts.pop();
        }
        self.prompts.push(PromptAnchor {
            entry: index,
            number,
            child,
            inset,
        });
    }

    pub fn hide(&mut self, height: Pixels) {
        #[cfg(test)]
        if self.uncoalesced {
            self.hidden = Some(height);
            self.flush();
            return;
        }
        self.hidden = Some(self.hidden.map_or(height, |sum| sum + px(14.) + height));
    }

    fn flush(&mut self) {
        use gpui::prelude::*;
        if let Some(height) = self.hidden.take() {
            self.elements
                .push(gpui::div().h(height).flex_none().into_any_element());
        }
    }

    pub fn push(&mut self, element: gpui::AnyElement) {
        self.flush();
        self.elements.push(element);
    }

    pub fn finish(mut self) -> Vec<gpui::AnyElement> {
        self.flush();
        self.elements
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Key {
    tab: u64,
    entry: u64,
    fingerprint: u64,
    width: u32,
    scale: u32,
    density: u32,
    shareable: bool,
    pub(super) photo_caption: bool,
    /// Nonzero only for rows made exclusively of single-line tools.
    collapsed: usize,
}

impl Key {
    /// Native text measurement is snapped at the window's device scale.
    pub(super) fn with_window_scale(mut self, scale: f32) -> Self {
        self.density = scale.to_bits();
        self
    }

    /// Generated pictures usually arrive on a tool row. The next assistant
    /// sentence is a separate selectable message, but belongs visually to that
    /// picture. Never fold an analysis of an uploaded file or a read-tool result.
    pub(super) fn with_media(mut self, session: &jcode_mobile_core::SessionState, index: usize) -> Self {
        let entry = &session.transcript[index];
        if entry.is_queued && let Some(reason) = session.rejection(entry.id) {
            // A pending follow-up can acquire the Edit row without a change
            // to its text, attachment IDs, or position in the queue.
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            self.fingerprint.hash(&mut hash);
            reason.hash(&mut hash);
            self.fingerprint = hash.finish();
            self.shareable = false;
        }
        let images = session.images_for(entry.id);
        if !images.is_empty() {
            return self.with_images(images);
        }
        if index > 0 && entry.role == Role::Assistant && !entry.is_streaming
            && entry.tool_calls.is_empty() && entry.reasoning.is_empty()
        {
            let previous = &session.transcript[index - 1];
            if previous.role == Role::Assistant && previous.text.trim().is_empty()
                && !session.images_for(previous.id).is_empty()
                && previous.tool_calls.last().is_none_or(|tool| {
                    matches!(tool.name.as_str(), "image" | "image_gen" | "image_generation" | "generate_image")
                })
                && crate::markdown::follows_photo(&entry.text)
            {
                self.photo_caption = true;
                self.shareable = false;
            }
        }
        self
    }

    /// Leave four points of the ordinary fourteen-point gap above a caption.
    /// Account for the exact same adjustment when replacing a row with a spacer.
    pub(super) fn top_margin(self) -> Pixels {
        if self.photo_caption { px(4. - 14.) } else { px(0.) }
    }

    pub(super) fn with_images(mut self, images: &[jcode_mobile_core::SessionImage]) -> Self {
        if images.is_empty() {
            return self;
        }
        // Image loading and dimensions are not determined by prose content.
        self.shareable = false;
        self.collapsed = 0;
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        self.fingerprint.hash(&mut hash);
        for image in images {
            image.id.hash(&mut hash);
        }
        self.fingerprint = hash.finish();
        self
    }
}

pub(super) fn key(
    tab: u64,
    entry: &TranscriptEntry,
    prompt: usize,
    expanded: &std::collections::HashSet<String>,
    width: f32,
) -> Key {
    key_visible(
        tab,
        entry,
        prompt,
        expanded,
        width,
        &entry.text,
        &entry.reasoning,
    )
}

pub(super) fn key_visible(
    tab: u64,
    entry: &TranscriptEntry,
    prompt: usize,
    expanded: &std::collections::HashSet<String>,
    width: f32,
    text: &str,
    reasoning: &str,
) -> Key {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hash);
    reasoning.hash(&mut hash);
    std::mem::discriminant(&entry.role).hash(&mut hash);
    if entry.role == Role::User {
        // The separate badge grows at digit boundaries. Queued text has a
        // three-line cap which disappears on delivery.
        entry.is_queued.hash(&mut hash);
        super::pinned_prompt::badge_width(prompt, entry.is_queued)
            .to_bits()
            .hash(&mut hash);
    }
    if crate::transcript_notice::for_entry(entry).is_some_and(|notice| !notice.swarm) {
        expanded
            .contains(&crate::transcript_notice::expansion_key(entry.id))
            .hash(&mut hash);
    }
    let mut collapsed = 0;
    if entry.role == Role::Assistant {
        // Header text, glyphs and inputs cannot change the single-line height.
        // Visible rows still use the current call, never a cached element.
        entry.tool_calls.len().hash(&mut hash);
        let mut has_preview = false;
        for tool in &entry.tool_calls {
            if tool.name == jcode_mobile_core::inline_html::NAME {
                // Status alone cannot distinguish a rejected or truncated input.
                let ready = super::inline_html::available() && tool.inline_document().is_some();
                ready.hash(&mut hash);
                if ready {
                    tool.id.hash(&mut hash);
                    tool.input.hash(&mut hash);
                }
                has_preview |= ready;
            }
        }
        if !has_preview && text.is_empty() && reasoning.is_empty() {
            collapsed = entry.tool_calls.len();
        }
    }
    Key {
        tab,
        entry: entry.id,
        fingerprint: hash.finish(),
        width: width.to_bits(),
        scale: crate::system::text_scale().to_bits(),
        density: 1f32.to_bits(),
        collapsed,
        photo_caption: false,
        // Limit cross-identity reuse to settled prose. Other row types can
        // depend on identity-specific expansion or asynchronous resources.
        shareable: matches!(entry.role, Role::User | Role::Assistant)
            && entry.tool_calls.is_empty()
            && entry.reasoning.is_empty()
            && !entry.is_streaming,
    }
}

type Measurements = HashMap<(u64, u64), (Key, Pixels)>;

/// Content-derived geometry only, with no row/account identifiers or raw text.
/// The fingerprint includes rendered text, role, and pending status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct GeometryKey {
    fingerprint: u64,
    width: u32,
    scale: u32,
    density: u32,
}

impl Key {
    fn geometry(self) -> Option<GeometryKey> {
        self.shareable.then_some(GeometryKey {
            fingerprint: self.fingerprint,
            width: self.width,
            scale: self.scale,
            density: self.density,
        })
    }
}

#[derive(Clone, Default)]
pub(super) struct Heights(
    Rc<RefCell<Measurements>>,
    Rc<RefCell<HashMap<GeometryKey, Pixels>>>,
);

impl Heights {
    /// An asynchronous size change can invalidate a non-shareable row even
    /// when its tool input and the transcript width are unchanged.
    pub(super) fn invalidate(&self, tab: u64, entry: u64) {
        self.0.borrow_mut().remove(&(tab, entry));
    }

    pub fn get(&self, key: Key) -> Option<Pixels> {
        self.0
            .borrow()
            .get(&(key.tab, key.entry))
            .filter(|(stored, _)| *stored == key)
            .map(|(_, height)| *height)
            .or_else(|| (key.collapsed != 0).then(|| collapsed_height(key.collapsed)))
            .or_else(|| {
                key.geometry()
                    .and_then(|geometry| self.1.borrow().get(&geometry).copied())
            })
    }

    pub fn record(&self, key: Key, height: Pixels) {
        if !f32::from(height).is_finite() || height < px(0.) {
            return;
        }
        let mut rows = self.0.borrow_mut();
        if rows.len() >= MAX_ROWS && !rows.contains_key(&(key.tab, key.entry)) {
            rows.clear();
        }
        rows.insert((key.tab, key.entry), (key, height));
        if let Some(geometry) = key.geometry() {
            let mut shared = self.1.borrow_mut();
            if shared.len() >= MAX_SHARED_ROWS && !shared.contains_key(&geometry) {
                // Bounded retention, just like the primary row cache. Eviction
                // only causes a fresh native measurement, never an estimate.
                shared.clear();
            }
            shared.insert(geometry, height);
        }
    }
}

/// Observe the row's native geometry without adding a measurement canvas to
/// its layout tree. The child keeps its original layout node and constraints.
pub(super) fn measured_row(child: AnyElement, key: Key, heights: Heights) -> MeasuredRow {
    MeasuredRow {
        child,
        key,
        heights,
        reader: None,
    }
}

pub(super) struct MeasuredRow {
    child: AnyElement,
    key: Key,
    heights: Heights,
    reader: Option<super::stream_motion::StreamMotion>,
}

impl MeasuredRow {
    pub(super) fn track_reader(
        mut self,
        motion: Option<&super::stream_motion::StreamMotion>,
    ) -> Self {
        self.reader = motion.cloned();
        self
    }
}

impl IntoElement for MeasuredRow {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for MeasuredRow {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let layout = self.child.request_layout(window, cx);
        if let Some(motion) = &self.reader {
            motion.reader_layout(self.key.entry, layout);
        }
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(motion) = &self.reader {
            motion.observe_reader(self.key.entry, bounds);
        }
        self.heights.record(self.key, bounds.size.height + self.key.top_margin());
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
#[path = "cold_layout_tests.rs"]
mod cold_layout_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_runs_collapse_and_preserve_internal_gaps() {
        use gpui::prelude::*;
        let mut rows = Rows::default();
        rows.hide(px(20.));
        rows.hide(px(30.));
        assert_eq!(rows.hidden, Some(px(64.)));
        rows.push(gpui::div().into_any_element());
        rows.hide(px(40.));
        rows.hide(px(50.));
        assert_eq!(rows.hidden, Some(px(104.)));
        assert_eq!(rows.finish().len(), 3);
        assert!(Rows::default().finish().is_empty());
    }

    fn entry() -> TranscriptEntry {
        TranscriptEntry {
            id: 1,
            role: Role::Assistant,
            text: "hello".into(),
            reasoning: String::new(),
            tool_calls: vec![],
            is_streaming: false,
            is_queued: false,
        }
    }

    #[test]
    fn pending_raw_text_preserves_measurements_until_visible_prefix_changes() {
        let heights = Heights::default();
        let mut entry = entry();
        entry.is_streaming = true;
        entry.text = "Visible paragraph.\n\nPending".into();
        let expanded = Default::default();
        let visible = "Visible paragraph.\n\n";
        let original = key_visible(1, &entry, 0, &expanded, 362., visible, "");
        heights.record(original, px(123.));
        entry.text.push_str(" more arriving tokens");
        assert_eq!(
            heights.get(key_visible(1, &entry, 0, &expanded, 362., visible, "")),
            Some(px(123.))
        );
        assert_eq!(
            heights.get(key_visible(1, &entry, 0, &expanded, 362., &entry.text, "")),
            None,
            "idle release must invalidate cached geometry even with no new raw event"
        );
        assert_eq!(
            heights.get(key_visible(
                1,
                &entry,
                0,
                &expanded,
                362.,
                "Changed paragraph.\n\n",
                ""
            )),
            None,
            "same-length visible replacements must invalidate measurements"
        );
    }

    #[test]
    fn measurements_invalidate_on_edits_resize_scale_but_reuse_identical_prose_across_tabs() {
        let heights = Heights::default();
        let mut entry = entry();
        let expanded = Default::default();
        let original = key(1, &entry, 0, &expanded, 362.);
        heights.record(original, px(123.));
        assert_eq!(heights.get(original), Some(px(123.)));
        entry.text = "world".into();
        assert_eq!(heights.get(key(1, &entry, 0, &expanded, 362.)), None);
        entry.text = "hello".into();
        assert_eq!(
            heights.get(key(2, &entry, 0, &expanded, 362.)),
            Some(px(123.))
        );
        assert_eq!(heights.get(key(1, &entry, 0, &expanded, 363.)), None);
        let mut scaled = original;
        scaled.scale = 1.3f32.to_bits();
        assert_eq!(heights.get(scaled), None);
    }

    #[test]
    fn prompt_height_keys_follow_the_number_pill_width_and_queue_clamp() {
        let mut row = entry();
        let expanded = Default::default();
        let geometry = |e: &TranscriptEntry, n| key(1, e, n, &expanded, 292.).geometry();
        assert_eq!(geometry(&row, 0), geometry(&row, 100));
        row.role = Role::User;
        assert_ne!(geometry(&row, 0), geometry(&row, 1));
        assert_eq!(geometry(&row, 1), geometry(&row, 9));
        assert_ne!(geometry(&row, 9), geometry(&row, 10));
        assert_ne!(geometry(&row, 99), geometry(&row, 100));
        assert_ne!(geometry(&row, 999), geometry(&row, 1000));
        assert_eq!(geometry(&row, 1000), geometry(&row, 9999));
        let delivered = geometry(&row, 100);
        row.is_queued = true;
        assert_ne!(geometry(&row, 1), delivered);
        assert_ne!(geometry(&row, 1), geometry(&row, 10));
        assert_ne!(geometry(&row, 99), geometry(&row, 100)); // Q99 to Q100
    }

    #[test]
    fn unknown_geometry_and_overscan_never_hide_visible_rows() {
        assert!(!before_tail(px(1000.), px(600.)));
        assert!(before_tail(px(1001.), px(600.)));
        assert!(!before_tail(px(1001.), px(0.)));
        let reader = |top| Reader::new(px(top), px(3000.), px(1000.), px(600.));
        let mut unknown = reader(0.);
        assert!(!unknown.skip(None));
        assert!(!unknown.skip(Some(px(50.))));
        assert!(!reader(900.).skip(Some(px(200.))));
        assert!(!reader(600.).skip(Some(px(10.))));
        assert!(!reader(550.).skip(Some(px(10.))), "under expanded board");
        assert!(reader(0.).skip(Some(px(50.))));
        assert!(reader(2200.).skip(Some(px(50.))));
    }

    #[test]
    fn reader_skips_only_provably_offscreen_rows_after_unknown_edits_or_shrink() {
        let actual = [px(1500.), px(48.), px(680.), px(0.), px(2500.), px(125.)];
        for unknown in 0..1 << actual.len() {
            let known: Vec<_> = actual
                .iter()
                .enumerate()
                .map(|(i, &h)| (unknown & (1 << i) == 0).then_some(h))
                .collect();
            let min_height = known
                .iter()
                .fold(px(10.), |sum, h| sum + h.unwrap_or(px(0.)) + px(14.));
            let end = actual.iter().fold(px(10.), |sum, h| sum + *h + px(14.));
            for viewport in [px(300.), px(844.)] {
                for requested in [px(0.), px(900.), px(3000.), px(100_000.)] {
                    let scroll = requested.min((end - viewport).max(px(0.)));
                    let mut reader = Reader::new(px(12.), min_height, requested, viewport);
                    let mut top = px(12.);
                    for (&height, &known) in actual.iter().zip(&known) {
                        if reader.skip(known) {
                            assert!(known.is_some());
                            assert!(
                                top + height < scroll - px(OVERSCAN)
                                    || top > scroll + viewport + px(OVERSCAN)
                            );
                        }
                        top += height + px(14.);
                    }
                    for old_height in [px(500.), px(2400.), px(6100.), px(9000.)] {
                        let mut reader =
                            Reader::prepending(old_height, min_height, requested, viewport, false);
                        let anchored = (scroll + end - old_height).clamp(px(0.), end - viewport);
                        let mut bottom = end - px(12.);
                        for (&height, &known) in actual.iter().zip(&known).rev() {
                            if reader.skip(known) {
                                assert!(known.is_some());
                                assert!(
                                    bottom < anchored - px(OVERSCAN)
                                        || bottom - height > anchored + viewport + px(OVERSCAN)
                                );
                            }
                            bottom -= height + px(14.);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn tools_invalidate_only_when_displayed_geometry_changes() {
        let heights = Heights::default();
        let mut entry = entry();
        entry.tool_calls.push(jcode_mobile_core::ToolCall {
            id: "tool".into(),
            name: "read".into(),
            preview_intent: None,
            input: r#"{"path":"fixture.rs"}"#.into(),
            output: "short result".into(),
            status: ToolStatus::Running,
        });
        let mut expanded = std::collections::HashSet::new();
        let original = key(0, &entry, 0, &expanded, 362.);
        heights.record(original, px(123.));
        entry.tool_calls[0].output = "large hidden output".repeat(1000);
        entry.tool_calls[0]
            .input
            .push_str(&"more streamed input".repeat(5000));
        entry.tool_calls[0].name = "renamed".into();
        assert_eq!(
            heights.get(key(0, &entry, 0, &expanded, 362.)),
            Some(px(123.)),
            "a changed headline still has the same fixed height"
        );
        // An unrelated notice toggle, result arrival, and failure text cannot
        // change command geometry or dislodge a reader's scroll position.
        expanded.insert("notice:1".into());
        entry.tool_calls[0].output.clear();
        entry.tool_calls[0].status = ToolStatus::Failed("failure message".repeat(5000));
        assert_eq!(key(0, &entry, 0, &expanded, 362.), original);
        entry.tool_calls.push(entry.tool_calls[0].clone());
        assert_ne!(key(0, &entry, 0, &expanded, 362.), original);
    }

    #[test]
    fn shared_geometry_is_bounded_and_never_records_invalid_measurements() {
        let heights = Heights::default();
        let mut entry = entry();
        let expanded = Default::default();
        let oldest = key(1, &entry, 1, &expanded, 362.);
        heights.record(oldest, px(20.));
        for index in 0..MAX_SHARED_ROWS {
            entry.text = format!("distinct measured prose {index}");
            heights.record(key(1, &entry, 1, &expanded, 362.), px(30.));
            assert!(heights.1.borrow().len() <= MAX_SHARED_ROWS);
        }
        assert_eq!(
            heights.1.borrow().len(),
            1,
            "full cache is evicted before insertion"
        );
        assert_eq!(
            heights.get(oldest),
            None,
            "eviction requires fresh measurement"
        );
        let latest = key(2, &entry, 1, &expanded, 362.);
        assert_eq!(heights.get(latest), Some(px(30.)));
        heights.record(latest, px(f32::NAN));
        heights.record(latest, px(f32::INFINITY));
        heights.record(latest, px(-1.));
        assert_eq!(heights.get(latest), Some(px(30.)));
        entry.text = "never measured".into();
        let unknown = key(3, &entry, 1, &expanded, 362.);
        heights.record(unknown, px(f32::NAN));
        assert_eq!(heights.get(unknown), None);
        assert_eq!(heights.1.borrow().len(), 1);
    }

    #[test]
    fn activity_disclosure_invalidates_height_and_never_shares_identity_state() {
        let heights = Heights::default();
        let mut entry = entry();
        entry.role = Role::System;
        entry.text = "DM from fox: Details\n\nMany more details".into();
        let mut expanded = std::collections::HashSet::new();
        let swarm = key(0, &entry, 0, &expanded, 292.);
        expanded.insert(crate::transcript_notice::expansion_key(entry.id));
        assert_eq!(swarm, key(0, &entry, 0, &expanded, 292.));
        expanded.clear();
        entry.text = "File activity: src/lib.rs\n\nMany more details".into();
        let collapsed = key(0, &entry, 0, &expanded, 292.);
        heights.record(collapsed, px(24.));
        expanded.insert(crate::transcript_notice::expansion_key(entry.id));
        let open = key(0, &entry, 0, &expanded, 292.);
        assert_ne!(collapsed, open);
        assert_eq!(
            heights.get(open),
            None,
            "expanded activity requires fresh measurement"
        );
        heights.record(open, px(200.));
        entry.id += 1;
        assert_eq!(
            heights.get(key(0, &entry, 0, &expanded, 292.)),
            None,
            "identical notices must not reuse another row's disclosure geometry"
        );
        entry.id -= 1;
        assert_eq!(
            heights.get(collapsed),
            None,
            "collapsing after expansion requires fresh measurement"
        );
    }

    #[test]
    fn measurement_storage_is_bounded_and_rejects_invalid_sizes() {
        let heights = Heights::default();
        let mut entry = entry();
        for id in 0..MAX_ROWS as u64 + 5 {
            entry.id = id;
            heights.record(key(0, &entry, 0, &Default::default(), 362.), px(20.));
            assert!(heights.0.borrow().len() <= MAX_ROWS);
        }
        let key = key(0, &entry, 0, &Default::default(), 362.);
        heights.record(key, px(f32::NAN));
        heights.record(key, px(-1.));
        assert_eq!(heights.get(key), Some(px(20.)));
    }
}
