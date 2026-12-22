//! Touch text editor. Document ranges are UTF-8 byte offsets, platform ranges
//! are UTF-16, and user-facing cursor steps are extended grapheme clusters.

#[cfg(any(target_os = "android", test))]
mod android;
#[cfg(any(target_os = "ios", test))]
mod ios;
mod layout;

use crate::ink_border::InkBorder;
use crate::theme::Theme;
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, LayoutId,
    MouseButton, MouseDownEvent, Pixels, Point, SharedString, Style, UTF16Selection, Window,
    actions, div, fill, point, prelude::*, px, relative, size,
};
use layout::{Face, Hit, Layout, Shaping};
use std::{ops::Range, rc::Rc};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

/// Clamp to the document (or the IME's replacement string). UIKit can supply
/// reversed ranges and offsets inside a surrogate pair. Round those up.
fn from_utf16(text: &str, r: &Range<usize>) -> Range<usize> {
    let offset = |units: usize| {
        let mut n = 0;
        for (i, ch) in text.char_indices() {
            if n >= units {
                return i;
            }
            n += ch.len_utf16();
        }
        text.len()
    };
    let start = offset(r.start.min(r.end));
    let end = if r.start == r.end {
        start
    } else {
        offset(r.start.max(r.end))
    };
    start..end
}

pub(crate) const COMPOSER_EDIT_ITEMS: [(&str, &str); 2] = [
    ("composer-paste", "Paste"),
    ("composer-select-all", "Select All"),
];

actions!(
    text_input,
    [
        Backspace, Delete, Left, Right, SelectAll, Home, End, Paste, Copy, Cut, Submit
    ]
);

pub fn bind_keys(cx: &mut App) {
    use gpui::KeyBinding;
    let ctx = Some("TextInput");
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, ctx),
        KeyBinding::new("delete", Delete, ctx),
        KeyBinding::new("left", Left, ctx),
        KeyBinding::new("right", Right, ctx),
        KeyBinding::new("home", Home, ctx),
        KeyBinding::new("end", End, ctx),
        KeyBinding::new("enter", Submit, ctx),
        KeyBinding::new("secondary-a", SelectAll, ctx),
        KeyBinding::new("secondary-v", Paste, ctx),
        KeyBinding::new("secondary-c", Copy, ctx),
        KeyBinding::new("secondary-x", Cut, ctx),
    ]);
}

pub enum TextInputEvent {
    Submit,
    Changed,
    PastedImage(jcode_mobile_core::SessionImage),
}

/// Persistent composer state, independent of focus, layout and IME composition.
/// A default draft represents an empty composer with its caret and scroll reset.
#[derive(Clone, Default)]
pub struct InputDraft {
    content: SharedString,
    selected_range: Range<usize>,
    reversed: bool,
    upstream: bool,
    scroll_y: Pixels,
}

impl InputDraft {
    /// A replacement draft with the caret after the inserted text.
    pub(crate) fn from_text(text: impl Into<SharedString>) -> Self {
        let content = text.into();
        let end = content.len();
        Self {
            content,
            selected_range: end..end,
            ..Default::default()
        }
    }
}

