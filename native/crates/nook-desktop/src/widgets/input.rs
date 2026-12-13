//! A text field: one line, or many that wrap, as the composer. It speaks to the system's input
//! methods, so accents, emoji pickers and other scripts work.

use std::ops::Range;

use gpui::{
    actions, div, fill, point, prelude::*, px, relative, size, App, AvailableSpace, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, Hsla, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad,
    Pixels, Point, SharedString, Size, Style, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::mentions::{tag_boxes, tag_quad};
use crate::theme::{theme, Tag};

actions!(
    text_input,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        Left,
        Right,
        Up,
        Down,
        WordLeft,
        WordRight,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectWordLeft,
        SelectWordRight,
        SelectAll,
        Home,
        End,
        SelectHome,
        SelectEnd,
        Paste,
        Cut,
        Copy,
        Enter,
        Newline,
        Escape,
        Tab,
    ]
);

pub fn bind_keys(cx: &mut App) {
    let c = Some("TextInput");
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, c),
        KeyBinding::new("shift-backspace", Backspace, c),
        KeyBinding::new("delete", Delete, c),
        KeyBinding::new("ctrl-backspace", DeleteWordLeft, c),
        KeyBinding::new("ctrl-delete", DeleteWordRight, c),
        KeyBinding::new("left", Left, c),
        KeyBinding::new("right", Right, c),
        KeyBinding::new("up", Up, c),
        KeyBinding::new("down", Down, c),
        KeyBinding::new("ctrl-left", WordLeft, c),
        KeyBinding::new("ctrl-right", WordRight, c),
        KeyBinding::new("shift-left", SelectLeft, c),
        KeyBinding::new("shift-right", SelectRight, c),
        KeyBinding::new("shift-up", SelectUp, c),
        KeyBinding::new("shift-down", SelectDown, c),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, c),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, c),
        KeyBinding::new(crate::secondary!("a"), SelectAll, c),
        KeyBinding::new("home", Home, c),
        KeyBinding::new("end", End, c),
        KeyBinding::new("shift-home", SelectHome, c),
        KeyBinding::new("shift-end", SelectEnd, c),
        KeyBinding::new(crate::secondary!("v"), Paste, c),
        KeyBinding::new("shift-insert", Paste, c),
        KeyBinding::new(crate::secondary!("c"), Copy, c),
        KeyBinding::new("ctrl-insert", Copy, c),
        KeyBinding::new(crate::secondary!("x"), Cut, c),
        KeyBinding::new("enter", Enter, c),
        KeyBinding::new("shift-enter", Newline, c),
        KeyBinding::new("escape", Escape, c),
        KeyBinding::new("tab", Tab, c),
    ]);
    // A Mac moves by words with option, and to the ends of a line with command.
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        KeyBinding::new("alt-left", WordLeft, c),
        KeyBinding::new("alt-right", WordRight, c),
        KeyBinding::new("alt-shift-left", SelectWordLeft, c),
        KeyBinding::new("alt-shift-right", SelectWordRight, c),
        KeyBinding::new("alt-backspace", DeleteWordLeft, c),
        KeyBinding::new("alt-delete", DeleteWordRight, c),
        KeyBinding::new("cmd-left", Home, c),
        KeyBinding::new("cmd-right", End, c),
        KeyBinding::new("cmd-shift-left", SelectHome, c),
        KeyBinding::new("cmd-shift-right", SelectEnd, c),
    ]);
}

