//! A text field: one line, or many that wrap, as the composer. It speaks to the system's input
//! methods, so accents, emoji pickers and other scripts work.

use std::ops::Range;

use gpui::{
    actions, anchored, deferred, div, fill, point, prelude::*, px, relative, size, App, AvailableSpace, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, Hsla, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad,
    Pixels, Point, ScrollWheelEvent, SharedString, Size, Style, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::mentions::{tag_boxes, tag_quad};
use crate::theme::{theme, Tag, SANS};
use crate::widgets::history::{difference, Change, History};

/// The room round the words of a page.
const PAGE_INSET: (f32, f32) = (20., 16.);
/// What Tab puts in on a page.
const INDENT: &str = "  ";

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
        Top,
        Bottom,
        SelectTop,
        SelectBottom,
        PageUp,
        PageDown,
        SelectPageUp,
        SelectPageDown,
        Undo,
        Redo,
        Outdent,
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
        KeyBinding::new("shift-tab", Outdent, c),
        KeyBinding::new("ctrl-home", Top, c),
        KeyBinding::new("ctrl-end", Bottom, c),
        KeyBinding::new("ctrl-shift-home", SelectTop, c),
        KeyBinding::new("ctrl-shift-end", SelectBottom, c),
        KeyBinding::new("pageup", PageUp, c),
        KeyBinding::new("pagedown", PageDown, c),
        KeyBinding::new("shift-pageup", SelectPageUp, c),
        KeyBinding::new("shift-pagedown", SelectPageDown, c),
        KeyBinding::new(crate::secondary!("z"), Undo, c),
        KeyBinding::new(crate::secondary!("shift-z"), Redo, c),
        KeyBinding::new(crate::secondary!("y"), Redo, c),
        KeyBinding::new("shift-delete", Cut, c),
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
        KeyBinding::new("cmd-up", Top, c),
        KeyBinding::new("cmd-down", Bottom, c),
        KeyBinding::new("cmd-shift-up", SelectTop, c),
        KeyBinding::new("cmd-shift-down", SelectBottom, c),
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
    /// A page scrolled, by the wheel or after the cursor.
    Scrolled,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pick {
    Up,
    Down,
    Take,
    Close,
}

/// How much a drag picks at a time: what one click, two and three pick.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Unit {
    Letter,
    Word,
    Line,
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
    /// A page to write on, as a note: it fills the room it is given and scrolls in it, Enter
    /// starts a new line and Tab indents.
    pub page: bool,
    /// Shown as dots.
    pub masked: bool,
    pub max_len: Option<usize>,
    /// The most lines tall it grows before it scrolls.
    pub max_lines: usize,
    layout: Option<Layout>,
    /// How far the text is scrolled in the field.
    scroll: Point<Pixels>,
    /// The cursor moved: the next time it is drawn, it is scrolled into sight.
    follow: bool,
    /// Where a long line wraps, the cursor is at the end of the row above, not the start of the next.
    upstream: bool,
    history: History,
    is_selecting: bool,
    /// What the drag under way started on, and how much it picks at a time.
    grabbed: (Range<usize>, Unit),
    /// Where the pointer is in that drag.
    drag_at: Point<Pixels>,
    /// The menu of a right click, and where it is.
    menu: Option<Point<Pixels>>,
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
    /// The part of the window the words show in.
    view: Bounds<Pixels>,
    /// Where the top left of the text is in the window, which is out of sight once it is scrolled.
    origin: Point<Pixels>,
    /// How big all of the text is.
    total: Size<Pixels>,
    line_height: Pixels,
    /// What was shaped: the placeholder, when there was no text.
    for_content: bool,
}

