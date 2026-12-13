//! Picking text with the mouse in messages, threads and notes, to copy it. Each piece of text
//! drawn says where it is; a drag runs from one place in them to another, over as many messages
//! as it likes, and the pieces between are washed in the accent.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    anchored, canvas, deferred, div, point, prelude::*, px, AnyElement, App, Bounds, ClipboardItem, Context, HitboxBehavior, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, TextLayout,
};
use nook_core::log::Message;
use nook_core::words::known_names;
use unicode_segmentation::UnicodeSegmentation;

use crate::app::NookApp;
use crate::chat::pad_mentions;
use crate::format::{Block, Mark, Reader, Rich};
use crate::theme::theme;
use crate::widgets::{clock, day, icon};

/// The parts of the window text is picked in. A drag stays in the one it began in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Chat,
    Side,
    Note,
}

/// What the pieces of a card at the side go by, so they are not taken for the message's own.
pub const SIDE: &str = "side-";
pub const NOTE: &str = "note-";

fn area_of(item: &str) -> Area {
    if item.starts_with(SIDE) {
        Area::Side
    } else if item.starts_with(NOTE) {
        Area::Note
    } else {
        Area::Chat
    }
}

/// A place in the text: the message or note, its block, the row of that, and the byte in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub item: String,
    pub block: usize,
    pub row: usize,
    pub at: usize,
}

/// A piece of text as it is drawn: one paragraph, heading, quoted line, list item or code block.
#[derive(Clone, Debug)]
pub struct Piece {
    pub block: usize,
    pub row: usize,
    /// What stands before it without being part of it: a list item's bullet.
    pub lead: String,
    pub rich: Rich,
}

struct Drawn {
    item: String,
    piece: Piece,
    layout: TextLayout,
    bounds: Bounds<Pixels>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Unit {
    Letter,
    Word,
    Piece,
}

#[derive(Clone, Debug)]
struct Picked {
    area: Area,
    /// Where it began: a point, or the word or piece a double or triple click took.
    from: (Spot, Spot),
    to: (Spot, Spot),
    unit: Unit,
}

struct Menu {
    at: Point<Pixels>,
    /// The icon and words of each line, and what it copies.
    lines: Vec<(&'static str, &'static str, String)>,
    /// The message whose pictures can be hidden again.
    veil: Option<String>,
}

#[derive(Default)]
pub struct Select {
    picked: Option<Picked>,
    dragging: bool,
    /// The last press became a pick: letting go over a link does not open it. The window
    /// forgets it at the next press.
    pub dragged: bool,
    mouse: Point<Pixels>,
    /// The text on the screen in this frame.
    drawn: Rc<RefCell<Vec<Drawn>>>,
    /// Where each area is in the window, in this frame.
    areas: Rc<RefCell<Vec<(Area, Bounds<Pixels>)>>>,
    /// The order of the cards at the side: the chat's is the order of its messages.
    order: HashMap<String, usize>,
    /// The message a right click landed on, until its menu is made.
    pub under: Option<String>,
    menu: Option<Menu>,
}

impl Select {
    /// A new frame draws its own.
    pub fn new_frame(&mut self) {
        self.drawn.borrow_mut().clear();
        self.areas.borrow_mut().clear();
    }