#[derive(Debug, Clone, PartialEq)]
pub enum InputEvent {
    Changed,
    /// Enter, without shift.
    Submit,
    Escape,
    /// Up or down at the first or last line: the composer edits the last message on up.
    UpAtTop,
    DownAtBottom,
    Tab,
    Focused,
    Blurred,
    /// Ctrl-V with a picture on the clipboard and no text: the composer sends it as a file.
    PastedImage,
    /// A key for the list that is open over the field, while `picking`.
    Pick(Pick),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pick {
    Up,
    Down,
    Take,
    Close,
}

pub struct TextInput {
    focus_handle: FocusHandle,
    content: String,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    /// Many lines that wrap, with shift-enter for a new line. Otherwise one line.
    pub multiline: bool,
    /// Enter makes a new line in place of submitting, as in a note.
    pub enter_is_newline: bool,
    /// Shown as dots.
    pub masked: bool,
    pub max_len: Option<usize>,
    /// The most lines tall it grows before it scrolls.
    pub max_lines: usize,
    layout: Option<Layout>,
    is_selecting: bool,
    /// Where up and down aim, so a column survives a short line.
    goal_x: Option<Pixels>,
    pub disabled: bool,
    /// Other people's cursors, as a shared note shows them: a caret in their colour with their
    /// name over it, and their selection.
    pub others: Vec<OtherCursor>,
    /// A list is open over the field: up, down, enter, tab and escape are for it.
    pub picking: bool,
    /// The last change was the person's own, typed or pasted, and not `set_text`.
    pub by_hand: bool,
    /// Names mentioned in the text, by their bytes, drawn as tags.
    pub tags: Vec<(Range<usize>, Tag)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OtherCursor {
    /// Bytes into the text; the same twice for a caret.
    pub start: usize,
    pub end: usize,
    pub colour: Hsla,
    pub name: SharedString,
}

struct Layout {
    lines: Vec<WrappedLine>,
    /// The byte where each hard line starts.
    starts: Vec<usize>,
    /// The top of each hard line, from the top of the field.
    tops: Vec<Pixels>,
    bounds: Bounds<Pixels>,
    line_height: Pixels,
    /// What was shaped: the placeholder, when there was no text.
    for_content: bool,
}

impl EventEmitter<InputEvent> for TextInput {}

impl TextInput {
    pub fn new(cx: &mut Context<Self>, placeholder: impl Into<SharedString>) -> Self {
        let focus_handle = cx.focus_handle();
        Self {
            focus_handle,
            content: String::new(),
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            multiline: false,
            enter_is_newline: false,
            masked: false,
            max_len: None,
            max_lines: 12,
            layout: None,
            is_selecting: false,
            goal_x: None,
            disabled: false,
            others: Vec::new(),
            picking: false,
            by_hand: false,
            tags: Vec::new(),
        }
    }

    pub fn multiline(mut self) -> Self {
        self.multiline = true;
        self
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    pub fn placeholder_text(&self) -> &str {
        &self.placeholder
    }

    pub fn focus_handle_ref(&self) -> &FocusHandle {
        &self.focus_handle
    }

    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.content = text.into();
        self.by_hand = false;
        let end = self.content.len();
        self.selected_range = end..end;
        self.marked_range = None;
        self.goal_x = None;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    pub fn set_placeholder(&mut self, placeholder: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.placeholder = placeholder.into();
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.set_text("", cx);
    }

    /// Where the selection was made from, and where the cursor is now: the same for no selection.
    pub fn selection(&self) -> (usize, usize) {
        if self.selection_reversed {
            (self.selected_range.end, self.selected_range.start)
        } else {
            (self.selected_range.start, self.selected_range.end)
        }
    }

    pub fn cursor(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    /// Puts text in at the cursor, in place of what is selected.
    pub fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        let range = self.selected_range.clone();
        self.replace(range, text, cx);
    }

    /// Replaces a byte range, and puts the cursor after it.
    pub fn replace(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        let text = if self.multiline { text.to_string() } else { text.replace(['\r', '\n'], " ") };
        let mut text = text;
        if let Some(max) = self.max_len {
            let room = max.saturating_sub(self.content.chars().count() - self.content[range.clone()].chars().count());
            if text.chars().count() > room {
                text = text.chars().take(room).collect();
            }
        }
        self.content.replace_range(range.clone(), &text);
        self.by_hand = true;
        let at = range.start + text.len();
        self.selected_range = at..at;
        self.selection_reversed = false;
        self.marked_range = None;
        self.goal_x = None;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    pub fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus_handle, cx);
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        cx.notify()
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        cx.notify()
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content.grapheme_indices(true).rev().find_map(|(idx, _)| (idx < offset).then_some(idx)).unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content.grapheme_indices(true).find_map(|(idx, _)| (idx > offset).then_some(idx)).unwrap_or(self.content.len())
    }