impl Layout {
    /// Where a byte of what is shown is drawn, from the top left of the text. A byte where a line
    /// wraps is the start of the next row, unless `upstream`.
    fn place(&self, offset: usize, upstream: bool) -> Option<Point<Pixels>> {
        if !self.for_content {
            return Some(point(px(0.), px(0.)));
        }
        let line = self.starts.iter().rposition(|s| *s <= offset)?;
        let local = offset - self.starts[line];
        let at = self.lines[line].position_for_index(local, self.line_height)?;
        let top = self.tops[line];
        if !upstream && local > 0 && self.lines[line].position_for_index(local + 1, self.line_height).is_some_and(|next| next.y > at.y) {
            return Some(point(px(0.), at.y + self.line_height + top));
        }
        Some(point(at.x, at.y + top))
    }

    /// The byte of what is shown nearest to a point from the top left of the text, and whether it
    /// is the end of a row that wraps.
    fn hit(&self, at: Point<Pixels>) -> (usize, bool) {
        if !self.for_content {
            return (0, false);
        }
        let y = at.y.min(self.total.height - px(1.)).max(px(0.));
        let line = self.tops.iter().rposition(|top| y >= *top).unwrap_or(0);
        let (Some(words), Some(top)) = (self.lines.get(line), self.tops.get(line)) else { return (0, false) };
        let index = match words.closest_index_for_position(point(at.x.max(px(0.)), y - *top), self.line_height) {
            Ok(i) | Err(i) => i,
        };
        let offset = self.starts[line] + index;
        (offset, self.place(offset, false).is_some_and(|p| p.y > y))
    }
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
            page: false,
            masked: false,
            max_len: None,
            max_lines: 12,
            layout: None,
            scroll: point(px(0.), px(0.)),
            follow: false,
            upstream: false,
            history: History::default(),
            is_selecting: false,
            grabbed: (0..0, Unit::Letter),
            drag_at: point(px(0.), px(0.)),
            menu: None,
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
        self.history.clear();
        let end = self.content.len();
        self.selected_range = end..end;
        self.selection_reversed = false;
        self.marked_range = None;
        self.moved();
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    /// Opens a text to read and write on, from its top.
    pub fn open_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.set_text(text, cx);
        self.scroll = point(px(0.), px(0.));
        self.follow = false;
    }

    /// Takes in the text as others have it now. The cursor stays by the words it was at, and what
    /// was written here can still be taken back.
    pub fn take_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let (range, added) = difference(&self.content, text);
        if range.is_empty() && added.is_empty() {
            return;
        }
        let moved = |o: usize| if o >= range.end && (o > range.start || !range.is_empty()) { o - range.len() + added.len() } else { o.min(range.start) };
        self.selected_range = moved(self.selected_range.start)..moved(self.selected_range.end);
        self.grabbed.0 = moved(self.grabbed.0.start)..moved(self.grabbed.0.end);
        self.marked_range = None;
        self.goal_x = None;
        self.by_hand = false;
        self.history.others_changed(range, added.len());
        self.content = text.to_string();
        cx.notify();
    }

    /// The cursor is somewhere new, and has to be in sight.
    fn moved(&mut self) {
        self.goal_x = None;
        self.upstream = false;
        self.follow = true;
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
        self.note_change(&range, &text);
        self.content.replace_range(range.clone(), &text);
        self.by_hand = true;
        let at = range.start + text.len();
        self.selected_range = at..at;
        self.selection_reversed = false;
        self.marked_range = None;
        self.menu = None;
        self.moved();
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    /// Takes down a change about to be made, so it can be taken back. Not of a password.
    fn note_change(&mut self, range: &Range<usize>, text: &str) {
        if !self.masked {
            let before = self.selection();
            let again = self.marked_range.as_ref() == Some(range);
            self.history.add(range.start, &self.content[range.clone()], text, before, again);
        }
    }

    fn make(&mut self, change: Option<Change>, cx: &mut Context<Self>) {
        let Some(change) = change.filter(|c| self.content.get(c.range.clone()).is_some()) else { return };
        self.content.replace_range(change.range, &change.text);
        let (from, to) = change.select;
        self.selected_range = from.min(to)..from.max(to);
        self.selection_reversed = to < from;
        self.marked_range = None;
        self.by_hand = true;
        self.moved();
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if !self.disabled {
            let change = self.history.undo();
            self.make(change, cx);
        }
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if !self.disabled {
            let change = self.history.redo();
            self.make(change, cx);
        }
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
        self.history.pause();
        self.moved();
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
        self.history.pause();
        self.moved();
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

    /// A byte of the text as a byte of what is drawn, which for a password is dots.
    fn shown_at(&self, offset: usize) -> usize {
        if self.masked {
            self.content[..offset.min(self.content.len())].chars().count() * '•'.len_utf8()
        } else {
            offset
        }
    }

    /// Where a byte is drawn, from the top left of the text.
    fn position_of(&self, offset: usize) -> Option<Point<Pixels>> {
        self.layout.as_ref().filter(|l| l.for_content)?.place(self.shown_at(offset), self.upstream)
    }

    /// The byte nearest a point given from the top left of the text, and whether it is the end of a
    /// row that wraps.
    fn offset_at(&self, at: Point<Pixels>) -> (usize, bool) {
        let Some(layout) = self.layout.as_ref() else { return (0, false) };
        let (shown, upstream) = layout.hit(at);
        let mut offset = if self.masked { self.content.char_indices().nth(shown / '•'.len_utf8()).map_or(self.content.len(), |(i, _)| i) } else { shown.min(self.content.len()) };
        while !self.content.is_char_boundary(offset) {
            offset -= 1;
        }
        (offset, upstream)
    }

    fn go(&mut self, to: usize, upstream: bool, select: bool, cx: &mut Context<Self>) {
        if select {
            self.select_to(to, cx)
        } else {
            self.move_to(to, cx)
        }
        self.upstream = upstream;
    }

    /// Up or down by this many rows.
    fn vertical(&mut self, rows: f32, select: bool, cx: &mut Context<Self>) {
        let down = rows > 0.;
        let here = self.position_of(self.cursor());
        let (line_height, total) = self.layout.as_ref().map(|l| (l.line_height, l.total.height)).unwrap_or((px(20.), px(0.)));
        let x = self.goal_x.or(here.map(|h| h.x)).unwrap_or_default();
        let y = here.map(|h| h.y + line_height * (rows + 0.5)).filter(|y| *y >= px(0.) && *y < total);
        match y {
            Some(y) => {
                let (to, upstream) = self.offset_at(point(x, y));
                self.go(to, upstream, select, cx);
            }
            // Past the first row or the last: to the very end, or whoever holds the field takes it.
            None if self.page || select => self.go(if down { self.content.len() } else { 0 }, false, select, cx),
            None => return cx.emit(if down { InputEvent::DownAtBottom } else { InputEvent::UpAtTop }),
        }
        self.goal_x = Some(x);
    }

    /// The start or the end of the row the cursor is in, as it is wrapped.
    fn row_end(&mut self, end: bool, select: bool, cx: &mut Context<Self>) {
        let half = self.layout.as_ref().map(|l| l.line_height * 0.5).unwrap_or_default();
        let (to, upstream) = match self.position_of(self.cursor()) {
            Some(here) => self.offset_at(point(if end { px(1_000_000.) } else { px(0.) }, here.y + half)),
            None if end => (self.line_end(self.cursor()), false),
            None => (self.line_start(self.cursor()), false),
        };
        self.go(to, upstream, select, cx);
    }

    fn by_page(&mut self, down: bool, select: bool, cx: &mut Context<Self>) {
        if !self.page {
            return cx.propagate();
        }
        let rows = self.layout.as_ref().map(|l| (l.view.size.height / l.line_height).floor() - 1.).unwrap_or(1.).max(1.);
        self.vertical(if down { rows } else { -rows }, select, cx);
    }

    fn page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.by_page(false, false, cx)
    }

    fn page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.by_page(true, false, cx)
    }

    fn select_page_up(&mut self, _: &SelectPageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.by_page(false, true, cx)
    }

    fn select_page_down(&mut self, _: &SelectPageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.by_page(true, true, cx)
    }

    fn top(&mut self, _: &Top, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx)
    }

    fn bottom(&mut self, _: &Bottom, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), cx)
    }

    fn select_top(&mut self, _: &SelectTop, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(0, cx)
    }

    fn select_bottom(&mut self, _: &SelectBottom, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.content.len(), cx)
    }

    /// Takes out what is selected, or with nothing selected, what is between the cursor and `to`.
    fn rub_out(&mut self, to: usize, cx: &mut Context<Self>) {
        let at = self.cursor();
        let range = if self.selected_range.is_empty() { at.min(to)..at.max(to) } else { self.selected_range.clone() };
        self.replace(range, "", cx)
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        self.rub_out(self.previous_boundary(self.cursor()), cx)
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.rub_out(self.next_boundary(self.cursor()), cx)
    }

    fn delete_word_left(&mut self, _: &DeleteWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.rub_out(self.previous_word(self.cursor()), cx)
    }

    fn delete_word_right(&mut self, _: &DeleteWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.rub_out(self.next_word(self.cursor()), cx)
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
        self.vertical(-1., false, cx)
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if self.picking {
            return cx.emit(InputEvent::Pick(Pick::Down));
        }
        self.vertical(1., false, cx)
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-1., true, cx)
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(1., true, cx)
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
        self.row_end(false, false, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.row_end(true, false, cx);
    }

    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        self.row_end(false, true, cx);
    }

    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.row_end(true, true, cx);
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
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
        if !self.selected_range.is_empty() && !self.masked && !self.disabled {
            cx.write_to_clipboard(ClipboardItem::new_string(self.content[self.selected_range.clone()].to_string()));
            self.insert("", cx)
        }
    }

    fn enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        if self.picking {
            cx.emit(InputEvent::Pick(Pick::Take));
        } else if self.page {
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
        if self.menu.take().is_some() {
            return cx.notify();
        }
        cx.emit(if self.picking { InputEvent::Pick(Pick::Close) } else { InputEvent::Escape });
    }

    fn tab(&mut self, _: &Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking {
            return cx.emit(InputEvent::Pick(Pick::Take));
        }
        if self.page {
            if self.content[self.selected_range.clone()].contains('\n') {
                self.indent_lines(false, cx);
            } else {
                self.insert(INDENT, cx);
            }
            return;
        }
        cx.emit(InputEvent::Tab);
        cx.propagate();
        let _ = window;
    }

    fn outdent(&mut self, _: &Outdent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.page {
            return cx.propagate();
        }
        self.indent_lines(true, cx);
    }

    /// Moves the lines that are selected, or the one the cursor is in, a step in or out.
    fn indent_lines(&mut self, out: bool, cx: &mut Context<Self>) {
        let picked = self.selected_range.clone();
        let lines = self.line_start(picked.start)..self.line_end(picked.end);
        let old = &self.content[lines.clone()];
        let moved: Vec<String> = old
            .split('\n')
            .map(|line| match out {
                true => line.strip_prefix(INDENT).or(line.strip_prefix('\t')).or(line.strip_prefix(' ')).unwrap_or(line).to_string(),
                false if line.is_empty() => String::new(),
                false => format!("{INDENT}{line}"),
            })
            .collect();
        let new = moved.join("\n");
        if new == old {
            return;
        }
        let shorter = old.len().saturating_sub(new.len());
        self.replace(lines.clone(), &new, cx);
        self.selected_range = if picked.is_empty() {
            let at = picked.start.saturating_sub(shorter).max(lines.start);
            at..at
        } else {
            lines.start..(lines.start + new.len()).min(self.content.len())
        };
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        window.focus(&self.focus_handle, cx);
        self.menu = None;
        self.is_selecting = true;
        self.drag_at = event.position;
        let (at, upstream) = self.local_offset(event.position);
        if event.modifiers.shift && event.click_count == 1 {
            self.select_to(at, cx);
            let from = self.selection().0;
            self.grabbed = (from..from, Unit::Letter);
        } else {
            let unit = match event.click_count {
                0 | 1 => Unit::Letter,
                2 => Unit::Word,
                _ => Unit::Line,
            };
            let picked = self.unit_at(at, unit);
            self.move_to(picked.start, cx);
            self.selected_range = picked.clone();
            self.grabbed = (picked, unit);
        }
        self.upstream = upstream;
        // Held still past an edge, the text goes on scrolling under the pointer.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(40)).await;
            let on = this.update(cx, |this, cx| {
                if this.is_selecting && this.layout.as_ref().is_some_and(|l| !l.view.contains(&this.drag_at)) {
                    this.drag_to(this.drag_at, cx);
                }
                this.is_selecting
            });
            if !matches!(on, Ok(true)) {
                break;
            }
        })
        .detach();
    }

    /// A right click: the cursor goes there, unless it is on what is selected, and the menu opens.
    fn on_right_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if self.disabled {
            return;
        }
        window.focus(&self.focus_handle, cx);
        let (at, upstream) = self.local_offset(event.position);
        if self.selected_range.is_empty() || !(self.selected_range.start..=self.selected_range.end).contains(&at) {
            self.move_to(at, cx);
            self.upstream = upstream;
        }
        self.menu = Some(event.position);
        cx.notify();
    }

    /// The letter, word or line at a byte.
    fn unit_at(&self, at: usize, unit: Unit) -> Range<usize> {
        let line = self.line_start(at)..self.line_end(at);
        match unit {
            Unit::Letter => at..at,
            Unit::Line => line,
            Unit::Word => {
                let words = self.content[line.clone()].split_word_bound_indices().map(|(i, w)| line.start + i..line.start + i + w.len());
                words.take_while(|w| w.start <= at).last().unwrap_or(at..at)
            }
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    /// The pointer moved, anywhere in the window, in a drag that started here.
    fn on_drag(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        // Let go where the window did not hear it.
        if event.pressed_button != Some(MouseButton::Left) {
            self.is_selecting = false;
            return;
        }
        self.drag_at = event.position;
        self.drag_to(event.position, cx);
    }

    fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let (at, upstream) = self.local_offset(position);
        let (from, unit) = self.grabbed.clone();
        let to = self.unit_at(at, unit);
        let back = at < from.start;
        let picked = if back { to.start..from.end } else { from.start..to.end.max(from.end) };
        if picked == self.selected_range && back == self.selection_reversed {
            return;
        }
        self.selected_range = picked;
        self.selection_reversed = back;
        self.history.pause();
        self.moved();
        self.upstream = upstream;
        cx.notify();
    }

    fn on_wheel(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = self.layout.as_ref() else { return };
        let most = layout.total.height - layout.view.size.height;
        if !self.multiline || most < px(1.) {
            return;
        }
        let to = (self.scroll.y - event.delta.pixel_delta(layout.line_height).y).min(most).max(px(0.));
        if to != self.scroll.y {
            self.scroll.y = to;
            self.follow = false;
            cx.emit(InputEvent::Scrolled);
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// How far down its text a page is scrolled: 0 at the top, 1 at the end.
    pub fn scrolled_part(&self) -> f32 {
        let most = self.layout.as_ref().map(|l| l.total.height - l.view.size.height).unwrap_or_default();
        if most < px(1.) { 0. } else { (self.scroll.y / most).clamp(0., 1.) }
    }

    fn local_offset(&self, position: Point<Pixels>) -> (usize, bool) {
        let Some(layout) = self.layout.as_ref() else { return (0, false) };
        self.offset_at(position - layout.origin)
    }

    /// What a right click offers, as any text box of the system does.
    fn render_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let at = self.menu?;
        let t = theme(cx);
        let picked = !self.selected_range.is_empty() && !self.masked;
        let held = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" };
        let line = |label: &'static str, key: &'static str, on: bool| {
            let faint = t.text_muted.opacity(0.6);
            div()
                .id(label)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(28.))
                .h(px(32.))
                .px(px(10.))
                .rounded(px(8.))
                .text_color(if on { t.text_primary } else { faint })
                .when(on, |d| d.cursor_pointer().hover(|s| s.bg(t.hover())))
                .child(label)
                .child(div().text_size(px(12.)).text_color(if on { t.text_muted } else { faint }).child(format!("{held}{key}")))
        };
        let rule = || div().h(px(1.)).my(px(4.)).bg(t.border);
        let card = div()
            .id("text-menu")
            .occlude()
            .cursor(CursorStyle::Arrow)
            .min_w(px(190.))
            .flex()
            .flex_col()
            .p(px(5.))
            .rounded(px(12.))
            .bg(t.surface_1)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .font_family(SANS)
            .text_size(px(14.))
            .line_height(px(20.))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .child(line("Undo", "Z", self.history.can_undo()).on_click(cx.listener(|this, _, window, cx| this.from_menu(cx, |this, cx| this.undo(&Undo, window, cx)))))
            .child(rule())
            .child(line("Cut", "X", picked).on_click(cx.listener(|this, _, window, cx| this.from_menu(cx, |this, cx| this.cut(&Cut, window, cx)))))
            .child(line("Copy", "C", picked).on_click(cx.listener(|this, _, window, cx| this.from_menu(cx, |this, cx| this.copy(&Copy, window, cx)))))
            .child(line("Paste", "V", true).on_click(cx.listener(|this, _, window, cx| this.from_menu(cx, |this, cx| this.paste(&Paste, window, cx)))))
            .child(rule())
            .child(line("Select all", "A", !self.content.is_empty()).on_click(cx.listener(|this, _, _, cx| this.from_menu(cx, |this, cx| this.select_all_text(cx)))));
        Some(deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(card)).with_priority(3))
    }

    fn from_menu(&mut self, cx: &mut Context<Self>, act: impl FnOnce(&mut Self, &mut Context<Self>)) {
        self.menu = None;
        act(self, cx);
        cx.notify();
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
        self.note_change(&range, new_text);
        self.content.replace_range(range.clone(), new_text);
        self.by_hand = true;
        self.moved();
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

    fn bounds_for_range(&mut self, range_utf16: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        let start = self.position_of(range.start)?;
        let end = self.position_of(range.end)?;
        let layout = self.layout.as_ref()?;
        Some(Bounds::from_corners(layout.origin + start, layout.origin + end + point(px(0.), layout.line_height)))
    }

    fn character_index_for_point(&mut self, at: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        self.layout.as_ref()?;
        Some(self.offset_to_utf16(self.local_offset(at).0))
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
        if input.page {
            style.size.height = relative(1.).into();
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
        let inset = if input.page { point(px(PAGE_INSET.0), px(PAGE_INSET.1)) } else { point(px(0.), px(0.)) };
        let view = Bounds::new(bounds.origin + inset, size((bounds.size.width - inset.x * 2.).max(px(1.)), (bounds.size.height - inset.y * 2.).max(px(1.))));
        let wrap = if input.multiline { Some(view.size.width) } else { None };
        let marked = if input.masked { None } else { input.marked_range.clone() };
        let tags: &[(Range<usize>, Tag)] = if for_content && !input.masked { &input.tags } else { &[] };
        let (lines, starts, tops, height) = shape(&text, colour, marked.as_ref(), tags, wrap, window);
        let line_height = window.line_height();
        let width = lines.iter().map(|l| l.size(line_height).width).fold(px(0.), |a, b| a.max(b));
        let mut layout = Layout { lines, starts, tops, view, origin: view.origin, total: size(width, height), line_height, for_content };
        // As far as it was scrolled, and as little further as shows the cursor when that moved.
        let caret_width = px(2.);
        let scrolled = |from: Pixels, caret: Option<(Pixels, Pixels)>, room: Pixels, total: Pixels| -> Pixels {
            let mut at = from;
            if let Some((start, end)) = caret {
                at = at.min(start).max(end - room);
            }
            // Less than a pixel is only rounding.
            let most = total - room;
            if most < px(1.) { px(0.) } else { at.min(most).max(px(0.)) }
        };
        let caret = layout.place(input.shown_at(input.cursor()), input.upstream).filter(|_| input.follow);
        let scroll = point(
            if input.multiline { px(0.) } else { scrolled(input.scroll.x, caret.map(|c| (c.x, c.x + caret_width)), view.size.width, width + caret_width) },
            scrolled(input.scroll.y, caret.map(|c| (c.y, c.y + line_height)), view.size.height, height),
        );
        layout.origin = view.origin - scroll;
        let origin = layout.origin;
        // Positions come from the layout just made, so a masked field maps bytes of dots.
        let position = |offset: usize| layout.place(input.shown_at(offset), false);
        let range = input.selected_range.clone();
        let mut selections = Vec::new();
        let mut cursor = None;
        if range.is_empty() {
            if let Some(at) = layout.place(input.shown_at(input.cursor()), input.upstream) {
                // Spaces at the end of a row run on past the edge, and the cursor stops at it.
                let x = if input.multiline { at.x.min(view.size.width - px(1.5)) } else { at.x };
                cursor = Some(fill(Bounds::new(point(origin.x + x, origin.y + at.y), size(px(1.5), line_height)), self.cursor_colour));
            }
        } else if let (Some(a), Some(b)) = (position(range.start), position(range.end)) {
            if a.y == b.y {
                selections.push(fill(Bounds::from_corners(point(origin.x + a.x, origin.y + a.y), point(origin.x + b.x, origin.y + b.y + line_height)), self.selection_colour));
            } else {
                let right = origin.x + view.size.width;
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
            .flat_map(|(r, tag)| tag_boxes(r, 1, px(0.), view.size.width, line_height, position).into_iter().map(|b| tag_quad((b + origin).dilate(px(1.)), tag, 4.)))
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
                        let right = origin.x + view.size.width;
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
        self.input.update(cx, |input, cx| {
            if input.page && input.scroll.y != scroll.y {
                cx.emit(InputEvent::Scrolled);
            }
            input.scroll = scroll;
            input.follow = false;
        });
        Prepaint { layout: Some(layout), cursor, tags_behind, selections, others, tags }
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), prepaint: &mut Prepaint, window: &mut Window, cx: &mut App) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(&focus_handle, ElementInputHandler::new(bounds, self.input.clone()), cx);
        let focused = focus_handle.is_focused(window);
        if self.input.read(cx).is_selecting {
            let input = self.input.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx: &mut App| {
                if phase.bubble() && input.read(cx).is_selecting {
                    input.update(cx, |input, cx| input.on_drag(e, cx));
                }
            });
        }
        let layout = prepaint.layout.take().unwrap();
        // The marks round the words may stand out of a small field a little; on a page nothing does.
        let round = if self.input.read(cx).page { bounds } else { bounds.dilate(px(2.)) };
        window.with_content_mask(Some(gpui::ContentMask { bounds: round }), |window| {
            for quad in prepaint.tags_behind.drain(..) {
                window.paint_quad(quad);
            }
            if focused {
                for quad in prepaint.selections.drain(..) {
                    window.paint_quad(quad);
                }
            }
            for quad in prepaint.others.drain(..) {
                window.paint_quad(quad);
            }
            window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                for (line, top) in layout.lines.iter().zip(layout.tops.iter()) {
                    let top = layout.origin.y + *top;
                    if top > bounds.bottom() || top + line.size(layout.line_height).height < bounds.top() {
                        continue;
                    }
                    let _ = line.paint(point(layout.origin.x, top), layout.line_height, TextAlign::Left, None, window, cx);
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
        });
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
            .when(self.page, |d| d.h_full())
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
            .on_action(cx.listener(Self::outdent))
            .on_action(cx.listener(Self::top))
            .on_action(cx.listener(Self::bottom))
            .on_action(cx.listener(Self::select_top))
            .on_action(cx.listener(Self::select_bottom))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::select_page_up))
            .on_action(cx.listener(Self::select_page_down))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_mouse_down))
            .on_scroll_wheel(cx.listener(Self::on_wheel))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .child(TextElement { input: cx.entity(), colour: t.text_primary, muted: t.text_muted, cursor_colour: t.accent_text, selection_colour: t.accent.opacity(0.3) })
            .children(self.render_menu(cx))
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