    pub fn clear(&mut self) {
        self.picked = None;
        self.dragging = false;
        self.menu = None;
    }
}

/// The pieces a message or a note is drawn in, as `render_block` draws them.
pub fn pieces(blocks: Vec<Block>) -> Vec<Piece> {
    let mut out = Vec::new();
    for (block, b) in blocks.into_iter().enumerate() {
        let mut add = |row: usize, lead: String, rich: Rich| out.push(Piece { block, row, lead, rich: pad_mentions(&rich).unwrap_or(rich) });
        match b {
            Block::Para(rich) | Block::Heading(_, rich) => add(0, String::new(), rich),
            Block::Code { text, .. } => add(0, String::new(), Rich { text, marks: Vec::new() }),
            Block::Quote(rows) => rows.into_iter().enumerate().for_each(|(n, r)| add(n, String::new(), r)),
            Block::List { ordered, items } => items.into_iter().enumerate().for_each(|(n, r)| add(n, format!("{} ", list_mark(ordered, n)), r)),
        }
    }
    out
}

/// What stands before an item of a list.
pub fn list_mark(ordered: bool, n: usize) -> String {
    if ordered {
        format!("{}.", n + 1)
    } else {
        "•".to_string()
    }
}

/// Words with nothing read into them: an action, some code, or a card's.
pub fn plain_piece(block: usize, text: String) -> Piece {
    Piece { block, row: 0, lead: String::new(), rich: Rich { text, marks: Vec::new() } }
}

/// The words a message shows, without the links its pictures are drawn from. None when it shows none.
pub fn shown_words(m: &Message) -> Option<String> {
    if m.retracted {
        return None;
    }
    if m.emote {
        return Some(format!("{} {}", m.name, m.text));
    }
    let pictures = nook_core::pictures::image_links(&m.text);
    if pictures.is_empty() {
        return (!m.text.trim().is_empty() || m.files.is_empty()).then(|| m.text.clone());
    }
    let beside = pictures.iter().fold(m.text.clone(), |rest, src| rest.replace(src.as_str(), " ")).trim().to_string();
    (!beside.is_empty()).then_some(beside)
}

fn message_pieces(m: &Message, names: &[(String, String)]) -> Vec<Piece> {
    match shown_words(m) {
        Some(text) if m.emote => vec![plain_piece(0, text)],
        Some(text) => pieces(Reader { names, me: "", auth: None }.blocks(&text)),
        None => Vec::new(),
    }
}

/// A byte range moved to where the text can be cut: an edit may leave it inside a letter.
fn safe(text: &str, range: &Range<usize>) -> Range<usize> {
    let floor = |mut at: usize| {
        at = at.min(text.len());
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let start = floor(range.start);
    start..floor(range.end).max(start)
}

/// What a range of a piece copies as: without the room kept round the names in it.
fn plain(rich: &Rich, range: &Range<usize>) -> String {
    let range = safe(&rich.text, range);
    let room = '\u{a0}'.len_utf8();
    let names: Vec<&Range<usize>> = rich.marks.iter().filter(|(_, m)| matches!(m, Mark::Mention { .. })).map(|(r, _)| r).collect();
    rich.text[range.clone()]
        .char_indices()
        .map(|(i, c)| (i + range.start, c))
        .filter(|(i, c)| !(*c == '\u{a0}' && names.iter().any(|r| *i == r.start || *i + room == r.end)))
        .map(|(_, c)| c)
        .collect()
}

/// The line a piece copies as, with its bullet when it is copied from its start.
fn line_of(piece: &Piece, range: &Range<usize>) -> String {
    let lead = if range.start == 0 { piece.lead.as_str() } else { "" };
    format!("{lead}{}", plain(&piece.rich, range))
}

/// The word at a place, or the spaces or the mark there.
fn word_at(text: &str, at: usize) -> Range<usize> {
    let mut last = 0..0;
    for (start, word) in text.split_word_bound_indices() {
        last = start..start + word.len();
        if at < last.end {
            break;
        }
    }
    last
}

/// What is picked of one piece, between two places in its message.
fn part(piece: &Piece, from: Option<&Spot>, to: Option<&Spot>) -> Option<Range<usize>> {
    let here = (piece.block, piece.row);
    let start = match from {
        Some(s) if (s.block, s.row) > here => return None,
        Some(s) if (s.block, s.row) == here => s.at,
        _ => 0,
    };
    let end = match to {
        Some(s) if (s.block, s.row) < here => return None,
        Some(s) if (s.block, s.row) == here => s.at,
        _ => piece.rich.text.len(),
    };
    let range = safe(&piece.rich.text, &(start..end));
    (!range.is_empty()).then_some(range)
}

/// The picked words of one message, a line for each piece.
fn words(pieces: &[Piece], from: Option<&Spot>, to: Option<&Spot>) -> String {
    pieces.iter().filter_map(|p| part(p, from, to).map(|range| line_of(p, &range))).collect::<Vec<_>>().join("\n")
}

/// One message's words alone; from more, each under who wrote it and when.
fn with_heads(said: Vec<(String, String)>) -> String {
    match said.as_slice() {
        [(_, text)] => text.clone(),
        _ => said.iter().map(|(head, text)| format!("{head}\n{text}")).collect::<Vec<_>>().join("\n\n"),
    }
}

/// The byte of a laid out text nearest a point in the window.
fn nearest(layout: &TextLayout, bounds: Bounds<Pixels>, at: Point<Pixels>) -> usize {
    if at.y < bounds.top() {
        return 0;
    }
    let line_height = layout.line_height();
    let (mut top, mut start) = (bounds.top(), 0);
    for line in layout.line_layouts() {
        let height = line.size(line_height).height;
        if at.y < top + height {
            return start + line.closest_index_for_position(point(at.x - bounds.left(), at.y - top), line_height).unwrap_or_else(|end| end);
        }
        top += height;
        start += line.len() + 1;
    }
    layout.len()
}

impl NookApp {
    fn rank(&self, item: &str) -> Option<usize> {
        match area_of(item) {
            Area::Chat => self.by_id.get(item).copied(),
            Area::Side => self.select.order.get(item).copied(),
            Area::Note => Some(0),
        }
    }

    /// Cards at the side are in the order they are drawn in.
    pub fn select_order(&mut self, items: impl Iterator<Item = String>) {
        self.select.order = items.enumerate().map(|(i, item)| (item, i)).collect();
    }

    fn compare(&self, a: &Spot, b: &Spot) -> Option<Ordering> {
        Some((self.rank(&a.item)?, a.block, a.row, a.at).cmp(&(self.rank(&b.item)?, b.block, b.row, b.at)))
    }

    /// Both ends of what is picked, in reading order. None when nothing is, or it has gone.
    fn picked_ends(&self) -> Option<(Area, Spot, Spot)> {
        let p = self.select.picked.as_ref()?;
        let first = if self.compare(&p.from.0, &p.to.0)?.is_le() { &p.from.0 } else { &p.to.0 };
        let last = if self.compare(&p.from.1, &p.to.1)?.is_ge() { &p.from.1 } else { &p.to.1 };
        (first != last).then(|| (p.area, first.clone(), last.clone()))
    }

    /// What is picked of a piece about to be drawn.
    pub fn picked_in(&self, item: &str, piece: &Piece) -> Option<Range<usize>> {
        let (area, from, to) = self.picked_ends()?;
        if area != area_of(item) {
            return None;
        }
        let (here, first, last) = (self.rank(item)?, self.rank(&from.item)?, self.rank(&to.item)?);
        if here < first || here > last {
            return None;
        }
        part(piece, (here == first).then_some(&from), (here == last).then_some(&to))
    }

    /// Lets a piece of text be picked: it says where it is as it is drawn.
    pub fn selectable(&self, item: &str, piece: Piece, layout: TextLayout, text: impl IntoElement) -> gpui::Div {
        let (drawn, item) = (self.select.drawn.clone(), item.to_string());
        div().relative().cursor_text().child(text).child(
            canvas(
                move |_, _, _| {
                    let bounds = layout.bounds();
                    drawn.borrow_mut().push(Drawn { item, piece, layout, bounds });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
    }

    /// The layer under an area's text that hears the mouse. Its parent must be `relative`, and
    /// must not scroll.
    pub fn select_layer(&self, area: Area, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let areas = self.select.areas.clone();
        canvas(
            move |bounds, window, _| {
                areas.borrow_mut().push((area, bounds));
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |_, hitbox, window, _| {
                let (down, moved, up) = (view.clone(), view.clone(), view);
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx: &mut App| {
                    if !phase.bubble() {
                        return;
                    }
                    let over = hitbox.is_hovered(window);
                    down.update(cx, |this, cx| match e.button {
                        MouseButton::Left if over => this.select_from(area, e, cx),
                        MouseButton::Left => this.select_leave(area, cx),
                        MouseButton::Right if over => this.select_menu(area, e.position, cx),
                        _ => {}
                    });
                });
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx: &mut App| {
                    if phase.bubble() && moved.read(cx).dragging_in(area) {
                        moved.update(cx, |this, cx| {
                            // Let go where the window did not hear it.
                            if e.pressed_button != Some(MouseButton::Left) {
                                this.select.dragging = false;
                                return;
                            }
                            this.select.mouse = e.position;
                            this.select_to(cx);
                        });
                    }
                });
                // First of all, so nothing can keep it from ending the drag.
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx: &mut App| {
                    if phase.capture() && e.button == MouseButton::Left && up.read(cx).dragging_in(area) {
                        up.update(cx, |this, _| this.select.dragging = false);
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    fn dragging_in(&self, area: Area) -> bool {
        self.select.dragging && self.select.picked.as_ref().is_some_and(|p| p.area == area)
    }

    /// The text nearest a point in the window, and how much of it a click there takes.
    fn select_hit(&self, area: Area, at: Point<Pixels>, unit: Unit) -> Option<(Spot, Spot)> {
        let bounds = self.select.areas.borrow().iter().find(|(a, _)| *a == area).map(|(_, b)| *b)?;
        let at = point(at.x, at.y.max(bounds.top()).min(bounds.bottom()));
        let drawn = self.select.drawn.borrow();
        let off = |d: &Drawn| (d.bounds.top() - at.y).max(at.y - d.bounds.bottom()).max(px(0.));
        let hit = drawn.iter().filter(|d| area_of(&d.item) == area).min_by(|a, b| off(a).partial_cmp(&off(b)).unwrap_or(Ordering::Equal))?;
        let text = &hit.piece.rich.text;
        let byte = nearest(&hit.layout, hit.bounds, at);
        let range = match unit {
            Unit::Letter => byte..byte,
            // The word under the pointer, though the nearest edge may be the next one's.
            Unit::Word => word_at(text, hit.layout.index_for_position(at).unwrap_or(byte)),
            Unit::Piece => 0..text.len(),
        };
        let range = safe(text, &range);
        let spot = |at: usize| Spot { item: hit.item.clone(), block: hit.piece.block, row: hit.piece.row, at };
        Some((spot(range.start), spot(range.end)))
    }

    fn select_from(&mut self, area: Area, e: &MouseDownEvent, cx: &mut Context<Self>) {
        self.select.mouse = e.position;
        if e.modifiers.shift && self.select.picked.as_ref().is_some_and(|p| p.area == area) {
            // Shift runs what is picked on to here.
            self.select.dragging = true;
            self.select_to(cx);
        } else {
            let unit = match e.click_count {
                0 | 1 => Unit::Letter,
                2 => Unit::Word,
                _ => Unit::Piece,
            };
            let Some(hit) = self.select_hit(area, e.position, unit) else { return self.select_leave(area, cx) };
            self.select.dragged = unit != Unit::Letter;
            self.select.picked = Some(Picked { area, from: hit.clone(), to: hit, unit });
            self.select.dragging = true;
            cx.notify();
        }
        // Held past the top or the bottom of the chat, the list runs on under the pointer.
        if area == Area::Chat {
            cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(Duration::from_millis(30)).await;
                let on = this.update(cx, |this, cx| {
                    let on = this.dragging_in(Area::Chat);
                    if on {
                        this.select_scroll(cx);
                    }
                    on
                });
                if !matches!(on, Ok(true)) {
                    break;
                }
            })
            .detach();
        }
    }

    fn select_scroll(&mut self, cx: &mut Context<Self>) {
        let (view, at) = (self.list.viewport_bounds(), self.select.mouse.y);
        let past = if at < view.top() {
            at - view.top()
        } else if at > view.bottom() {
            at - view.bottom()
        } else {
            return;
        };
        // As the wheel does: `scroll_by` gets nowhere from the very end of the list.
        let from = self.list.scroll_px_offset_for_scrollbar();
        self.list.set_offset_from_scrollbar(point(from.x, from.y - (past * 0.3).max(px(-40.)).min(px(40.))));
        self.select_to(cx);
        cx.notify();
    }

    fn select_to(&mut self, cx: &mut Context<Self>) {
        let Some((area, unit)) = self.select.picked.as_ref().map(|p| (p.area, p.unit)) else { return };
        let Some(hit) = self.select_hit(area, self.select.mouse, unit) else { return };
        if let Some(p) = self.select.picked.as_mut().filter(|p| p.to != hit) {
            p.to = hit;
            self.select.dragged = true;
            cx.notify();
        }
    }

    /// A press anywhere else lets go of what is picked.
    fn select_leave(&mut self, area: Area, cx: &mut Context<Self>) {
        if self.select.picked.as_ref().is_some_and(|p| p.area == area) {
            self.select.picked = None;
            cx.notify();
        }
    }

    /// What is picked, as text. From more than one message, each says who wrote it and when.
    pub fn picked_text(&self) -> Option<String> {
        let (area, from, to) = self.picked_ends()?;
        // Only what is on the screen now: not from behind Settings.
        if !self.select.areas.borrow().iter().any(|(a, _)| *a == area) {
            return None;
        }
        let text = match area {
            // Read again from the messages: the ones scrolled away are not drawn.
            Area::Chat => {
                let (first, last) = (self.rank(&from.item)?, self.rank(&to.item)?);
                let names = self.space().map(|s| known_names(&s.chat.lock().log.names())).unwrap_or_default();
                let mut out: Vec<(String, String)> = Vec::new();
                for (i, m) in self.messages.iter().enumerate().take(last + 1).skip(first) {
                    let said = words(&message_pieces(m, &names), (i == first).then_some(&from), (i == last).then_some(&to));
                    if said.is_empty() {
                        continue;
                    }
                    let head = format!("{}, {} {}", m.name, day(m.at), clock(m.at));
                    match out.last_mut() {
                        Some((h, text)) if *h == head => {
                            text.push('\n');
                            text.push_str(&said);
                        }
                        _ => out.push((head, said)),
                    }
                }
                with_heads(out)
            }
            // All of these are drawn, in order, even where they are scrolled away.
            Area::Side | Area::Note => {
                let drawn = self.select.drawn.borrow();
                let lines = drawn.iter().filter(|d| area_of(&d.item) == area).filter_map(|d| self.picked_in(&d.item, &d.piece).map(|range| line_of(&d.piece, &range)));
                lines.collect::<Vec<_>>().join("\n")
            }
        };
        (!text.is_empty()).then_some(text)
    }

    /// Ctrl+C, when no text box has anything of its own to copy.
    pub fn copy_picked(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.picked_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn select_menu(&mut self, area: Area, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (mut lines, mut veil) = (Vec::new(), None);
        if let Some(text) = self.picked_text() {
            lines.push(("copy", "Copy", text));
        }
        {
            let drawn = self.select.drawn.borrow();
            if let Some(d) = drawn.iter().find(|d| area_of(&d.item) == area && d.bounds.contains(&at)) {
                if let Ok(byte) = d.layout.index_for_position(at) {
                    let link = d.piece.rich.marks.iter().find_map(|(r, m)| match m {
                        Mark::Link(url) if r.contains(&byte) => Some(url.clone()),
                        _ => None,
                    });
                    lines.extend(link.map(|url| ("link", "Copy link", url)));
                }
            }
        }
        if area == Area::Chat {
            let under = self.select.under.take();
            veil = under.clone().filter(|id| self.unveiled.contains(id));
            if let Some(m) = under.and_then(|id| self.by_id.get(&id)).and_then(|i| self.messages.get(*i)).filter(|m| !m.retracted && !m.text.is_empty()) {
                lines.push(("file", "Copy whole message", m.text.clone()));
            }
        }
        self.select.menu = (!lines.is_empty() || veil.is_some()).then_some(Menu { at, lines, veil });
        cx.notify();
    }

    pub fn render_select_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.select.menu.as_ref()?;
        let t = theme(cx);
        let mut card = div()
            .id("select-menu")
            .occlude()
            .min_w(px(190.))
            .flex()
            .flex_col()
            .p(px(5.))
            .rounded(px(12.))
            .bg(t.surface_1)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.select.menu = None;
                cx.notify();
            }));
        let line = |glyph: &str, label: &'static str| {
            div()
                .id(label)
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(34.))
                .px(px(10.))
                .rounded(px(8.))
                .text_size(px(14.))
                .cursor_pointer()
                .hover(move |s| s.bg(t.hover()))
                .child(icon(glyph, 15., t.text_secondary))
                .child(label)
        };
        for (glyph, label, text) in &menu.lines {
            let text = text.clone();
            card = card.child(line(glyph, label).on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                this.select.menu = None;
                this.say("Copied.", cx);
            })));
        }
        if let Some(id) = menu.veil.clone() {
            card = card.child(line("eye-off", "Blur again").on_click(cx.listener(move |this, _, _, cx| {
                this.unveiled.remove(&id);
                this.select.menu = None;
                cx.notify();
            })));
        }
        Some(deferred(anchored().position(menu.at).snap_to_window_with_margin(px(8.)).child(card)).with_priority(1).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Vec<Piece> {
        let names = vec![("k".to_string(), "Anil".to_string())];
        pieces(Reader { names: &names, me: "", auth: None }.blocks(text))
    }

    fn spot(block: usize, row: usize, at: usize) -> Spot {
        Spot { item: "m".into(), block, row, at }
    }

    #[test]
    fn a_whole_message_copies_as_it_reads() {
        let p = read("# Title\n**bold** and `code`\n> said\n- one\n- two\n1. first\n```rs\nfn x()\n```");
        assert_eq!(words(&p, None, None), "Title\nbold and code\nsaid\n• one\n• two\n1. first\nfn x()");
    }

    #[test]
    fn names_copy_without_the_room_round_them() {
        let p = read("hi @Anil, ok");
        assert_eq!(p[0].rich.text, "hi \u{a0}@Anil\u{a0}, ok");
        assert_eq!(words(&p, None, None), "hi @Anil, ok");
        // Room somebody typed stays.
        assert_eq!(words(&read("a\u{a0}b"), None, None), "a\u{a0}b");
    }

    #[test]
    fn a_part_runs_from_one_piece_into_another() {
        let p = read("- one\n- two\n- three");
        assert_eq!(words(&p, Some(&spot(0, 0, 1)), Some(&spot(0, 2, 2))), "ne\n• two\n• th");
        assert_eq!(words(&p, Some(&spot(0, 1, 1)), Some(&spot(0, 1, 2))), "w");
        assert_eq!(words(&p, Some(&spot(0, 1, 2)), Some(&spot(0, 1, 2))), "");
    }

    #[test]
    fn a_cut_lands_on_a_letter() {
        // An edit may leave a place in the middle of a letter, or past the end.
        let p = read("né");
        assert_eq!(words(&p, Some(&spot(0, 0, 0)), Some(&spot(0, 0, 2))), "n");
        assert_eq!(words(&p, Some(&spot(0, 0, 1)), Some(&spot(0, 0, 90))), "é");
    }

    #[test]
    fn a_double_click_takes_a_word() {
        let text = "it's a well-known café";
        assert_eq!(&text[word_at(text, 2)], "it's");
        assert_eq!(&text[word_at(text, 4)], " ");
        assert_eq!(&text[word_at(text, text.len())], "café");
        assert_eq!(word_at("", 0), 0..0);
    }

    #[test]
    fn more_than_one_message_says_who_wrote_it() {
        let a = ("Maya, Today 14:02".to_string(), "hi".to_string());
        let b = ("Leo, Today 14:03".to_string(), "hey\nyou".to_string());
        assert_eq!(with_heads(vec![a.clone()]), "hi");
        assert_eq!(with_heads(vec![a, b]), "Maya, Today 14:02\nhi\n\nLeo, Today 14:03\nhey\nyou");
    }

    #[test]
    fn each_area_knows_its_own() {
        assert_eq!(area_of("3fa9c1"), Area::Chat);
        assert_eq!(area_of("side-3fa9c1"), Area::Side);
        assert_eq!(area_of("note-3fa9c1"), Area::Note);
    }
}