    fn previous_word(&self, offset: usize) -> usize {
        let mut at = offset;
        let before: Vec<(usize, &str)> = self.content[..offset].split_word_bound_indices().collect();
        for (idx, word) in before.iter().rev() {
            at = *idx;
            if !word.trim().is_empty() {
                break;
            }
        }
        at
    }

    fn next_word(&self, offset: usize) -> usize {
        let mut at = offset;
        for (idx, word) in self.content[offset..].split_word_bound_indices() {
            at = offset + idx + word.len();
            if !word.trim().is_empty() {
                break;
            }
        }
        at
    }

    fn line_start(&self, offset: usize) -> usize {
        self.content[..offset].rfind('\n').map(|i| i + 1).unwrap_or(0)
    }

    fn line_end(&self, offset: usize) -> usize {
        self.content[offset..].find('\n').map(|i| offset + i).unwrap_or(self.content.len())
    }

    /// Where a byte is drawn, from the top left of the field.
    fn position_of(&self, offset: usize) -> Option<Point<Pixels>> {
        let layout = self.layout.as_ref().filter(|l| l.for_content)?;
        let line = layout.starts.iter().rposition(|s| *s <= offset)?;
        let local = offset - layout.starts[line];
        let at = layout.lines[line].position_for_index(local, layout.line_height)?;
        Some(point(at.x, at.y + layout.tops[line]))
    }

    /// The byte nearest a point given from the top left of the field.
    fn offset_at(&self, at: Point<Pixels>) -> usize {
        let Some(layout) = self.layout.as_ref().filter(|l| l.for_content) else { return 0 };
        let mut line = 0;
        for (i, top) in layout.tops.iter().enumerate() {
            if at.y >= *top {
                line = i;
            }
        }
        let local = point(at.x.max(px(0.)), (at.y - layout.tops[line]).max(px(0.)));
        let index = match layout.lines[line].closest_index_for_position(local, layout.line_height) {
            Ok(i) | Err(i) => i,
        };
        (layout.starts[line] + index).min(self.content.len())
    }