pub struct TextInput {
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    selected_range: Range<usize>,
    marked_range: Option<Range<usize>>,
    /// The same offset can be either edge of a soft wrap. Remember which
    /// edge the user touched, including UIKit's point -> offset -> selection.
    upstream: bool,
    reversed: bool,
    pending_hit: Option<Hit>,
    last_layout: Option<Rc<Layout>>,
    last_face: Option<Face>,
    #[cfg(target_os = "ios")]
    selection_display: ios::SelectionDisplay,
    scroll_x: Pixels,
    last_bounds: Option<Bounds<Pixels>>,
    /// Top-left of the text, after scrolling a tall draft.
    last_origin: Point<Pixels>,
    scroll_y: Pixels,
    /// Wrap onto up to this many lines, then scroll. 1 = single line.
    pub max_lines: usize,
    pub(crate) visible_lines: Option<usize>,
    pub secure: bool,
    /// Selection-only viewer. Never edits content or requests the keyboard.
    pub read_only: bool,
    /// Composer-only edit policy. Other inputs retain their platform defaults.
    pub composer_menu: bool,
    /// Only the live chat editor can invite a voice pull.
    pub(crate) voice_hint: Option<crate::voice_visual::PullHint>,
    edit_menu_open: bool,
    selection_anchor: Option<usize>,
    /// No own chrome: the parent draws the outline (desktop composer).
    pub bare: bool,
    /// Soft keyboard behavior (autocorrect, caps, return key).
    pub config: gpui::TextInputConfiguration,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: "".into(),
            placeholder: placeholder.into(),
            selected_range: 0..0,
            marked_range: None,
            upstream: false,
            reversed: false,
            pending_hit: None,
            last_layout: None,
            last_face: None,
            #[cfg(target_os = "ios")]
            selection_display: Default::default(),
            scroll_x: px(0.),
            last_bounds: None,
            last_origin: Point::default(),
            scroll_y: px(0.),
            max_lines: 1,
            visible_lines: None,
            secure: false,
            read_only: false,
            composer_menu: false,
            voice_hint: None,
            edit_menu_open: false,
            selection_anchor: None,
            bare: false,
            config: gpui::TextInputConfiguration::default(),
        }
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    pub fn set_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.restore_draft(InputDraft::from_text(text), cx);
    }

    /// Save text, selection/caret and vertical scroll without transient IME state.
    pub fn save_draft(&self) -> InputDraft {
        InputDraft {
            content: self.content.clone(),
            selected_range: self.selected_range.clone(),
            reversed: self.reversed,
            upstream: self.upstream,
            scroll_y: self.scroll_y,
        }
    }

    /// Restore a saved draft into this editor, retaining its focus and configuration.
    pub fn restore_draft(&mut self, draft: InputDraft, cx: &mut Context<Self>) {
        self.content = draft.content;
        // Clamp defensively to UTF-8 boundaries before any layout or slicing.
        let boundary = |offset: usize| {
            let mut offset = offset.min(self.content.len());
            while !self.content.is_char_boundary(offset) {
                offset -= 1;
            }
            offset
        };
        let start = boundary(draft.selected_range.start);
        let end = boundary(draft.selected_range.end);
        self.set_selection(
            start.min(end)..start.max(end),
            draft.reversed,
            draft.upstream,
        );
        self.scroll_x = px(0.);
        self.scroll_y = if self.content.is_empty() {
            px(0.)
        } else {
            draft.scroll_y.max(px(0.))
        };
        self.marked_range = None;
        self.selection_anchor = None;
        self.edit_menu_open = false;
        self.last_layout = None;
        self.last_bounds = None;
        self.last_origin = Point::default();
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn set_accessible_value(
        &mut self,
        data: Option<&gpui::accesskit::ActionData>,
        cx: &mut Context<Self>,
    ) {
        // Recheck mutable state at dispatch time, not just when the action was
        // advertised. A stale accessibility request must not edit a viewer.
        if self.read_only {
            return;
        }
        if let Some(gpui::accesskit::ActionData::Value(value)) = data {
            // Use the ordinary full-draft replacement path: reset composition,
            // clamp the caret, emit Changed, and never synthesize Submit.
            self.set_text(value.as_ref().to_owned(), cx);
        }
    }

    pub fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.finish_composition(cx);
        self.selection_anchor = None;
        self.set_selection(0..self.content.len(), false, false);
        self.edit_menu_open = false;
        cx.notify();
    }

    pub fn selected_text(&self) -> &str {
        &self.content[self.selected_range.clone()]
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window)
    }

    /// Simulated soft keyboard (desktop preview): same paths UIKit drives.
    pub fn sim_insert(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_text_in_range(None, text, window, cx);
    }
    pub fn sim_backspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.backspace(&Backspace, window, cx);
    }
    pub fn sim_submit(&mut self, cx: &mut Context<Self>) {
        if !self.read_only {
            self.finish_composition(cx);
            cx.emit(TextInputEvent::Submit);
        }
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        let to = if self.selected_range.is_empty() {
            self.previous_boundary(self.selected_range.start)
        } else {
            self.selected_range.start
        };
        self.move_to(to, cx);
    }
    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let to = if self.selected_range.is_empty() {
            self.next_boundary(self.selected_range.end)
        } else {
            self.selected_range.end
        };
        self.move_to(to, cx);
    }
    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }
    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), cx);
    }
    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.select_all_text(cx);
    }
    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_selection(true, cx);
    }
    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_selection(false, cx);
    }

    fn delete_selection(&mut self, backward: bool, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        // A delete key acts on the highlight, not the last IME replacement
        // range. With a caret, remove one whole cluster even if a platform
        // placed the caret partway through a combining sequence.
        let mut range = self.selected_range.clone();
        if range.is_empty() {
            if backward && range.start > 0 {
                range.start = self.previous_boundary(range.start);
                range.end = self.next_boundary(range.start);
            } else if !backward && range.end < self.content.len() {
                range.end = self.next_boundary(range.end);
                range.start = self.previous_boundary(range.end);
            }
        }
        if !range.is_empty() {
            self.commit(range, "", cx);
        }
    }
    fn submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
        self.sim_submit(cx);
    }
    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        self.paste_clipboard(cx);
    }

    pub(crate) fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        self.edit_menu_open = false;
        if self.read_only {
            return;
        }
        let content = if self.composer_menu {
            crate::composer_clipboard::read(cx)
        } else {
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .map(crate::composer_clipboard::Content::Text)
        };
        match content {
            Some(crate::composer_clipboard::Content::Image(image)) => {
                cx.emit(TextInputEvent::PastedImage(image));
            }
            Some(crate::composer_clipboard::Content::Text(text)) => {
                // Code drafts retain semantic newlines. Single-line fields
                // still flatten paste, including CRLF and old-Mac CR.
                let text = if self.max_lines > 1 {
                    text
                } else {
                    text.replace("\r\n", "\n").replace(['\r', '\n'], " ")
                };
                if !text.is_empty() {
                    self.commit(self.selected_range.clone(), &text, cx);
                }
            }
            None => {}
        }
        cx.notify();
    }
    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() && !self.secure {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }
    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || self.secure || self.selected_range.is_empty() {
            return;
        }
        self.copy(&Copy, window, cx);
        self.commit(self.selected_range.clone(), "", cx);
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        // GPUI synthesizes mouse down on touch *release*. UITextInteraction
        // may already have selected a word or dragged a handle by then. Do
        // not collapse UIKit's selection with a second hit test.
        let native_selection =
            cfg!(target_os = "ios") && self.is_focused(window) && !self.read_only;
        window.focus(&self.focus_handle, cx);
        if !self.read_only {
            window.request_virtual_keyboard();
        }
        if native_selection {
            return;
        }
        self.refresh_layout(None, window, cx);
        let hit = self.hit_for_position(e.position);
        self.move_to(hit.byte, cx);
        self.upstream = hit.upstream;
        if e.click_count >= 2 && !cfg!(target_os = "ios") {
            self.select_word(hit);
            self.edit_menu_open = self.composer_menu && !self.read_only;
        } else {
            self.selection_anchor = Some(hit.byte);
        }
    }

    fn select_word(&mut self, hit: Hit) {
        // Use the character under the finger, not the nearest caret. The
        // right half of the last letter still belongs to the word.
        if let Some(byte) = hit.character
            && let Some((start, word)) = self
                .content
                .split_word_bound_indices()
                .find(|(start, word)| byte < start + word.len())
            && !word.trim().is_empty()
        {
            let range = if self.secure {
                0..self.content.len()
            } else {
                start..start + word.len()
            };
            self.set_selection(range, false, false);
        }
    }

    fn replacement_range(&self, range_utf16: Option<Range<usize>>) -> Range<usize> {
        range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone())
    }

    /// Both committed and marked edits invalidate all offsets into the old
    /// string, including a press that hasn't received its release yet.
    fn splice(&mut self, range: Range<usize>, text: &str) -> Range<usize> {
        let mut content = String::with_capacity(self.content.len() - range.len() + text.len());
        content.push_str(&self.content[..range.start]);
        content.push_str(text);
        content.push_str(&self.content[range.end..]);
        self.content = content.into();
        let end = range.start + text.len();
        self.set_selection(end..end, false, false);
        self.selection_anchor = None;
        self.marked_range = None;
        self.edit_menu_open = false;
        self.last_layout = None;
        range.start..end
    }

    fn commit(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        self.splice(range, text);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn finish_composition(&mut self, cx: &mut Context<Self>) {
        if self.marked_range.take().is_some() {
            self.last_layout = None;
            // Some keyboards confirm a word with unmarkText alone.
            cx.emit(TextInputEvent::Changed);
        }
    }

    fn render_edit_menu(&self, theme: &Theme, cx: &Context<Self>) -> gpui::AnyElement {
        div()
            .id("composer-edit-menu")
            .debug_selector(|| "composer-edit-menu".into())
            .role(gpui::Role::Menu)
            .aria_label("Composer edit menu")
            .flex()
            .gap(px(12.))
            .pb(px(8.))
            // Keep the caret and keyboard when interacting with the toolbar.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(COMPOSER_EDIT_ITEMS.into_iter().map(|(id, title)| {
                div()
                    .id(id)
                    .debug_selector(move || id.into())
                    .role(gpui::Role::MenuItem)
                    .aria_label(title)
                    .cursor_pointer()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(theme.field)
                    .child(title)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if id == "composer-paste" {
                            this.paste_clipboard(cx);
                        } else {
                            this.select_all_text(cx);
                        }
                    }))
            }))
            .into_any_element()
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.finish_composition(cx);
        self.selection_anchor = None;
        self.edit_menu_open = false;
        self.set_selection(offset..offset, false, false);
        cx.notify()
    }

    fn set_selection(&mut self, range: Range<usize>, reversed: bool, upstream: bool) {
        self.reversed = !range.is_empty() && reversed;
        self.upstream = if range.is_empty() {
            upstream
        } else {
            !reversed
        };
        self.selected_range = range;
        self.pending_hit = None;
    }

    fn head(&self) -> usize {
        if self.reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn layout(&self, width: Pixels, face: Face, window: &Window, cx: &App) -> Rc<Layout> {
        if let Some(layout) = &self.last_layout
            && layout.matches(self, width, &face)
        {
            return layout.clone();
        }
        Rc::new(Shaping::new(self, face, Theme::get(cx).text_muted).layout(width, window))
    }

    /// UIKit may ask for the new insertion point inside the very callback
    /// that changed the text, before the next frame. Never index new bytes
    /// into old glyphs. Use the painted font and the handler's field bounds.
    fn refresh_layout(&mut self, bounds: Option<Bounds<Pixels>>, window: &Window, cx: &App) {
        let Some(bounds) = bounds
            .filter(|b| b.size.width > px(0.) && b.size.height > px(0.))
            .or(self.last_bounds)
        else {
            return;
        };
        let face = self
            .last_face
            .clone()
            .unwrap_or_else(|| Face::capture(window));
        let layout = self.layout(bounds.size.width, face, window, cx);
        self.last_origin = bounds.origin - layout.scroll(bounds, self);
        self.last_bounds = Some(bounds);
        self.last_layout = Some(layout);
    }

    fn hit_for_position(&self, position: Point<Pixels>) -> Hit {
        let (Some(bounds), Some(layout)) = (self.last_bounds, &self.last_layout) else {
            return Hit {
                byte: self.content.len(),
                ..Default::default()
            };
        };
        // Top and bottom padding belong to the nearest *visible* row, not
        // to an invisible line above/below a vertically scrolled draft.
        let y = position.y.min(bounds.bottom() - px(0.5)).max(bounds.top());
        layout.hit(point(position.x, y) - self.last_origin)
    }

    fn hit_bounds(&self, bounds: Bounds<Pixels>) -> Bounds<Pixels> {
        let padding = if self.bare {
            point(px(0.), px(10.))
        } else {
            point(px(16.), px(11.))
        };
        Bounds::from_corners(bounds.origin - padding, bounds.bottom_right() + padding)
    }

    #[cfg(test)]
    fn last_line_height(&self) -> Option<Pixels> {
        self.last_layout
            .as_ref()
            .map(|layout| layout.face.line_height)
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        self.content[..offset].encode_utf16().count()
    }
    fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        let start = self.offset_to_utf16(r.start);
        start..start + self.content[r.clone()].encode_utf16().count()
    }
    fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        from_utf16(&self.content, r)
    }
    fn previous_boundary(&self, offset: usize) -> usize {
        GraphemeCursor::new(offset, self.content.len(), true)
            .prev_boundary(&self.content, 0)
            .expect("entire document supplied")
            .unwrap_or(0)
    }
    fn next_boundary(&self, offset: usize) -> usize {
        GraphemeCursor::new(offset, self.content.len(), true)
            .next_boundary(&self.content, 0)
            .expect("entire document supplied")
            .unwrap_or(self.content.len())
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn text_input_configuration(
        &mut self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> gpui::TextInputConfiguration {
        self.config.clone()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.finish_composition(cx);
        cx.notify();
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // UIKit caret moves: taps, spacebar trackpad, selection handles.
        let range = self.range_from_utf16(&range_utf16);
        if self
            .marked_range
            .as_ref()
            .is_some_and(|m| range.start < m.start || range.end > m.end)
        {
            self.finish_composition(cx);
        }
        self.selection_anchor = None;
        let upstream = self
            .pending_hit
            .filter(|hit| hit.byte == range.start)
            .map_or(self.upstream && range == self.selected_range, |hit| {
                hit.upstream
            });
        // UIKit usually supplies a sorted range. Follow the moving handle,
        // including when the same range arrives twice during a drag.
        let reversed = range_utf16.start > range_utf16.end
            || (range.end == self.selected_range.end
                && (range.start != self.selected_range.start || self.reversed));
        self.set_selection(range, reversed, upstream);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        #[cfg(target_os = "android")]
        if new_text.is_empty()
            && let Some(request) = range_utf16
        {
            let range = android::deletion_range(
                &self.content,
                self.selected_range.clone(),
                self.marked_range.clone(),
                request,
            );
            self.commit(range, "", cx);
            return;
        }
        let range = self.replacement_range(range_utf16);
        self.commit(range, new_text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let range = self.replacement_range(range_utf16);
        let inserted = self.splice(range, new_text);
        if !inserted.is_empty() {
            if let Some(relative) = new_selected_range_utf16 {
                // Selection is relative to the marked string, not the document.
                let r = from_utf16(new_text, &relative);
                self.set_selection(
                    inserted.start + r.start..inserted.start + r.end,
                    relative.start > relative.end,
                    false,
                );
            }
            self.marked_range = Some(inserted);
        } else {
            cx.emit(TextInputEvent::Changed);
        }
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.refresh_layout(Some(bounds), window, cx);
        let range = self.range_from_utf16(&range_utf16);
        let upstream = self.upstream && range.start == self.head();
        Some(self.last_layout.as_ref()?.first_rect(
            range,
            upstream,
            self.last_origin,
            self.last_bounds?,
        ))
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        self.pending_hit = None;
        self.refresh_layout(None, window, cx);
        self.hit_bounds(self.last_bounds?).localize(&p)?;
        let hit = self.hit_for_position(p);
        self.pending_hit = Some(hit);
        Some(self.offset_to_utf16(hit.byte))
    }
}

const LINE_HEIGHT: f32 = 20.;

struct TextElement {
    input: Entity<TextInput>,
    trailing_hint_width: Option<Pixels>,
}

struct PrepaintState {
    layout: Rc<Layout>,
    cursor: Option<Bounds<Pixels>>,
    selection: Vec<Bounds<Pixels>>,
    origin: Point<Pixels>,
    scroll: Point<Pixels>,
}

impl IntoElement for TextElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let lh = crate::system::fs(LINE_HEIGHT);
        let input = self.input.read(cx);
        if input.max_lines <= 1 || self.trailing_hint_width.is_some() {
            style.size.height = lh.into();
            return (window.request_layout(style, [], cx), ());
        }
        // Height follows the wrapped draft, capped at max_lines.
        let max_lines = input
            .visible_lines
            .unwrap_or(input.max_lines)
            .min(input.max_lines)
            .max(1);
        let shaping = Shaping::new(input, Face::capture(window), Theme::get(cx).text_muted);
        let id = window.request_measured_layout(style, move |known, avail, window, _| {
            let width = known.width.or(match avail.width {
                gpui::AvailableSpace::Definite(w) => Some(w),
                _ => None,
            });
            let lines = shaping.measure(width, window);
            size(
                width.unwrap_or_default(),
                lh * lines.clamp(1, max_lines) as f32,
            )
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> PrepaintState {
        let input = self.input.read(cx);
        let layout = input.layout(bounds.size.width, Face::capture(window), window, cx);
        let scroll = layout.scroll(bounds, input);
        let origin = bounds.origin - scroll;
        let cursor = input
            .selected_range
            .is_empty()
            .then(|| layout.caret(input.head(), input.upstream, origin, bounds));
        let selection = layout.selection(&input.selected_range, origin, bounds);
        PrepaintState {
            layout,
            cursor,
            selection,
            origin,
            scroll,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if !cfg!(target_os = "ios") && self.input.read(cx).composer_menu {
            let input = self.input.clone();
            let press_bounds = input.read(cx).hit_bounds(bounds);
            window.on_mouse_event(move |event: &gpui::LongPressEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Bubble
                    && event.phase == gpui::TouchPhase::Started
                    && press_bounds.contains(&event.start_position)
                {
                    input.update(cx, |input, cx| {
                        input.refresh_layout(None, window, cx);
                        let hit = input.hit_for_position(event.start_position);
                        if !hit
                            .character
                            .is_some_and(|i| input.selected_range.contains(&i))
                        {
                            input.move_to(hit.byte, cx);
                            input.upstream = hit.upstream;
                            input.select_word(hit);
                        }
                        input.edit_menu_open = true;
                        input.selection_anchor = None;
                        window.focus(&input.focus_handle, cx);
                        cx.notify();
                    });
                    window.prevent_default();
                    cx.stop_propagation();
                }
            });
        }
        let focus = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        let theme = Theme::get(cx);
        let origin = prepaint.origin;
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            for &rect in &prepaint.selection {
                window.paint_quad(fill(rect, theme.selection));
            }
            prepaint
                .layout
                .paint(origin, bounds, self.trailing_hint_width, window, cx);
            // UITextInteraction owns the iOS caret and handles. Drawing a
            // second GPUI cursor produces two out-of-sync insertion points.
            if !cfg!(target_os = "ios")
                && !self.input.read(cx).read_only
                && focus.is_focused(window)
                && let Some(cursor) = prepaint.cursor
            {
                window.paint_quad(fill(cursor, theme.accent));
            }
        });
        self.input.update(cx, |input, _cx| {
            input.last_face = Some(prepaint.layout.face.clone());
            input.last_layout = Some(prepaint.layout.clone());
            input.last_bounds = Some(bounds);
            input.last_origin = origin;
            input.scroll_y = prepaint.scroll.y;
            input.scroll_x = prepaint.scroll.x;
            #[cfg(target_os = "ios")]
            input.selection_display.after_paint(
                focus.is_focused(window) && !input.read_only,
                bounds,
                prepaint,
                window,
                _cx,
            );
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let focused = self.focus_handle.is_focused(window);
        if focused || self.composer_menu {
            crate::composer_clipboard::configure_native_menu(
                focused && self.composer_menu && !self.read_only,
            );
        }
        let menu_open = self.edit_menu_open && focused && self.composer_menu && !self.read_only;
        let voice_hint = self
            .voice_hint
            .filter(|_| self.content.is_empty() && !menu_open);
        let input = cx.entity().downgrade();
        div()
            .id(("text-input", cx.entity_id()))
            .role(if self.secure {
                gpui::Role::PasswordInput
            } else {
                gpui::Role::TextInput
            })
            .aria_label(self.placeholder.clone())
            .aria_placeholder(self.placeholder.clone())
            .when(voice_hint.is_some(), |field| {
                field.aria_description("Pull up to talk. Release to send.")
            })
            // Never give secret text (or its length) to an accessibility node.
            .when(!self.secure, |field| field.aria_value(self.content.clone()))
            .when(!self.read_only, |field| {
                field.on_a11y_action(gpui::AccessibleAction::SetValue, move |data, _, cx| {
                    let _ = input.update(cx, |input, cx| input.set_accessible_value(data, cx));
                })
            })
            .key_context("TextInput")
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::submit))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if !cfg!(target_os = "ios")
                    && event.pressed_button == Some(MouseButton::Left)
                    && let Some(anchor) = this.selection_anchor
                {
                    let hit = this.hit_for_position(event.position);
                    let end = hit.byte;
                    this.set_selection(
                        anchor.min(end)..anchor.max(end),
                        end < anchor,
                        hit.upstream,
                    );
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.selection_anchor = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.selection_anchor = None),
            )
            .w_full()
            .flex()
            .flex_col()
            .when(!self.bare, |d| {
                d.px(px(16.))
                    .py(px(11.))
                    .rounded(px(22.))
                    .bg(theme.field)
                    // Transparent border keeps the pre-ink geometry.
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .ink_border(
                        22.,
                        if focused {
                            theme.border_focus
                        } else {
                            theme.input_border
                        },
                    )
            })
            .py(px(if self.bare { 10. } else { 11. }))
            .text_size(crate::system::fs(14.))
            .line_height(crate::system::fs(LINE_HEIGHT))
            .text_color(theme.text)
            .overflow_hidden()
            .when(menu_open, |d| d.child(self.render_edit_menu(&theme, cx)))
            .when_some(voice_hint, |d, hint| {
                d.relative().child(hint.render(&theme))
            })
            .child(TextElement {
                input: cx.entity(),
                trailing_hint_width: voice_hint.map(|hint| hint.width),
            })
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Replays the exact call sequences the iOS bridge (gpui_ios window.rs and
/// text_input.rs) makes for soft-keyboard events, against the real widget.
#[cfg(test)]
mod ios_keyboard_tests {
    use super::*;
    use gpui::{
        KeyDownEvent, Keystroke, Modifiers, PlatformInput, TestAppContext, VisualTestContext,
    };

    struct Host {
        input: Entity<TextInput>,
    }
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.input.clone())
        }
    }

    fn setup(cx: &mut TestAppContext) -> (Entity<TextInput>, &mut VisualTestContext) {
        cx.update(|cx| {
            bind_keys(cx);
            cx.set_global(crate::theme::Theme::pure_black());
        });
        let (host, cx) = cx.add_window_view(|_, cx| Host {
            input: cx.new(|cx| TextInput::new("", cx)),
        });
        let input = host.read_with(cx, |h, _| h.input.clone());
        cx.update(|window, cx| window.focus(&input.focus_handle(cx), cx));
        cx.run_until_parked();
        INPUT.with(|i| *i.borrow_mut() = Some(input.clone()));
        (input, cx)
    }

    /// gpui_ios `key()`: printable keys prefer text input, others don't.
    fn key(cx: &mut VisualTestContext, key: &str, key_char: Option<&str>) -> bool {
        let ev = PlatformInput::KeyDown(KeyDownEvent {
            keystroke: Keystroke {
                modifiers: Modifiers::default(),
                key: key.into(),
                key_char: key_char.map(Into::into),
            },
            is_held: false,
            prefer_character_input: key_char.is_some(),
        });
        let r = cx.update(|window, cx| window.dispatch_event(ev, cx));
        cx.run_until_parked();
        !r.propagate
    }

    /// The bridge's `with_handler`: ElementInputHandler forwards straight to
    /// the focused entity's EntityInputHandler.
    fn with_handler<R>(
        cx: &mut VisualTestContext,
        f: impl FnOnce(&mut TextInput, &mut Window, &mut Context<TextInput>) -> R,
    ) -> R {
        let input = INPUT.with(|i| i.borrow().clone()).unwrap();
        let r = cx.update(|window, cx| input.update(cx, |t, cx| f(t, window, cx)));
        cx.run_until_parked();
        r
    }

    thread_local! {
        static INPUT: std::cell::RefCell<Option<Entity<TextInput>>> = const { std::cell::RefCell::new(None) };
    }

    /// gpui_ios `insert()` (insertText:).
    fn insert_text(cx: &mut VisualTestContext, text: &str) {
        if text == "\n" {
            key(cx, "enter", None);
            return;
        }
        if text.chars().count() == 1 {
            let k = text.to_lowercase();
            let k = if k == " " { "space".to_string() } else { k };
            if key(cx, &k, Some(text)) {
                return;
            }
        }
        with_handler(cx, |t, w, cx| t.replace_text_in_range(None, text, w, cx));
    }

    /// gpui_ios `delete_backward()` (deleteBackward).
    fn delete_backward(cx: &mut VisualTestContext) {
        key(cx, "backspace", None);
    }

    fn text(input: &Entity<TextInput>, cx: &mut VisualTestContext) -> String {
        input.read_with(cx, |t, _| t.content.to_string())
    }

    // Deliberately no widget offset helpers: build a scalar boundary table
    // independently, including the platform's round-up for half a surrogate.
    fn model_range(text: &str, range: Range<usize>) -> Range<usize> {
        let boundaries: Vec<_> = std::iter::once((0, 0))
            .chain(text.char_indices().map(|(byte, ch)| {
                (
                    text[..byte].encode_utf16().count() + ch.len_utf16(),
                    byte + ch.len_utf8(),
                )
            }))
            .collect();
        let offset = |unit| {
            boundaries
                .iter()
                .find(|(u, _)| *u >= unit)
                .map_or(text.len(), |(_, b)| *b)
        };
        let a = offset(range.start);
        let b = offset(range.end);
        a.min(b)..a.max(b)
    }

    fn rendered_accessibility(
        input: &Entity<TextInput>,
        cx: &mut VisualTestContext,
    ) -> (ElementId, gpui::accesskit::Node) {
        cx.update(|window, cx| {
            input.update(cx, |input, cx| {
                let field = input.render(window, cx).into_element();
                let id = field
                    .id()
                    .expect("text inputs need stable accessibility IDs");
                let mut node = gpui::accesskit::Node::new(field.a11y_role().unwrap());
                field.write_a11y_info(&mut node);
                (id, node)
            })
        })
    }

    #[gpui::test]
    fn accessibility_render_exposes_real_text_and_stable_entity_id(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        input.update(cx, |input, cx| {
            input.placeholder = "Message".into();
            input.set_text("日本😀\nsecond line", cx);
        });
        let (id, node) = rendered_accessibility(&input, cx);
        assert_eq!(node.role(), gpui::Role::TextInput);
        assert_eq!(node.label(), Some("Message"));
        assert_eq!(node.placeholder(), Some("Message"));
        assert_eq!(node.value(), Some("日本😀\nsecond line"));
        assert!(node.supports_action(gpui::AccessibleAction::Focus));
        assert!(node.supports_action(gpui::AccessibleAction::SetValue));
        input.update(cx, |input, cx| input.set_text("replacement", cx));
        let (next_id, node) = rendered_accessibility(&input, cx);
        assert_eq!(id, next_id);
        assert_eq!(node.value(), Some("replacement"));
        let other = cx.new(|cx| TextInput::new("Message", cx));
        assert_ne!(id, rendered_accessibility(&other, cx).0);
    }

    #[gpui::test]
    fn voice_hint_describes_the_empty_field_without_changing_its_value(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        input.update(cx, |field, cx| {
            field.placeholder = "Message…".into();
            field.voice_hint = Some(crate::voice_visual::PullHint::fit(270.));
            cx.notify();
        });
        let (id, node) = rendered_accessibility(&input, cx);
        assert_eq!(node.role(), gpui::Role::TextInput);
        assert_eq!(node.label(), Some("Message…"));
        assert_eq!(
            node.description(),
            Some("Pull up to talk. Release to send.")
        );
        assert_eq!(node.value(), Some(""));

        insert_text(cx, " ");
        let (edited, node) = rendered_accessibility(&input, cx);
        assert_eq!(edited, id);
        assert_eq!(node.description(), None);
        assert_eq!(node.value(), Some(" "));
        delete_backward(cx);
        assert!(rendered_accessibility(&input, cx).1.description().is_some());
    }

    #[gpui::test]
    fn accessibility_secure_fields_never_publish_value_or_secret_length(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        for secret in ["", "s", "private-credential-😀"] {
            input.update(cx, |input, cx| {
                input.secure = true;
                input.placeholder = "Password".into();
                input.set_text(secret, cx);
            });
            let (_, node) = rendered_accessibility(&input, cx);
            assert_eq!(node.role(), gpui::Role::PasswordInput);
            assert_eq!(node.label(), Some("Password"));
            assert_eq!(node.placeholder(), Some("Password"));
            assert_eq!(node.value(), None);
            assert!(node.supports_action(gpui::AccessibleAction::SetValue));
        }
    }

    #[gpui::test]
    fn accessibility_set_value_resets_composition_and_rejects_read_only_or_wrong_payload(
        cx: &mut TestAppContext,
    ) {
        let (input, cx) = setup(cx);
        let changes = std::rc::Rc::new(std::cell::Cell::new((0, 0)));
        let events = changes.clone();
        cx.update(|_, cx| {
            cx.subscribe(&input, move |_, event, _| {
                let (changed, submitted) = events.get();
                events.set(match event {
                    TextInputEvent::Changed => (changed + 1, submitted),
                    TextInputEvent::Submit => (changed, submitted + 1),
                    TextInputEvent::PastedImage(_) => (changed, submitted),
                });
            })
            .detach();
        });
        with_handler(cx, |input, window, cx| {
            input.replace_and_mark_text_in_range(None, "draft", None, window, cx);
            input.scroll_y = px(60.);
            input.selection_anchor = Some(1);
            input.set_accessible_value(
                Some(&gpui::accesskit::ActionData::Value("日本😀".into())),
                cx,
            );
            assert_eq!(input.text(), "日本😀");
            assert_eq!(input.selected_range, "日本😀".len().."日本😀".len());
            assert_eq!(input.marked_range, None);
            assert_eq!(input.selection_anchor, None);
            assert_eq!(input.scroll_y, px(0.));
            input.set_accessible_value(None, cx);
            input.set_accessible_value(Some(&gpui::accesskit::ActionData::NumericValue(5.)), cx);
            assert_eq!(input.text(), "日本😀");
            // The handler rechecks current read_only for an already queued request.
            input.read_only = true;
            input.set_accessible_value(
                Some(&gpui::accesskit::ActionData::Value("must not edit".into())),
                cx,
            );
            assert_eq!(input.text(), "日本😀");
        });
        assert_eq!(
            changes.get(),
            (1, 0),
            "SetValue changes text without submitting"
        );
        let (_, node) = rendered_accessibility(&input, cx);
        assert!(!node.supports_action(gpui::AccessibleAction::SetValue));
        assert_eq!(node.value(), Some("日本😀"));
    }

    #[derive(Default)]
    struct Model {
        text: String,
        selection: Range<usize>,
        marked: Option<Range<usize>>,
    }

    impl Model {
        fn replace(
            &mut self,
            explicit: Option<Range<usize>>,
            value: &str,
            mark: bool,
            selection: Option<Range<usize>>,
        ) {
            let range = explicit
                .map(|r| model_range(&self.text, r))
                .or(self.marked.clone())
                .unwrap_or(self.selection.clone());
            self.text.replace_range(range.clone(), value);
            let end = range.start + value.len();
            self.selection = if mark {
                selection
                    .map(|r| model_range(value, r))
                    .map(|r| range.start + r.start..range.start + r.end)
                    .unwrap_or(end..end)
            } else {
                end..end
            };
            self.marked = (mark && !value.is_empty()).then_some(range.start..end);
        }
    }

    #[gpui::test]
    fn seeded_unicode_handler_sequences(cx: &mut TestAppContext) {
        let (_input, cx) = setup(cx);
        const VALUES: &[&str] = &[
            "",
            "a",
            "😀",
            "é",
            "e\u{301}",
            "👍🏽",
            "👩‍👩‍👧‍👦",
            "🇯🇵",
            "日本",
            "\n",
            "one\ntwo",
            "\r\n",
            "\u{301}",
        ];
        for seed in [1_u64, 0x12345678, 0xfeedbeef, 0xdeadbeefcafebabe] {
            let mut rng = seed;
            let mut next = || {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                rng as usize
            };
            let mut model = Model::default();
            with_handler(cx, |t, _, cx| {
                t.set_text("", cx);
                t.max_lines = 5;
            });
            for step in 0..256 {
                let action = next() % 12;
                let value = VALUES[next() % VALUES.len()];
                let limit = model.text.encode_utf16().count() + 4;
                // Include reversed, out-of-bounds and surrogate-interior ranges.
                let range = next() % limit..next() % limit;
                let relative = next() % 10..next() % 10;
                let context = format!(
                    "seed={seed:#x} step={step} action={action} value={value:?} range={range:?} relative={relative:?}"
                );
                match action {
                    0 | 1 => {
                        model.replace(None, value, false, None);
                        with_handler(cx, |t, w, cx| t.replace_text_in_range(None, value, w, cx));
                    }
                    2 => {
                        model.replace(Some(range.clone()), value, false, None);
                        with_handler(cx, |t, w, cx| {
                            t.replace_text_in_range(Some(range.clone()), value, w, cx)
                        });
                    }
                    3 => {
                        model.selection = model_range(&model.text, range.clone());
                        model.marked = model.marked.filter(|m| {
                            m.start <= model.selection.start && m.end >= model.selection.end
                        });
                        with_handler(cx, |t, w, cx| {
                            t.set_selected_text_range(range.clone(), w, cx)
                        });
                    }
                    4 | 5 => {
                        let explicit = (action == 5).then_some(range.clone());
                        model.replace(explicit.clone(), value, true, Some(relative.clone()));
                        with_handler(cx, |t, w, cx| {
                            t.replace_and_mark_text_in_range(
                                explicit,
                                value,
                                Some(relative.clone()),
                                w,
                                cx,
                            )
                        });
                    }
                    6 => {
                        model.marked = None;
                        with_handler(cx, |t, w, cx| t.unmark_text(w, cx));
                    }
                    7 | 8 => {
                        // User deletes operate on the highlight, or the grapheme
                        // touching the requested side of the caret. They aren't
                        // commits of the marked range.
                        if model.selection.is_empty() {
                            let caret = model.selection.start;
                            for (i, g) in model.text.grapheme_indices(true) {
                                let end = i + g.len();
                                if (action == 7 && i < caret && caret <= end)
                                    || (action == 8 && i <= caret && caret < end)
                                {
                                    model.selection = i..end;
                                    break;
                                }
                            }
                        }
                        if !model.selection.is_empty() {
                            model.marked = None;
                            model.replace(None, "", false, None);
                        }
                        if action == 7 {
                            delete_backward(cx);
                        } else {
                            with_handler(cx, |t, w, cx| t.delete(&Delete, w, cx));
                        }
                    }
                    9 => {
                        // Mobile insertText treats a lone newline as Submit.
                        if value != "\n" {
                            model.replace(None, value, false, None);
                        } else {
                            model.marked = None;
                        }
                        insert_text(cx, value);
                    }
                    10 => {
                        model.marked = None;
                        model.selection = 0..model.text.len();
                        with_handler(cx, |t, w, cx| t.select_all(&SelectAll, w, cx));
                    }
                    _ => {
                        let expected = model_range(&model.text, range.clone());
                        let mut actual = None;
                        let result = with_handler(cx, |t, w, cx| {
                            t.text_for_range(range.clone(), &mut actual, w, cx)
                        });
                        assert_eq!(
                            result.as_deref(),
                            Some(&model.text[expected.clone()]),
                            "{context}"
                        );
                        let units = |b| model.text[..b].encode_utf16().count();
                        assert_eq!(
                            actual,
                            Some(units(expected.start)..units(expected.end)),
                            "{context}"
                        );
                    }
                }
                with_handler(cx, |t, w, cx| {
                    assert_eq!(t.text(), model.text, "{context}");
                    assert_eq!(t.selected_range, model.selection, "{context}");
                    assert_eq!(t.marked_range, model.marked, "{context}");
                    for r in std::iter::once(&t.selected_range).chain(t.marked_range.iter()) {
                        assert!(
                            r.start <= r.end && r.end <= t.content.len(),
                            "{context}: {r:?}"
                        );
                        assert!(
                            t.content.is_char_boundary(r.start)
                                && t.content.is_char_boundary(r.end),
                            "{context}: {r:?}"
                        );
                    }
                    let units = |b| model.text[..b].encode_utf16().count();
                    assert_eq!(
                        t.selected_text_range(false, w, cx).unwrap().range,
                        units(model.selection.start)..units(model.selection.end),
                        "{context}"
                    );
                    assert_eq!(
                        t.marked_text_range(w, cx),
                        model.marked.as_ref().map(|r| units(r.start)..units(r.end)),
                        "{context}"
                    );
                });
            }
        }
    }

    // Reversed platform ranges are intentional malformed-input regression cases.
    #[allow(clippy::reversed_empty_ranges)]
    #[gpui::test]
    fn marked_selection_uses_inserted_text_not_unicode_prefix(cx: &mut TestAppContext) {
        let (_input, cx) = setup(cx);
        with_handler(cx, |t, w, cx| {
            t.set_text("😀", cx);
            t.replace_and_mark_text_in_range(None, "é", Some(1..1), w, cx);
            assert_eq!(t.selected_range, 6..6);
            t.replace_and_mark_text_in_range(None, "😀", Some(99..0), w, cx);
            assert_eq!(t.selected_range, 4..8);
            assert_eq!(t.marked_range, Some(4..8));
            t.replace_text_in_range(Some(99..0), "ok", w, cx);
            assert_eq!(t.text(), "ok");
            assert_eq!(t.selected_range, 2..2);
            assert_eq!(t.marked_range, None);
        });
    }

    #[gpui::test]
    fn draft_roundtrip_preserves_unicode_selection_and_scroll(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        insert_text(cx, "a😀é終");
        with_handler(cx, |t, w, cx| t.set_selected_text_range(1..4, w, cx));
        input.update(cx, |t, cx| {
            assert_eq!(t.selected_text(), "😀é");
            t.scroll_y = px(60.);
            let draft = t.save_draft();
            t.set_text("other tab", cx);
            t.marked_range = Some(0..1);
            t.selection_anchor = Some(1);
            t.last_bounds = Some(Bounds::default());
            t.last_origin = point(px(10.), px(-40.));
            t.restore_draft(draft.clone(), cx);
            assert_eq!(t.text(), "a😀é終");
            assert_eq!(t.selected_text(), "😀é");
            assert_eq!(t.selected_range, 1..7);
            assert_eq!(t.scroll_y, px(60.));
            assert!(t.marked_range.is_none());
            assert!(t.selection_anchor.is_none());
            assert!(t.last_layout.is_none());
            assert!(t.last_bounds.is_none());
            assert_eq!(t.last_origin, Point::default());
            t.set_text("", cx);
            t.restore_draft(draft, cx);
            assert_eq!(t.selected_text(), "😀é");
        });
        // Platform UTF-16 selection and replacement remain valid after restoring.
        with_handler(cx, |t, w, cx| {
            assert_eq!(t.selected_text_range(false, w, cx).unwrap().range, 1..4);
            t.replace_text_in_range(None, "界", w, cx);
        });
        assert_eq!(text(&input, cx), "a界終");
    }

    #[gpui::test]
    fn draft_restore_clamps_unicode_offsets_and_preserves_caret(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        input.update(cx, |t, cx| {
            t.restore_draft(
                InputDraft {
                    content: "a😀é".into(),
                    selected_range: 3..usize::MAX,
                    ..Default::default()
                },
                cx,
            );
            assert_eq!(t.selected_range, 1..7);
            assert_eq!(t.selected_text(), "😀é");
            t.move_to(5, cx);
            let draft = t.save_draft();
            t.set_text("replacement", cx);
            t.restore_draft(draft, cx);
            assert_eq!(t.selected_range, 5..5);
        });
        insert_text(cx, "!");
        assert_eq!(text(&input, cx), "a😀!é");
    }

    #[gpui::test]
    fn empty_draft_and_set_text_reset_scroll_and_transients(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        input.update(cx, |t, cx| {
            for replacement in ["new text", ""] {
                t.scroll_y = px(200.);
                t.marked_range = Some(0..0);
                t.selection_anchor = Some(0);
                t.last_bounds = Some(Bounds::default());
                t.set_text(replacement, cx);
                assert_eq!(t.scroll_y, px(0.));
                assert_eq!(t.selected_range, replacement.len()..replacement.len());
                assert!(t.marked_range.is_none());
                assert!(t.selection_anchor.is_none());
                assert!(t.last_bounds.is_none());
            }
            t.set_text("old draft", cx);
            t.scroll_y = px(200.);
            t.restore_draft(InputDraft::default(), cx);
            assert_eq!(t.text(), "");
            assert_eq!(t.selected_range, 0..0);
            assert_eq!(t.scroll_y, px(0.));
        });
        insert_text(cx, "😀");
        assert_eq!(text(&input, cx), "😀");
    }

    #[gpui::test]
    fn typing_and_backspace(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        for c in ["h", "i", " ", "Y", "o"] {
            insert_text(cx, c);
        }
        assert_eq!(text(&input, cx), "hi Yo");
        delete_backward(cx);
        assert_eq!(text(&input, cx), "hi Y");
        delete_backward(cx);
        delete_backward(cx);
        assert_eq!(text(&input, cx), "hi");
    }

    #[gpui::test]
    fn backspace_on_empty_and_held_down(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        delete_backward(cx);
        assert_eq!(text(&input, cx), "");
        insert_text(cx, "abc");
        for _ in 0..10 {
            delete_backward(cx);
        }
        assert_eq!(text(&input, cx), "");
    }

    #[gpui::test]
    fn backspace_removes_whole_emoji_and_accents(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        insert_text(cx, "a👍🏽");
        insert_text(cx, "é");
        delete_backward(cx);
        assert_eq!(text(&input, cx), "a👍🏽");
        delete_backward(cx);
        assert_eq!(text(&input, cx), "a");
    }

    #[gpui::test]
    fn return_key_submits_not_inserts(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        let submitted = std::rc::Rc::new(std::cell::Cell::new(0));
        let s = submitted.clone();
        cx.update(|_, cx| {
            cx.subscribe(&input, move |_, ev, _| {
                if matches!(ev, TextInputEvent::Submit) {
                    s.set(s.get() + 1)
                }
            })
            .detach()
        });
        insert_text(cx, "go");
        insert_text(cx, "\n");
        assert_eq!(text(&input, cx), "go");
        assert_eq!(submitted.get(), 1);
    }

    #[gpui::test]
    fn autocorrect_replaces_word_via_range(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        insert_text(cx, "teh");
        // UIKit: replaceRange:withText: on the misspelled word, then a space.
        with_handler(cx, |t, w, cx| {
            t.replace_text_in_range(Some(0..3), "the", w, cx)
        });
        insert_text(cx, " ");
        assert_eq!(text(&input, cx), "the ");
        let sel = with_handler(cx, |t, w, cx| t.selected_text_range(false, w, cx)).unwrap();
        assert_eq!(sel.range, 4..4);
    }

    #[gpui::test]
    fn caret_move_then_backspace_and_insert(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        insert_text(cx, "hello");
        // Spacebar trackpad / tap: setSelectedTextRange:.
        with_handler(cx, |t, w, cx| t.set_selected_text_range(2..2, w, cx));
        delete_backward(cx);
        assert_eq!(text(&input, cx), "hllo");
        insert_text(cx, "E");
        assert_eq!(text(&input, cx), "hEllo");
        // Selected range then backspace deletes the selection.
        with_handler(cx, |t, w, cx| t.set_selected_text_range(0..2, w, cx));
        delete_backward(cx);
        assert_eq!(text(&input, cx), "llo");
    }

    #[gpui::test]
    fn editing_highlight_beats_a_stale_or_larger_mark(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        for key_name in ["backspace", "delete"] {
            with_handler(cx, |t, w, cx| {
                t.set_text("😀 keyboard ", cx);
                t.replace_and_mark_text_in_range(None, "予測", None, w, cx);
                t.set_selected_text_range(3..11, w, cx);
                assert_eq!(t.selected_text(), "keyboard");
            });
            key(cx, key_name, None);
            assert_eq!(text(&input, cx), "😀  予測");
            insert_text(cx, "new");
            assert_eq!(text(&input, cx), "😀 new 予測");

            with_handler(cx, |t, w, cx| {
                t.set_text("prefix ", cx);
                t.replace_and_mark_text_in_range(None, "one two three", Some(4..7), w, cx);
                assert_eq!(t.selected_text(), "two");
            });
            key(cx, key_name, None);
            assert_eq!(text(&input, cx), "prefix one  three");
        }
    }

    #[gpui::test]
    fn editing_replacement_retires_drag_and_mark(cx: &mut TestAppContext) {
        let (_input, cx) = setup(cx);
        with_handler(cx, |t, w, cx| {
            t.set_text("a long unfinished ", cx);
            t.selection_anchor = Some(t.text().len());
            t.replace_and_mark_text_in_range(None, "word", None, w, cx);
            assert!(t.selection_anchor.is_none());
            t.select_all_text(cx);
            t.sim_insert("短", w, cx);
            assert_eq!(t.text(), "短");
            assert_eq!(t.selected_text(), "");
            t.replace_and_mark_text_in_range(None, "語", None, w, cx);
            t.home(&Home, w, cx);
            t.sim_insert("先", w, cx);
            assert_eq!(t.text(), "先短語");
        });
    }

    #[gpui::test]
    fn editing_inside_clusters_and_held_delete_at_edges(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        for grapheme in ["e\u{301}", "🇨🇦", "👍🏽", "👩‍👩‍👧‍👦", "\r\n"] {
            let middle = 1 + grapheme.chars().next().unwrap().len_utf16();
            for key_name in ["backspace", "delete"] {
                with_handler(cx, |t, w, cx| {
                    t.set_text(format!("a{grapheme}b"), cx);
                    t.set_selected_text_range(middle..middle, w, cx);
                });
                key(cx, key_name, None);
                assert_eq!(text(&input, cx), "ab", "{key_name} {grapheme:?}");
                with_handler(cx, |t, _, _| assert_eq!(t.selected_range, 1..1));
            }
        }
        with_handler(cx, |t, w, cx| {
            t.home(&Home, w, cx);
            t.sim_backspace(w, cx);
            t.end(&End, w, cx);
            t.delete(&Delete, w, cx);
            assert_eq!(t.text(), "ab");
        });
    }

    #[gpui::test]
    fn editing_unmark_confirms_once_and_cut_needs_a_selection(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        let changes = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = changes.clone();
        cx.update(|_, cx| {
            cx.subscribe(&input, move |_, event, _| {
                if matches!(event, TextInputEvent::Changed) {
                    count.set(count.get() + 1);
                }
            })
            .detach();
        });
        with_handler(cx, |t, w, cx| {
            t.replace_and_mark_text_in_range(None, "日本", None, w, cx);
            t.cut(&Cut, w, cx);
            assert_eq!(t.text(), "日本");
            t.unmark_text(w, cx);
            t.unmark_text(w, cx);
            t.delete(&Delete, w, cx);
        });
        assert_eq!(changes.get(), 1);
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    #[gpui::test]
    fn editing_caret_queries_see_new_text_before_paint(cx: &mut TestAppContext) {
        let (_input, cx) = setup(cx);
        insert_text(cx, "a");
        draw(cx);
        let immediate = with_handler(cx, |t, w, cx| {
            let b = t.last_bounds.unwrap();
            let old = t.bounds_for_range(1..2, b, w, cx).unwrap();
            t.replace_text_in_range(None, "no", w, cx);
            t.replace_and_mark_text_in_range(None, "😀", Some(2..2), w, cx);
            // caretRectForPosition: asks for p..p+1 before GPUI's next frame.
            let now = t.bounds_for_range(5..6, b, w, cx).expect("live caret");
            assert!(now.left() > old.left());
            assert_eq!(t.character_index_for_point(now.center(), w, cx), Some(5));
            now
        });
        draw(cx);
        with_handler(cx, |t, w, cx| {
            let b = t.last_bounds.unwrap();
            assert_eq!(t.bounds_for_range(5..6, b, w, cx), Some(immediate));
            t.set_text("", cx);
            assert_eq!(t.bounds_for_range(0..1, b, w, cx).unwrap().origin, b.origin);
        });
    }

    #[gpui::test]
    fn editing_wrapped_line_start_is_on_the_tapped_row(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        input.update(cx, |t, _| t.max_lines = 6);
        cx.simulate_resize(size(px(180.), px(500.)));
        insert_text(cx, "one two three four five six seven eight nine ten");
        draw(cx);
        with_handler(cx, |t, w, cx| {
            let b = t.last_bounds.unwrap();
            let lh = t.last_line_height().unwrap();
            assert!(b.size.height >= 2. * lh);
            let tap = b.origin + point(px(1.), 1.5 * lh);
            let p = t.character_index_for_point(tap, w, cx).unwrap();
            assert!(p > 0);
            t.set_selected_text_range(p..p, w, cx);
            let caret = t.bounds_for_range(p..p + 1, b, w, cx).unwrap();
            assert_eq!(caret.origin, b.origin + point(px(0.), lh));
            assert_eq!(caret.size.height, lh);
            assert_eq!(
                t.bounds_for_range(p - 1..p, b, w, cx).unwrap().size.height,
                lh
            );

            // The very same UTF-16 offset at the right edge of row one.
            let tap = point(b.right() - px(1.), b.top() + lh / 2.);
            assert_eq!(t.character_index_for_point(tap, w, cx), Some(p));
            t.set_selected_text_range(p..p, w, cx);
            let end = t.bounds_for_range(p..p + 1, b, w, cx).unwrap();
            assert_eq!(end.top(), b.top());
            assert!(end.left() > b.left());
            let draft = t.save_draft();
            t.set_text("a different tab", cx);
            t.restore_draft(draft, cx);
            assert_eq!(t.bounds_for_range(p..p + 1, b, w, cx), Some(end));
        });
    }

    #[gpui::test]
    fn editing_geometry_tracks_field_mode_without_an_edit(cx: &mut TestAppContext) {
        let (_input, cx) = setup(cx);
        insert_text(cx, "a\n😀");
        draw(cx);
        with_handler(cx, |t, w, cx| {
            let b = t.last_bounds.unwrap();
            let lh = t.last_line_height().unwrap();
            assert_eq!(t.last_layout.as_ref().unwrap().row_count(), 1);
            t.max_lines = 3;
            let b = Bounds::new(b.origin, size(b.size.width, 3. * lh));
            let caret = t.bounds_for_range(2..2, b, w, cx).unwrap();
            assert_eq!(caret.origin, b.origin + point(px(0.), lh));
            t.secure = true;
            assert_eq!(t.bounds_for_range(2..2, b, w, cx).unwrap().top(), b.top());
            assert_eq!(t.last_layout.as_ref().unwrap().row_count(), 1);
        });
    }

    #[gpui::test]
    fn editing_live_caret_round_trips_whole_graphemes(cx: &mut TestAppContext) {
        let (_input, cx) = setup(cx);
        draw(cx);
        with_handler(cx, |t, w, cx| {
            let lh = t.last_line_height().unwrap();
            let text = "a🤝 b \r\n\n🇫🇷 café e\u{301} 👩🏽‍💻 !\u{2028}xyz\rabc\ndefghijklmnop\n";
            for (lines, secure) in [(1, false), (1, true), (4, false)] {
                t.max_lines = lines;
                t.secure = secure;
                t.set_text(text, cx);
                let b = Bounds::new(point(px(11.), px(21.)), size(px(81.), lh * lines.min(2)));
                for (byte, _) in text.grapheme_indices(true).chain([(text.len(), "")]) {
                    let p = text[..byte].encode_utf16().count();
                    t.set_selected_text_range(p..p, w, cx);
                    let caret = t.bounds_for_range(p..p, b, w, cx).unwrap();
                    let native = t.bounds_for_range(p..p + 1, b, w, cx).unwrap();
                    assert_eq!(native.origin, caret.origin);
                    assert_eq!(native.size.height, lh);
                    assert!(
                        b.contains(&caret.origin)
                            && caret.right() <= b.right()
                            && caret.bottom() <= b.bottom(),
                        "caret={caret:?} field={b:?}"
                    );
                    assert_eq!(
                        t.character_index_for_point(caret.center(), w, cx),
                        Some(p),
                        "lines={lines} secure={secure} source={:?} caret={caret:?}",
                        &text[..byte]
                    );
                }
            }
        });
    }

    #[gpui::test]
    fn editing_dragging_start_handle_keeps_it_visible_on_repeated_updates(cx: &mut TestAppContext) {
        let (_input, cx) = setup(cx);
        draw(cx);
        with_handler(cx, |t, w, cx| {
            let b = t.last_bounds.unwrap();
            t.max_lines = 3;
            t.set_text("one\ntwo\nthree", cx);
            t.set_selected_text_range(4..7, w, cx);
            for _ in 0..2 {
                t.set_selected_text_range(0..7, w, cx);
                let caret = t.bounds_for_range(0..1, b, w, cx).unwrap();
                assert_eq!(caret.origin, b.origin);
                assert!(t.selected_text_range(false, w, cx).unwrap().reversed);
            }
            t.sim_backspace(w, cx);
            assert_eq!(t.text(), "\nthree");
        });
    }

    #[gpui::test]
    fn editing_hard_breaks_blank_rows_and_trailing_newline(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        input.update(cx, |t, _| t.max_lines = 6);
        insert_text(cx, "a\r\n\n😀\rc\n");
        draw(cx);
        with_handler(cx, |t, w, cx| {
            let b = t.last_bounds.unwrap();
            let lh = t.last_line_height().unwrap();
            assert_eq!(b.size.height, lh * 5.);
            for (row, p) in [0, 3, 4, 7, 9].into_iter().enumerate() {
                let start = t.bounds_for_range(p..p + 1, b, w, cx).unwrap();
                assert_eq!(start.origin, b.origin + point(px(0.), lh * row));
                assert_eq!(start.size.height, lh);
                let tap = start.origin + point(px(1.), lh / 2.);
                assert_eq!(t.character_index_for_point(tap, w, cx), Some(p));
            }
            assert_eq!(t.text(), "a\r\n\n😀\rc\n");
        });
    }

    #[gpui::test]
    fn editing_single_line_and_secure_carets_stay_inside_the_field(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        cx.simulate_resize(size(px(162.), px(400.)));
        for secure in [false, true] {
            input.update(cx, |t, cx| {
                t.secure = secure;
                t.set_text("abcd😀efghijklmno@example.test", cx);
            });
            for key_name in ["end", "home", "right", "right", "end"] {
                key(cx, key_name, None);
                draw(cx);
                with_handler(cx, |t, w, cx| {
                    let b = t.last_bounds.unwrap();
                    let p = t.selected_text_range(false, w, cx).unwrap().range.start;
                    let caret = t.bounds_for_range(p..p, b, w, cx).unwrap();
                    assert!(
                        caret.left() >= b.left() && caret.left() + px(2.) <= b.right(),
                        "{key_name} secure={secure} {caret:?} outside {b:?}"
                    );
                    let at = caret.origin + point(px(1.), caret.size.height / 2.);
                    assert_eq!(t.character_index_for_point(at, w, cx), Some(p));
                });
            }
        }
    }

    #[gpui::test]
    fn editing_padded_tap_targets_the_visible_row_not_byte_zero(cx: &mut TestAppContext) {
        let (_input, cx) = setup(cx);
        insert_text(cx, "abcdef");
        draw(cx);
        with_handler(cx, |t, w, cx| {
            let b = t.last_bounds.unwrap();
            let tap = point(b.right() - px(1.), b.bottom() + px(5.));
            assert_eq!(t.hit_for_position(tap).byte, 6);
            assert_eq!(t.character_index_for_point(tap, w, cx), Some(6));
            assert_eq!(
                t.character_index_for_point(tap + point(px(0.), px(50.)), w, cx),
                None
            );
        });
    }

    #[gpui::test]
    fn marked_text_ime_and_utf16_offsets(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        insert_text(cx, "😀");
        // Japanese kana composition: setMarkedText then commit via insertText.
        with_handler(cx, |t, w, cx| {
            t.replace_and_mark_text_in_range(None, "に", Some(1..1), w, cx)
        });
        with_handler(cx, |t, w, cx| {
            t.replace_and_mark_text_in_range(None, "日本", Some(2..2), w, cx)
        });
        assert_eq!(
            with_handler(cx, |t, w, cx| t.marked_text_range(w, cx)),
            Some(2..4)
        );
        with_handler(cx, |t, w, cx| t.replace_text_in_range(None, "日本", w, cx));
        assert_eq!(text(&input, cx), "😀日本");
        assert_eq!(
            with_handler(cx, |t, w, cx| t.marked_text_range(w, cx)),
            None
        );
        // Emoji is 2 UTF-16 units, caret after it is utf16 4.
        let sel = with_handler(cx, |t, w, cx| t.selected_text_range(false, w, cx)).unwrap();
        assert_eq!(sel.range, 4..4);
        let mut adj = None;
        assert_eq!(
            with_handler(cx, |t, w, cx| t.text_for_range(2..3, &mut adj, w, cx)).as_deref(),
            Some("日")
        );
    }

    #[gpui::test]
    fn multiline_clipboard_paste_preserves_code_and_unicode_selection(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        input.update(cx, |t, _| {
            t.max_lines = 6;
            t.visible_lines = Some(1);
        });
        insert_text(cx, "😀 replace tail");
        with_handler(cx, |t, w, cx| {
            t.set_selected_text_range(3..10, w, cx);
            cx.write_to_clipboard(ClipboardItem::new_string(
                "if ready:\n    run()\n\n# 日本語".into(),
            ));
            t.paste(&Paste, w, cx);
        });
        assert_eq!(text(&input, cx), "😀 if ready:\n    run()\n\n# 日本語 tail");
        with_handler(cx, |t, w, cx| {
            t.select_all_text(cx);
            t.copy(&Copy, w, cx);
            assert_eq!(
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some("😀 if ready:\n    run()\n\n# 日本語 tail")
            );
        });
    }

    #[gpui::test]
    fn single_line_clipboard_paste_normalizes_all_line_endings(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        with_handler(cx, |t, w, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string("one\r\ntwo\rthree\nfour".into()));
            t.paste(&Paste, w, cx);
        });
        assert_eq!(text(&input, cx), "one two three four");
    }

    #[gpui::test]
    fn dynamic_type_editor_layout_matches_scaled_line_height(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        cx.update(|_, cx| {
            crate::system::refresh(cx);
        });
        input.update(cx, |t, _| t.max_lines = 6);
        cx.simulate_resize(size(px(180.), px(600.)));
        insert_text(
            cx,
            "large text must wrap over multiple visible lines without overlapping glyphs",
        );
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        input.read_with(cx, |t, _| {
            let line = t.last_layout.as_ref().expect("input shaped");
            let count = line.row_count();
            assert!(count > 1, "fixture must wrap");
            assert_eq!(t.last_line_height(), Some(crate::system::fs(LINE_HEIGHT)));
            assert_eq!(
                t.last_bounds.expect("input laid out").size.height,
                crate::system::fs(LINE_HEIGHT) * count.min(6) as f32
            );
        });
    }

    #[gpui::test]
    fn multi_char_paste_and_dictation(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        insert_text(cx, "a");
        insert_text(cx, "pple pie");
        assert_eq!(text(&input, cx), "apple pie");
    }

    #[gpui::test]
    fn read_only_transcript_can_select_and_copy_but_not_edit(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        insert_text(cx, "hello 😀\nworld");
        input.update(cx, |t, cx| {
            t.read_only = true;
            t.select_all_text(cx);
        });
        with_handler(cx, |t, w, cx| {
            t.copy(&Copy, w, cx);
            assert_eq!(
                cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
                Some("hello 😀\nworld")
            );
            t.backspace(&Backspace, w, cx);
            t.delete(&Delete, w, cx);
            t.cut(&Cut, w, cx);
            t.replace_text_in_range(None, "replacement", w, cx);
            t.replace_and_mark_text_in_range(None, "IME", Some(0..3), w, cx);
        });
        assert_eq!(text(&input, cx), "hello 😀\nworld");
        with_handler(cx, |t, w, cx| {
            t.set_selected_text_range(6..8, w, cx);
            assert_eq!(t.selected_text(), "😀");
            t.copy(&Copy, w, cx);
            assert_eq!(
                cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
                Some("😀")
            );
        });
    }

    #[gpui::test]
    fn keyboard_config_reaches_platform(cx: &mut TestAppContext) {
        let (input, cx) = setup(cx);
        input.update(cx, |t, _| {
            t.config.input_action = gpui::TextInputAction::Send;
            t.config.purpose = gpui::TextInputPurpose::OneTimeCode;
        });
        let c = with_handler(cx, |t, w, cx| t.text_input_configuration(w, cx));
        assert_eq!(c.input_action, gpui::TextInputAction::Send);
        assert_eq!(c.purpose, gpui::TextInputPurpose::OneTimeCode);
    }
}