    fn vertical(&mut self, down: bool, select: bool, cx: &mut Context<Self>) {
        let cursor = self.cursor();
        let Some(here) = self.position_of(cursor) else {
            if down {
                cx.emit(InputEvent::DownAtBottom)
            } else {
                cx.emit(InputEvent::UpAtTop)
            }
            return;
        };
        let line_height = self.layout.as_ref().map(|l| l.line_height).unwrap_or(px(20.));
        let x = *self.goal_x.get_or_insert(here.x);
        let y = if down { here.y + line_height * 1.5 } else { here.y - line_height * 0.5 };
        let total = self.layout.as_ref().map(|l| l.bounds.size.height).unwrap_or_default();
        if y < px(0.) || y >= total {
            if down {
                cx.emit(InputEvent::DownAtBottom)
            } else {
                cx.emit(InputEvent::UpAtTop)
            }
            return;
        }
        let target = self.offset_at(point(x, y));
        let goal = self.goal_x;
        if select {
            self.select_to(target, cx)
        } else {
            self.move_to(target, cx)
        }
        self.goal_x = goal;
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor());
            self.select_to(prev, cx)
        }
        self.insert("", cx)
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor());
            self.select_to(next, cx)
        }
        self.insert("", cx)
    }

    fn delete_word_left(&mut self, _: &DeleteWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_word(self.cursor());
            self.select_to(prev, cx)
        }
        self.insert("", cx)
    }

    fn delete_word_right(&mut self, _: &DeleteWordRight, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_word(self.cursor());
            self.select_to(next, cx)
        }
        self.insert("", cx)
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor()), cx);
        } else {
            self.move_to(self.selected_range.start, cx)
        }
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), cx);
        } else {
            self.move_to(self.selected_range.end, cx)
        }
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if self.picking {
            return cx.emit(InputEvent::Pick(Pick::Up));
        }
        self.vertical(false, false, cx)
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if self.picking {
            return cx.emit(InputEvent::Pick(Pick::Down));
        }
        self.vertical(true, false, cx)
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(false, true, cx)
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(true, true, cx)
    }

    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.previous_word(self.cursor()), cx)
    }

    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.next_word(self.cursor()), cx)
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor()), cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor()), cx);
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_word(self.cursor()), cx);
    }

    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_word(self.cursor()), cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.select_all_text(cx)
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.line_start(self.cursor()), cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.line_end(self.cursor()), cx);
    }

    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.line_start(self.cursor()), cx);
    }

    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.line_end(self.cursor()), cx);
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        if let Some(text) = item.text() {
            let text = text.replace("\r\n", "\n");
            self.insert(&text, cx);
        } else if item.entries().iter().any(|e| matches!(e, gpui::ClipboardEntry::Image(_) | gpui::ClipboardEntry::ExternalPaths(_))) {
            cx.emit(InputEvent::PastedImage);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() && !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(self.content[self.selected_range.clone()].to_string()));
        } else {
            // Nothing picked in here: what is picked in the messages is copied.
            cx.propagate();
        }
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() && !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(self.content[self.selected_range.clone()].to_string()));
            self.insert("", cx)
        }
    }

    fn enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        if self.picking {
            cx.emit(InputEvent::Pick(Pick::Take));
        } else if self.multiline && self.enter_is_newline {
            self.insert("\n", cx);
        } else {
            cx.emit(InputEvent::Submit);
        }
    }

    fn newline(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        if self.picking {
            cx.emit(InputEvent::Pick(Pick::Take));
        } else if self.multiline {
            self.insert("\n", cx);
        } else {
            cx.emit(InputEvent::Submit);
        }
    }

    fn escape(&mut self, _: &Escape, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(if self.picking { InputEvent::Pick(Pick::Close) } else { InputEvent::Escape });
    }

    fn tab(&mut self, _: &Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking {
            return cx.emit(InputEvent::Pick(Pick::Take));
        }
        cx.emit(InputEvent::Tab);
        cx.propagate();
        let _ = window;
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        window.focus(&self.focus_handle, cx);
        self.is_selecting = true;
        let at = self.local_offset(event.position);
        if event.click_count >= 3 {
            let start = self.line_start(at);
            let end = self.line_end(at);
            self.selected_range = start..end;
            cx.notify();
        } else if event.click_count == 2 {
            let start = self.previous_word(self.next_boundary(at).min(self.content.len()));
            let end = self.next_word(start);
            self.selected_range = start..end;
            cx.notify();
        } else if event.modifiers.shift {
            self.select_to(at, cx);
        } else {
            self.move_to(at, cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            let at = self.local_offset(event.position);
            self.select_to(at, cx);
        }
    }

    fn local_offset(&self, position: Point<Pixels>) -> usize {
        let Some(layout) = self.layout.as_ref() else { return 0 };
        self.offset_at(point(position.x - layout.bounds.left(), position.y - layout.bounds.top()))
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    /// What is drawn: dots for a password.
    fn shown(&self) -> String {
        if self.masked {
            "•".repeat(self.content.chars().count())
        } else {
            self.content.clone()
        }
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(&mut self, range_utf16: Range<usize>, actual_range: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.range_to_utf16(&self.selected_range), reversed: self.selection_reversed })
    }

    fn set_selected_text_range(&mut self, range_utf16: Range<usize>, _: &mut Window, cx: &mut Context<Self>) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        cx.notify();
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        cx.notify();
    }

    fn replace_text_in_range(&mut self, range_utf16: Option<Range<usize>>, new_text: &str, _: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        let range = range_utf16.as_ref().map(|r| self.range_from_utf16(r)).or(self.marked_range.clone()).unwrap_or(self.selected_range.clone());
        self.replace(range, new_text, cx);
    }

    fn replace_and_mark_text_in_range(&mut self, range_utf16: Option<Range<usize>>, new_text: &str, new_selected_range_utf16: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        let range = range_utf16.as_ref().map(|r| self.range_from_utf16(r)).or(self.marked_range.clone()).unwrap_or(self.selected_range.clone());
        self.content.replace_range(range.clone(), new_text);
        self.by_hand = true;
        self.marked_range = if new_text.is_empty() { None } else { Some(range.start..range.start + new_text.len()) };
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| self.range_from_utf16(&(insertion_start_utf16 + selected.start.min(inserted_length_utf16)..insertion_start_utf16 + selected.end.min(inserted_length_utf16))))
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn bounds_for_range(&mut self, range_utf16: Range<usize>, bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        let start = self.position_of(range.start)?;
        let end = self.position_of(range.end)?;
        let line_height = self.layout.as_ref()?.line_height;
        Some(Bounds::from_corners(point(bounds.left() + start.x, bounds.top() + start.y), point(bounds.left() + end.x, bounds.top() + end.y + line_height)))
    }

    fn character_index_for_point(&mut self, at: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let layout = self.layout.as_ref()?;
        let local = point(at.x - layout.bounds.left(), at.y - layout.bounds.top());
        Some(self.offset_to_utf16(self.offset_at(local)))
    }
}

struct TextElement {
    input: Entity<TextInput>,
    colour: Hsla,
    muted: Hsla,
    cursor_colour: Hsla,
    selection_colour: Hsla,
}

struct Prepaint {
    layout: Option<Layout>,
    cursor: Option<PaintQuad>,
    /// Behind the names mentioned.
    tags_behind: Vec<PaintQuad>,
    selections: Vec<PaintQuad>,
    /// Other people's selections and carets, and where each name goes.
    others: Vec<PaintQuad>,
    tags: Vec<(Point<Pixels>, Hsla, SharedString)>,
}

fn runs_for(text: &str, marked: Option<&Range<usize>>, tags: &[(Range<usize>, Hsla)], colour: Hsla, window: &Window) -> Vec<TextRun> {
    let style = window.text_style();
    let mut cuts = vec![0, text.len()];
    cuts.extend(marked.into_iter().chain(tags.iter().map(|(r, _)| r)).flat_map(|r| [r.start, r.end]).filter(|at| text.is_char_boundary(*at)));
    cuts.sort_unstable();
    cuts.dedup();
    let covers = |r: &Range<usize>, a: usize, b: usize| r.start <= a && b <= r.end;
    let run = |a: usize, b: usize| {
        let colour = tags.iter().find(|(r, _)| covers(r, a, b)).map_or(colour, |(_, ink)| *ink);
        let underline = marked.filter(|m| covers(m, a, b)).map(|_| UnderlineStyle { color: Some(colour), thickness: px(1.0), wavy: false });
        TextRun { len: b - a, font: style.font(), color: colour, background_color: None, underline, strikethrough: None }
    };
    if text.is_empty() {
        return vec![run(0, 0)];
    }
    cuts.windows(2).map(|w| run(w[0], w[1])).collect()
}

/// Shapes the text, a hard line at a time, wrapped at the width.
fn shape(text: &str, colour: Hsla, marked: Option<&Range<usize>>, tags: &[(Range<usize>, Tag)], width: Option<Pixels>, window: &Window) -> (Vec<WrappedLine>, Vec<usize>, Vec<Pixels>, Pixels) {
    let style = window.text_style();
    let font_size = style.font_size.to_pixels(window.rem_size());
    let line_height = window.line_height();
    let mut lines = Vec::new();
    let mut starts = Vec::new();
    let mut tops = Vec::new();
    let mut top = px(0.);
    let mut start = 0;
    for part in text.split('\n') {
        let local = |r: &Range<usize>| {
            let (s, e) = (r.start.max(start), r.end.min(start + part.len()));
            (s < e).then(|| s - start..e - start)
        };
        let local_tags: Vec<(Range<usize>, Hsla)> = tags.iter().filter_map(|(r, tag)| Some((local(r)?, tag.ink))).collect();
        let runs = runs_for(part, marked.and_then(local).as_ref(), &local_tags, colour, window);
        let shaped = window.text_system().shape_text(SharedString::from(part.to_string()), font_size, &runs, width, None).ok().and_then(|mut v| (!v.is_empty()).then(|| v.remove(0)));
        let Some(line) = shaped else { break };
        let height = line.size(line_height).height.max(line_height);
        starts.push(start);
        tops.push(top);
        top += height;
        lines.push(line);
        start += part.len() + 1;
    }
    (lines, starts, tops, top.max(line_height))
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let input = self.input.read(cx);
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        if !input.multiline {
            style.size.height = window.line_height().into();
            return (window.request_layout(style, [], cx), ());
        }
        let text = if input.content.is_empty() { input.placeholder.to_string() } else { input.shown() };
        let most = input.max_lines;
        let colour = self.colour;
        let layout_id = window.request_measured_layout(style, move |known: Size<Option<Pixels>>, available: Size<AvailableSpace>, window: &mut Window, _cx: &mut App| {
            let width = known.width.or(match available.width {
                AvailableSpace::Definite(w) => Some(w),
                _ => None,
            });
            let (_, _, _, height) = shape(&text, colour, None, &[], width, window);
            let cap = window.line_height() * most as f32;
            size(width.unwrap_or(px(0.)), height.min(cap))
        });
        (layout_id, ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> Prepaint {
        let input = self.input.read(cx);
        let for_content = !input.content.is_empty();
        let (text, colour) = if for_content { (input.shown(), self.colour) } else { (input.placeholder.to_string(), self.muted) };
        let wrap = if input.multiline { Some(bounds.size.width) } else { None };
        let marked = if input.masked { None } else { input.marked_range.clone() };
        let tags: &[(Range<usize>, Tag)] = if for_content && !input.masked { &input.tags } else { &[] };
        let (lines, starts, tops, _) = shape(&text, colour, marked.as_ref(), tags, wrap, window);
        let line_height = window.line_height();
        let layout = Layout { lines, starts, tops, bounds, line_height, for_content };
        // Positions come from the layout just made, so a masked field maps bytes of dots.
        let map = |offset: usize| -> usize {
            if input.masked {
                input.content[..offset.min(input.content.len())].chars().count() * '•'.len_utf8()
            } else {
                offset
            }
        };
        let position = |offset: usize| -> Option<Point<Pixels>> {
            if !for_content {
                return Some(point(px(0.), px(0.)));
            }
            let offset = map(offset);
            let line = layout.starts.iter().rposition(|s| *s <= offset)?;
            let at = layout.lines[line].position_for_index(offset - layout.starts[line], line_height)?;
            Some(point(at.x, at.y + layout.tops[line]))
        };
        let origin = bounds.origin;
        let range = input.selected_range.clone();
        let mut selections = Vec::new();
        let mut cursor = None;
        if range.is_empty() {
            if let Some(at) = position(input.cursor()) {
                cursor = Some(fill(Bounds::new(point(origin.x + at.x, origin.y + at.y), size(px(1.5), line_height)), self.cursor_colour));
            }
        } else if let (Some(a), Some(b)) = (position(range.start), position(range.end)) {
            if a.y == b.y {
                selections.push(fill(Bounds::from_corners(point(origin.x + a.x, origin.y + a.y), point(origin.x + b.x, origin.y + b.y + line_height)), self.selection_colour));
            } else {
                let right = origin.x + bounds.size.width;
                selections.push(fill(Bounds::from_corners(point(origin.x + a.x, origin.y + a.y), point(right, origin.y + a.y + line_height)), self.selection_colour));
                if b.y > a.y + line_height {
                    selections.push(fill(Bounds::from_corners(point(origin.x, origin.y + a.y + line_height), point(right, origin.y + b.y)), self.selection_colour));
                }
                selections.push(fill(Bounds::from_corners(point(origin.x, origin.y + b.y), point(origin.x + b.x, origin.y + b.y + line_height)), self.selection_colour));
            }
        }
        // A little wider than the words, which keep the width they have as plain text.
        let tags_behind = tags
            .iter()
            .filter(|(r, _)| r.end <= input.content.len())
            .flat_map(|(r, tag)| tag_boxes(r, 1, px(0.), bounds.size.width, line_height, position).into_iter().map(|b| tag_quad((b + origin).dilate(px(1.)), tag, 4.)))
            .collect();
        let mut others = Vec::new();
        let mut tags = Vec::new();
        if for_content && !input.masked {
            let len = input.content.len();
            let fix = |o: usize| -> usize {
                let mut o = o.min(len);
                while !input.content.is_char_boundary(o) {
                    o -= 1;
                }
                o
            };
            for other in &input.others {
                let (s, e) = (fix(other.start.min(other.end)), fix(other.start.max(other.end)));
                let (Some(a), Some(b)) = (position(s), position(e)) else { continue };
                let soft = other.colour.opacity(0.22);
                if s != e {
                    if a.y == b.y {
                        others.push(fill(Bounds::from_corners(point(origin.x + a.x, origin.y + a.y), point(origin.x + b.x, origin.y + b.y + line_height)), soft));
                    } else {
                        let right = origin.x + bounds.size.width;
                        others.push(fill(Bounds::from_corners(point(origin.x + a.x, origin.y + a.y), point(right, origin.y + a.y + line_height)), soft));
                        if b.y > a.y + line_height {
                            others.push(fill(Bounds::from_corners(point(origin.x, origin.y + a.y + line_height), point(right, origin.y + b.y)), soft));
                        }
                        others.push(fill(Bounds::from_corners(point(origin.x, origin.y + b.y), point(origin.x + b.x, origin.y + b.y + line_height)), soft));
                    }
                }
                // The caret is where they are: the end they moved last, as they sent it.
                let at = if other.start <= other.end { b } else { a };
                let caret = point(origin.x + at.x, origin.y + at.y);
                others.push(fill(Bounds::new(caret, size(px(2.), line_height)), other.colour));
                tags.push((caret, other.colour, other.name.clone()));
            }
        }
        Prepaint { layout: Some(layout), cursor, tags_behind, selections, others, tags }
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), prepaint: &mut Prepaint, window: &mut Window, cx: &mut App) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(&focus_handle, ElementInputHandler::new(bounds, self.input.clone()), cx);
        let focused = focus_handle.is_focused(window);
        for quad in prepaint.tags_behind.drain(..) {
            window.paint_quad(quad);
        }
        if focused {
            for quad in prepaint.selections.drain(..) {
                window.paint_quad(quad);
            }
        }
        let layout = prepaint.layout.take().unwrap();
        for quad in prepaint.others.drain(..) {
            window.paint_quad(quad);
        }
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            for (line, top) in layout.lines.iter().zip(layout.tops.iter()) {
                let _ = line.paint(point(bounds.left(), bounds.top() + *top), layout.line_height, TextAlign::Left, None, window, cx);
            }
        });
        // Each name in a small flag on top of its caret.
        for (at, colour, name) in prepaint.tags.drain(..) {
            let size_px = px(11.);
            let style = window.text_style();
            let run = TextRun { len: name.len(), font: style.font(), color: gpui::white(), background_color: None, underline: None, strikethrough: None };
            let line = window.text_system().shape_line(name, size_px, &[run], None);
            let (w, h) = (line.width + px(8.), px(15.));
            let origin = point(at.x, at.y - h);
            window.paint_quad(fill(Bounds::new(origin, size(w, h)), colour).corner_radii(gpui::Corners { top_left: px(4.), top_right: px(4.), bottom_right: px(4.), bottom_left: px(0.) }));
            let _ = line.paint(point(origin.x + px(4.), origin.y), h, TextAlign::Left, None, window, cx);
        }
        if focused {
            if let Some(cursor) = prepaint.cursor.take() {
                window.paint_quad(cursor);
            }
        }
        self.input.update(cx, |input, _| {
            // A masked field's layout is of dots: clicks map back through counting characters.
            input.layout = Some(layout);
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let _ = window;
        div()
            .flex()
            .w_full()
            .key_context("TextInput")
            .track_focus(&self.focus_handle(cx))
            .cursor(if self.disabled { CursorStyle::Arrow } else { CursorStyle::IBeam })
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::escape))
            .on_action(cx.listener(Self::tab))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .child(TextElement { input: cx.entity(), colour: t.text_primary, muted: t.text_muted, cursor_colour: t.accent_text, selection_colour: t.accent.opacity(0.3) })
    }
}

/// Gives a field the keys.
pub fn focus(input: &Entity<TextInput>, window: &mut Window, cx: &mut App) {
    let handle = input.read(cx).focus_handle.clone();
    window.focus(&handle, cx);
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
