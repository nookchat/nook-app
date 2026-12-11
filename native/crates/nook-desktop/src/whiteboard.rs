//! Whiteboards: shared boards to draw on, kept as the web app's tldraw keeps them, so a board
//! drawn here opens there and the other way round. Pen, highlighter, boxes, ellipses, arrows,
//! words and sticky notes; pick and move, rub out, and move about the board.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    canvas, div, point, px, rgb, AnyElement, Bounds, ContentMask, Context, CursorStyle, DispatchPhase, FontWeight, Hitbox, HitboxBehavior, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PathBuilder, Pixels, Point, ScrollEvent, SharedString, TextAlign, TextRun, Window,
};
use nook_core::log::NoteInfo;
use nook_core::space::Space;
use serde_json::{Map, Value};

use crate::app::{Dialog, NookApp};
use crate::theme::theme;
use crate::tldraw::{self, Board, Kind, Rect, Shape};
use crate::widgets::icon;

const MIN_ZOOM: f32 = 0.1;
const MAX_ZOOM: f32 = 8.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Select,
    Pen,
    Highlight,
    Rect,
    Ellipse,
    Arrow,
    Text,
    Note,
    Eraser,
}

const TOOLS: [(Tool, &str, &str); 9] = [
    (Tool::Select, "board-select", "Pick and move"),
    (Tool::Pen, "edit", "Pen"),
    (Tool::Highlight, "board-highlight", "Highlighter"),
    (Tool::Rect, "board-rect", "Box"),
    (Tool::Ellipse, "board-ellipse", "Ellipse"),
    (Tool::Arrow, "board-arrow", "Arrow"),
    (Tool::Text, "board-text", "Words"),
    (Tool::Note, "board-note", "Sticky note"),
    (Tool::Eraser, "board-eraser", "Rubber"),
];

#[derive(Clone, Debug)]
enum Gesture {
    Pan { from: Point<Pixels>, camera: (f32, f32) },
    Move { id: String, from: (f32, f32), now: (f32, f32) },
    Pen { points: Vec<(f32, f32)> },
    Shape { from: (f32, f32), to: (f32, f32) },
    Erase { ids: Vec<String> },
    /// The words box opens when the button comes up, so the click does not take its focus.
    Write,
}

/// What the words box writes: a new piece of words or note, or new words for a shape.
#[derive(Clone, Debug, PartialEq)]
pub enum Writing {
    New { note: bool, at: (f32, f32) },
    Edit { id: String },
}

pub struct OpenBoard {
    pub room: String,
    pub id: String,
    /// The page point at the canvas's top left, and how big the board is drawn.
    camera: (f32, f32),
    zoom: f32,
    fitted: bool,
    pub tool: Tool,
    colour: &'static str,
    size: &'static str,
    selected: Option<String>,
    gesture: Option<Gesture>,
    cache: Option<(Arc<Vec<Map<String, Value>>>, Arc<Board>)>,
    pub writing: Option<Writing>,
    /// Where the canvas is in the window, for the keys and the words box.
    canvas: Option<Bounds<Pixels>>,
}

fn find(space: &Space, id: &str) -> Option<NoteInfo> {
    space.chat.lock().log.whiteboards().iter().find(|n| n.id == id).cloned()
}

fn hsla(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// What the canvas draws, taken from the board as it is now.
#[derive(Clone)]
struct Scene {
    board: Arc<Board>,
    page: String,
    camera: (f32, f32),
    zoom: f32,
    dark: bool,
    accent: Hsla,
    frame_ink: Hsla,
    selected: Option<String>,
    /// Shapes being moved, and by how much on the page.
    moving: Vec<String>,
    shift: (f32, f32),
    erasing: Vec<String>,
    preview: Option<(Tool, Gesture)>,
    colour: &'static str,
    size: &'static str,
}

impl Scene {
    fn screen(&self, origin: Point<Pixels>, p: (f32, f32)) -> Point<Pixels> {
        point(origin.x + px((p.0 - self.camera.0) * self.zoom), origin.y + px((p.1 - self.camera.1) * self.zoom))
    }
}

impl NookApp {
    pub fn board_in(&self, space: &Space) -> Option<String> {
        self.open_board.as_ref().filter(|b| b.room == space.room.id).map(|b| b.id.clone())
    }

    pub fn open_board_page(&mut self, space: &Arc<Space>, id: String, cx: &mut Context<Self>) {
        self.save_note_now(cx);
        self.open_note = None;
        self.side = None;
        self.open_board = Some(OpenBoard {
            room: space.room.id.clone(),
            id,
            camera: (0.0, 0.0),
            zoom: 1.0,
            fitted: false,
            tool: Tool::Pen,
            colour: "black",
            size: "m",
            selected: None,
            gesture: None,
            cache: None,
            writing: None,
            canvas: None,
        });
        cx.notify();
    }

    pub fn close_board(&mut self, cx: &mut Context<Self>) {
        self.open_board = None;
        cx.notify();
    }

    pub fn make_board(&mut self, title: &str, cx: &mut Context<Self>) {
        let Some(space) = self.space() else { return };
        let id = nook_core::bytes::random_hex(8);
        space.write(|c| c.save_whiteboard(&id, title.trim()));
        self.open_board_page(&space, id, cx);
    }

    pub fn rename_board(&mut self, title: &str, cx: &mut Context<Self>) {
        let Some(space) = self.space() else { return };
        let Some(id) = self.board_in(&space) else { return };
        space.write(|c| c.save_whiteboard(&id, title.trim()));
        cx.notify();
    }

    pub fn delete_board(&mut self, cx: &mut Context<Self>) {
        let Some(space) = self.space() else { return };
        let Some(id) = self.board_in(&space) else { return };
        self.open_board = None;
        space.write(|c| c.drop_whiteboard(&id));
        cx.notify();
    }

    pub fn board_title(&self) -> String {
        self.space().and_then(|s| find(&s, &self.board_in(&s)?)).map(|b| b.title).unwrap_or_default()
    }

    /// The words of the shape being written on again.
    pub fn board_writing_words(&self) -> String {
        let Some(open) = &self.open_board else { return String::new() };
        let Some(Writing::Edit { id }) = &open.writing else { return String::new() };
        let Some((_, board)) = &open.cache else { return String::new() };
        match board.shapes.get(id).map(|s| &s.kind) {
            Some(Kind::Text { words, .. } | Kind::Note { words, .. }) => words.clone(),
            Some(Kind::Geo { label, .. } | Kind::Arrow { label, .. }) => label.clone(),
            _ => String::new(),
        }
    }

    fn board_now(&mut self) -> Option<(Arc<Space>, Arc<Board>)> {
        let open = self.open_board.as_mut()?;
        let space = nook_core::registry::get(&open.room)?;
        let records = space.chat.lock().log.whiteboard_records(&open.id);
        let fresh = match &open.cache {
            Some((had, board)) if Arc::ptr_eq(had, &records) => board.clone(),
            _ => {
                let board = Arc::new(Board::read(&records));
                open.cache = Some((records, board.clone()));
                board
            }
        };
        if open.selected.as_ref().is_some_and(|s| !fresh.shapes.contains_key(s)) {
            open.selected = None;
        }
        Some((space, fresh))
    }

    fn board_write(&mut self, records: Vec<Map<String, Value>>, cx: &mut Context<Self>) {
        if records.is_empty() {
            return;
        }
        let Some(open) = &self.open_board else { return };
        let Some(space) = nook_core::registry::get(&open.room) else { return };
        let id = open.id.clone();
        let too_big = space.write(|c| c.draw_on_whiteboard(&id, &records));
        if too_big == 1 {
            self.say("That drawing is too big to share. Draw it in smaller parts.", cx);
        } else if too_big > 1 {
            self.say(format!("{too_big} drawings are too big to share. Draw them in smaller parts."), cx);
        }
        cx.notify();
    }

    /// The words box was sent: new words or a note, or new words on a shape.
    pub fn write_on_board(&mut self, said: &str, cx: &mut Context<Self>) {
        let Some(writing) = self.open_board.as_mut().and_then(|o| o.writing.take()) else { return };
        let said = said.trim_end();
        let Some((_, board)) = self.board_now() else { return };
        let open = self.open_board.as_ref().unwrap();
        let page = board.page();
        let index = tldraw::index_above(board.shapes.values().filter(|s| s.parent == page).map(|s| s.index.as_str()));
        let record = match writing {
            Writing::New { at, .. } if said.trim().is_empty() => {
                let _ = at;
                return;
            }
            Writing::New { note: true, at } => tldraw::note(&page, &index, at, said, if open.colour == "black" { "yellow" } else { open.colour }),
            Writing::New { note: false, at } => tldraw::words(&page, &index, at, said, open.colour, open.size),
            Writing::Edit { id } => {
                let Some(raw) = board.raw.get(&id) else { return };
                let mut m = raw.clone();
                if let Some(props) = m.get_mut("props").and_then(Value::as_object_mut) {
                    props.insert("richText".into(), tldraw::rich_text(said));
                    if raw.get("type").and_then(Value::as_str) == Some("text") {
                        let size = props.get("size").and_then(Value::as_str).unwrap_or("m").to_string();
                        let longest = said.split('\n').map(|l| l.chars().count()).max().unwrap_or(1) as f64;
                        props.insert("w".into(), serde_json::json!((longest * tldraw::font_size(&size) as f64 * 0.55).max(8.0)));
                    }
                }
                // Words taken away from a piece of words take it away.
                if said.trim().is_empty() && raw.get("type").and_then(Value::as_str) == Some("text") {
                    tldraw::gone(&id)
                } else {
                    m
                }
            }
        };
        self.board_write(vec![record], cx);
    }

    fn page_point(&self, at: Point<Pixels>, origin: Point<Pixels>) -> (f32, f32) {
        let Some(open) = &self.open_board else { return (0.0, 0.0) };
        (open.camera.0 + f32::from(at.x - origin.x) / open.zoom, open.camera.1 + f32::from(at.y - origin.y) / open.zoom)
    }

    fn board_down(&mut self, ev: &MouseDownEvent, origin: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, board)) = self.board_now() else { return };
        let p = self.page_point(ev.position, origin);
        let open = self.open_board.as_mut().unwrap();
        let page = board.page();
        if ev.button != MouseButton::Left || ev.modifiers.platform || window.modifiers().alt {
            open.gesture = Some(Gesture::Pan { from: ev.position, camera: open.camera });
            return;
        }
        let slack = 6.0 / open.zoom;
        match open.tool {
            Tool::Select => match board.hit(&page, p, slack) {
                Some(id) if ev.click_count >= 2 && board.shapes.get(&id).is_some_and(|s| matches!(s.kind, Kind::Text { .. } | Kind::Note { .. } | Kind::Geo { .. })) => {
                    open.selected = Some(id.clone());
                    open.writing = Some(Writing::Edit { id });
                    open.gesture = Some(Gesture::Write);
                }
                Some(id) => {
                    open.selected = Some(id.clone());
                    open.gesture = Some(Gesture::Move { id, from: p, now: p });
                }
                None => {
                    open.selected = None;
                    open.gesture = Some(Gesture::Pan { from: ev.position, camera: open.camera });
                }
            },
            Tool::Pen | Tool::Highlight => open.gesture = Some(Gesture::Pen { points: vec![p] }),
            Tool::Rect | Tool::Ellipse | Tool::Arrow => open.gesture = Some(Gesture::Shape { from: p, to: p }),
            Tool::Eraser => open.gesture = Some(Gesture::Erase { ids: board.hit(&page, p, slack).into_iter().collect() }),
            Tool::Text | Tool::Note => {
                // Writing on a shape that has words: those words, again.
                let on = board.hit(&page, p, slack).filter(|id| board.shapes.get(id).is_some_and(|s| matches!((&s.kind, open.tool), (Kind::Text { .. }, Tool::Text) | (Kind::Note { .. }, Tool::Note))));
                open.writing = Some(match on {
                    Some(id) => Writing::Edit { id },
                    None => Writing::New { note: open.tool == Tool::Note, at: p },
                });
                open.gesture = Some(Gesture::Write);
            }
        }
        cx.notify();
    }

    fn board_moved(&mut self, at: Point<Pixels>, origin: Point<Pixels>, cx: &mut Context<Self>) {
        if self.open_board.as_ref().is_none_or(|o| o.gesture.is_none()) {
            return;
        }
        let p = self.page_point(at, origin);
        let board = self.board_now().map(|b| b.1);
        let open = self.open_board.as_mut().unwrap();
        let zoom = open.zoom;
        match open.gesture.as_mut() {
            Some(Gesture::Pan { from, camera }) => open.camera = (camera.0 - f32::from(at.x - from.x) / zoom, camera.1 - f32::from(at.y - from.y) / zoom),
            Some(Gesture::Move { now, .. }) => *now = p,
            Some(Gesture::Pen { points }) => {
                let last = *points.last().unwrap();
                if (last.0 - p.0).abs() + (last.1 - p.1).abs() > 1.5 / zoom {
                    points.push(p);
                }
            }
            Some(Gesture::Shape { to, .. }) => *to = p,
            Some(Gesture::Write) => {}
            Some(Gesture::Erase { ids }) => {
                if let Some(board) = board {
                    if let Some(id) = board.hit(&board.page(), p, 6.0 / zoom) {
                        if !ids.contains(&id) {
                            ids.push(id);
                        }
                    }
                }
            }
            None => {}
        }
        cx.notify();
    }

    fn board_up(&mut self, at: Point<Pixels>, origin: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gesture) = self.open_board.as_mut().and_then(|o| o.gesture.take()) else { return };
        if matches!(gesture, Gesture::Write) {
            self.open_dialog(Dialog::BoardWords, window, cx);
            return;
        }
        let p = self.page_point(at, origin);
        let Some((_, board)) = self.board_now() else { return };
        let open = self.open_board.as_ref().unwrap();
        let page = board.page();
        let index = tldraw::index_above(board.shapes.values().filter(|s| s.parent == page).map(|s| s.index.as_str()));
        let (colour, size, tool, zoom) = (open.colour, open.size, open.tool, open.zoom);
        let records = match gesture {
            Gesture::Pan { .. } | Gesture::Write => Vec::new(),
            Gesture::Move { id, from, .. } => {
                let (dx, dy) = (p.0 - from.0, p.1 - from.1);
                if dx.abs() + dy.abs() < 0.5 / zoom {
                    Vec::new()
                } else {
                    let Some(shape) = board.shapes.get(&id) else { return };
                    // The step, in the space of what it sits in.
                    let (lx, ly) = if board.shapes.contains_key(&shape.parent) { board.place(&shape.parent).invert_turn((dx, dy)) } else { (dx, dy) };
                    board.raw.get(&id).map(|raw| vec![tldraw::moved(raw, lx, ly)]).unwrap_or_default()
                }
            }
            Gesture::Pen { mut points } => {
                if points.len() == 1 {
                    let (x, y) = points[0];
                    points.push((x + 0.1, y + 0.1));
                }
                vec![tldraw::pen(&page, &index, &points, colour, size, tool == Tool::Highlight)]
            }
            Gesture::Shape { from, to } => {
                let small = (to.0 - from.0).abs() < 4.0 / zoom && (to.1 - from.1).abs() < 4.0 / zoom;
                match tool {
                    Tool::Arrow if small => Vec::new(),
                    Tool::Arrow => vec![tldraw::arrow(&page, &index, from, to, colour, size)],
                    // A click makes one of the usual size.
                    _ if small => vec![tldraw::geo(&page, &index, if tool == Tool::Ellipse { "ellipse" } else { "rectangle" }, (from.0 - 50.0, from.1 - 50.0), (from.0 + 50.0, from.1 + 50.0), colour, size)],
                    _ => vec![tldraw::geo(&page, &index, if tool == Tool::Ellipse { "ellipse" } else { "rectangle" }, from, to, colour, size)],
                }
            }
            Gesture::Erase { ids } => board.with_children(&ids).iter().map(|id| tldraw::gone(id)).collect(),
        };
        self.board_write(records, cx);
        cx.notify();
    }

    fn board_scroll(&mut self, ev: &ScrollEvent, origin: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(open) = self.open_board.as_mut() else { return };
        let delta = ev.delta.pixel_delta(px(40.));
        if ev.modifiers.control || ev.modifiers.platform {
            let at = (open.camera.0 + f32::from(ev.position.x - origin.x) / open.zoom, open.camera.1 + f32::from(ev.position.y - origin.y) / open.zoom);
            let zoom = (open.zoom * (1.0 + f32::from(delta.y) / 300.0).clamp(0.5, 2.0)).clamp(MIN_ZOOM, MAX_ZOOM);
            // The point under the mouse stays there.
            open.camera = (at.0 - f32::from(ev.position.x - origin.x) / zoom, at.1 - f32::from(ev.position.y - origin.y) / zoom);
            open.zoom = zoom;
        } else {
            open.camera = (open.camera.0 - f32::from(delta.x) / open.zoom, open.camera.1 - f32::from(delta.y) / open.zoom);
        }
        cx.notify();
    }

    fn board_zoom_by(&mut self, factor: f32, cx: &mut Context<Self>) {
        let Some(open) = self.open_board.as_mut() else { return };
        let Some(c) = open.canvas else { return };
        let (w, h) = (f32::from(c.size.width), f32::from(c.size.height));
        let mid = (open.camera.0 + w / 2.0 / open.zoom, open.camera.1 + h / 2.0 / open.zoom);
        open.zoom = (open.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        open.camera = (mid.0 - w / 2.0 / open.zoom, mid.1 - h / 2.0 / open.zoom);
        cx.notify();
    }

    /// Everything in view, but no closer than its own size, as the web app opens a board.
    fn board_fit(&mut self, cx: &mut Context<Self>) {
        let Some((_, board)) = self.board_now() else { return };
        let Some(open) = self.open_board.as_mut() else { return };
        let Some(c) = open.canvas else { return };
        let (w, h) = (f32::from(c.size.width), f32::from(c.size.height));
        open.fitted = true;
        match board.extent(&board.page()) {
            Some(r) if r.w > 0.0 || r.h > 0.0 => {
                let zoom = ((w - 80.0) / r.w.max(1.0)).min((h - 80.0) / r.h.max(1.0)).clamp(MIN_ZOOM, 1.0);
                open.zoom = zoom;
                open.camera = (r.x + r.w / 2.0 - w / 2.0 / zoom, r.y + r.h / 2.0 - h / 2.0 / zoom);
            }
            _ => {
                open.zoom = 1.0;
                open.camera = (-40.0, -40.0);
            }
        }
        cx.notify();
    }

    fn delete_board_selection(&mut self, cx: &mut Context<Self>) {
        let Some((_, board)) = self.board_now() else { return };
        let Some(id) = self.open_board.as_mut().and_then(|o| o.selected.take()) else { return };
        let records = board.with_children(&[id]).iter().map(|id| tldraw::gone(id)).collect();
        self.board_write(records, cx);
    }

    pub fn render_board(&mut self, space: &Arc<Space>, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let Some(id) = self.board_in(space) else { return div().into_any_element() };
        let Some(info) = find(space, &id) else {
            // Deleted while open.
            self.open_board = None;
            return div().into_any_element();
        };
        if self.open_board.as_ref().is_some_and(|o| o.canvas.is_some() && !o.fitted) {
            self.board_fit(cx);
        }
        let Some((_, board)) = self.board_now() else { return div().into_any_element() };
        let open = self.open_board.as_ref().unwrap();
        let by = space.chat.lock().log.names().get(&info.by).cloned().unwrap_or_default();
        let status = if by.is_empty() { "Saved".to_string() } else { format!("Saved · last changed by {by}") };

        let head_tool = |id: &'static str, glyph: &'static str| {
            div()
                .id(id)
                .size(px(34.))
                .rounded(px(9.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(t.hover()))
                .child(icon(glyph, 17., t.text_secondary))
        };
        let head = div()
            .flex_none()
            .h(px(56.))
            .px(px(20.))
            .flex()
            .items_center()
            .gap(px(10.))
            .border_b_1()
            .border_color(t.border)
            .child(icon("whiteboard", 18., t.text_secondary))
            .child(div().min_w_0().truncate().font_family(crate::theme::DISPLAY).font_weight(FontWeight::BOLD).text_size(px(19.)).child(if info.title.is_empty() { "Untitled".to_string() } else { info.title.clone() }))
            .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(t.text_muted).child(status))
            .child(head_tool("board-rename", "edit").on_click(cx.listener(|this, _, window, cx| this.open_dialog(Dialog::RenameBoard, window, cx))))
            .child(head_tool("board-delete", "trash").on_click(cx.listener(|this, _, window, cx| this.open_dialog(Dialog::DeleteBoard, window, cx))))
            .child(head_tool("board-close", "close").on_click(cx.listener(|this, _, _, cx| this.close_board(cx))));

        // The tools, the colours and the sizes.
        let mut bar = div().flex_none().flex().items_center().gap(px(4.)).px(px(12.)).py(px(8.)).border_b_1().border_color(t.border).overflow_hidden();
        for (tool, glyph, _) in TOOLS {
            let lit = open.tool == tool;
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("tool-{glyph}")))
                    .size(px(34.))
                    .rounded(px(9.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(lit, |d| d.bg(t.accent))
                    .when(!lit, |d| d.hover(move |s| s.bg(t.hover())))
                    .child(tool_glyph(tool, glyph, if lit { t.on_accent } else { t.text_secondary }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(o) = this.open_board.as_mut() {
                            o.tool = tool;
                            if tool != Tool::Select {
                                o.selected = None;
                            }
                        }
                        cx.notify();
                    })),
            );
        }
        bar = bar.child(div().w(px(1.)).h(px(24.)).mx(px(6.)).bg(t.border));
        for colour in tldraw::COLOURS {
            let lit = open.colour == colour;
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("colour-{colour}")))
                    .size(px(22.))
                    .flex_none()
                    .rounded_full()
                    .border_2()
                    .border_color(if lit { t.text_primary } else { gpui::transparent_black() })
                    .p(px(2.))
                    .cursor_pointer()
                    .child(div().size_full().rounded_full().bg(hsla(tldraw::paint(colour, t.dark).solid)).border_1().border_color(t.border))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(o) = this.open_board.as_mut() {
                            o.colour = colour;
                        }
                        cx.notify();
                    })),
            );
        }
        bar = bar.child(div().w(px(1.)).h(px(24.)).mx(px(6.)).bg(t.border));
        for size in tldraw::SIZES {
            let lit = open.size == size;
            let dot = 3.0 + tldraw::stroke_size(size) * 2.0;
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("size-{size}")))
                    .size(px(30.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(lit, |d| d.bg(t.surface_2))
                    .hover(move |s| s.bg(t.hover()))
                    .child(div().size(px(dot)).rounded_full().bg(t.text_primary))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(o) = this.open_board.as_mut() {
                            o.size = size;
                        }
                        cx.notify();
                    })),
            );
        }
        bar = bar.child(div().flex_1());
        if open.selected.is_some() {
            bar = bar.child(head_tool("board-drop", "trash").on_click(cx.listener(|this, _, _, cx| this.delete_board_selection(cx))));
        }
        bar = bar
            .child(head_tool("board-zoom-out", "zoom-out").on_click(cx.listener(|this, _, _, cx| this.board_zoom_by(1.0 / 1.25, cx))))
            .child(div().w(px(46.)).text_center().text_size(px(12.)).text_color(t.text_muted).child(format!("{}%", (open.zoom * 100.0).round())))
            .child(head_tool("board-zoom-in", "zoom-in").on_click(cx.listener(|this, _, _, cx| this.board_zoom_by(1.25, cx))))
            .child(head_tool("board-fit", "expand").on_click(cx.listener(|this, _, _, cx| this.board_fit(cx))));

        let mut moving = Vec::new();
        let mut shift = (0.0, 0.0);
        let mut erasing = Vec::new();
        let mut preview = None;
        match &open.gesture {
            Some(Gesture::Move { id, from, now }) => {
                moving = board.with_children(std::slice::from_ref(id));
                shift = (now.0 - from.0, now.1 - from.1);
            }
            Some(Gesture::Erase { ids }) => erasing = board.with_children(ids),
            Some(g @ (Gesture::Pen { .. } | Gesture::Shape { .. })) => preview = Some((open.tool, g.clone())),
            _ => {}
        }
        let scene = Scene {
            page: board.page(),
            board,
            camera: open.camera,
            zoom: open.zoom,
            dark: t.dark,
            accent: t.accent,
            frame_ink: t.text_muted,
            selected: open.selected.clone(),
            moving,
            shift,
            erasing,
            preview,
            colour: open.colour,
            size: open.size,
        };
        let cursor = match open.tool {
            Tool::Select => CursorStyle::Arrow,
            Tool::Text => CursorStyle::IBeam,
            _ => CursorStyle::Crosshair,
        };
        let view = cx.entity().downgrade();
        let surface = div().id("board-canvas").relative().flex_1().min_h_0().bg(t.surface_0).overflow_hidden().child(
            canvas(
                move |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |bounds: Bounds<Pixels>, hitbox: Hitbox, window, cx| {
                    window.set_cursor_style(cursor, &hitbox);
                    let origin = bounds.origin;
                    let _ = view.update(cx, |this, cx| {
                        if let Some(o) = this.open_board.as_mut() {
                            let first = o.canvas.is_none();
                            o.canvas = Some(bounds);
                            // Once the canvas has a size, everything is put in view.
                            if first {
                                cx.notify();
                            }
                        }
                    });
                    let hb = hitbox.clone();
                    let v = view.clone();
                    window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble && hb.is_hovered(window) {
                            let _ = v.update(cx, |this, cx| this.board_down(ev, origin, window, cx));
                        }
                    });
                    let v = view.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble {
                            let _ = v.update(cx, |this, cx| this.board_moved(ev.position, origin, cx));
                        }
                    });
                    let v = view.clone();
                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble {
                            let _ = v.update(cx, |this, cx| this.board_up(ev.position, origin, window, cx));
                        }
                    });
                    let hb = hitbox.clone();
                    let v = view.clone();
                    window.on_mouse_event(move |ev: &ScrollEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble && hb.is_hovered(window) {
                            let _ = v.update(cx, |this, cx| this.board_scroll(ev, origin, cx));
                        }
                    });
                    window.with_content_mask(Some(ContentMask { bounds }), |window| paint_scene(&scene, bounds, window, cx));
                },
            )
            .size_full(),
        );
        div().flex().flex_col().flex_1().min_w_0().h_full().child(head).child(bar).child(surface).into_any_element()
    }
}

/// The tools without an icon of their own get a small drawing of what they make.
fn tool_glyph(tool: Tool, glyph: &str, ink: Hsla) -> AnyElement {
    match tool {
        Tool::Select => div().text_size(px(17.)).text_color(ink).child("↖").into_any_element(),
        Tool::Pen => icon(glyph, 17., ink).into_any_element(),
        Tool::Highlight => div().w(px(16.)).h(px(7.)).rounded(px(2.)).bg(ink.opacity(0.6)).into_any_element(),
        Tool::Rect => div().size(px(15.)).rounded(px(2.)).border_2().border_color(ink).into_any_element(),
        Tool::Ellipse => div().w(px(17.)).h(px(13.)).rounded_full().border_2().border_color(ink).into_any_element(),
        Tool::Arrow => div().text_size(px(17.)).text_color(ink).child("→").into_any_element(),
        Tool::Text => div().text_size(px(16.)).font_weight(FontWeight::BOLD).text_color(ink).child("T").into_any_element(),
        Tool::Note => div().size(px(15.)).rounded(px(2.)).bg(ink.opacity(0.75)).into_any_element(),
        Tool::Eraser => div().w(px(15.)).h(px(10.)).rounded(px(3.)).border_2().border_color(ink).bg(ink.opacity(0.3)).into_any_element(),
    }
}

fn paint_line(window: &mut Window, points: &[Point<Pixels>], width: f32, colour: Hsla, dash: &str, smooth: bool) {
    if points.is_empty() {
        return;
    }
    if points.len() == 1 {
        let r = width.max(1.0) / 2.0;
        paint_ellipse(window, points[0], r, r, Some(colour), None, 0.0);
        return;
    }
    let mut builder = PathBuilder::stroke(px(width.max(0.5)));
    match dash {
        "dashed" => builder = builder.dash_array(&[px(width * 2.0 + 4.0), px(width * 2.0 + 4.0)]),
        "dotted" => builder = builder.dash_array(&[px(0.1), px(width * 2.0 + 2.0)]),
        _ => {}
    }
    builder.move_to(points[0]);
    if smooth && points.len() > 2 {
        for i in 1..points.len() - 1 {
            let mid = point((points[i].x + points[i + 1].x) / 2.0, (points[i].y + points[i + 1].y) / 2.0);
            builder.curve_to(mid, points[i]);
        }
        builder.line_to(*points.last().unwrap());
    } else {
        for p in &points[1..] {
            builder.line_to(*p);
        }
    }
    if let Ok(path) = builder.build() {
        window.paint_path(path, colour);
    }
}

fn paint_polygon(window: &mut Window, points: &[Point<Pixels>], fill: Option<Hsla>, stroke: Option<Hsla>, width: f32, dash: &str) {
    if points.len() < 2 {
        return;
    }
    if let Some(fill) = fill {
        let mut b = PathBuilder::fill();
        b.move_to(points[0]);
        for p in &points[1..] {
            b.line_to(*p);
        }
        b.close();
        if let Ok(path) = b.build() {
            window.paint_path(path, fill);
        }
    }
    if let Some(stroke) = stroke {
        let mut closed = points.to_vec();
        closed.push(points[0]);
        paint_line(window, &closed, width, stroke, dash, false);
    }
}

fn paint_ellipse(window: &mut Window, c: Point<Pixels>, rx: f32, ry: f32, fill: Option<Hsla>, stroke: Option<Hsla>, width: f32) {
    let points: Vec<Point<Pixels>> = (0..48).map(|i| {
        let a = i as f32 / 48.0 * std::f32::consts::TAU;
        point(c.x + px(rx * a.cos()), c.y + px(ry * a.sin()))
    }).collect();
    paint_polygon(window, &points, fill, stroke, width, "solid");
}

/// Words on the board: `at` is the top left, or the middle when `centre` is given a width.
fn paint_words(window: &mut Window, cx: &mut gpui::App, words: &str, at: Point<Pixels>, size: f32, colour: Hsla, wrap: Option<f32>, centre: Option<(f32, f32)>) {
    if words.trim().is_empty() || size < 2.0 {
        return;
    }
    let font = window.text_style().font();
    let run = TextRun { len: words.len(), font, color: colour, background_color: None, underline: None, strikethrough: None };
    let Ok(lines) = window.text_system().shape_text(SharedString::from(words.to_string()), px(size), &[run], wrap.map(px), None) else { return };
    let line_height = px(size * 1.3);
    let total: Pixels = lines.iter().map(|l| l.size(line_height).height).fold(px(0.), |a, b| a + b);
    let mut y = match centre {
        Some((_, h)) => at.y + px(h / 2.0) - total / 2.0,
        None => at.y,
    };
    for line in &lines {
        let (x, align, bounds) = match centre {
            Some((w, _)) => (at.x, TextAlign::Center, Some(Bounds { origin: point(at.x, y), size: gpui::size(px(w), line_height) })),
            None => (at.x, TextAlign::Left, None),
        };
        let _ = line.paint(point(x, y), line_height, align, bounds, window, cx);
        y += line.size(line_height).height;
    }
}

fn geo_points(geo: &str, w: f32, h: f32) -> Option<Vec<(f32, f32)>> {
    let poly = |n: usize, turn: f32| -> Vec<(f32, f32)> {
        (0..n).map(|i| {
            let a = turn + i as f32 / n as f32 * std::f32::consts::TAU;
            (w / 2.0 + w / 2.0 * a.cos(), h / 2.0 + h / 2.0 * a.sin())
        }).collect()
    };
    Some(match geo {
        "ellipse" | "oval" | "cloud" => return None,
        "triangle" => vec![(w / 2.0, 0.0), (w, h), (0.0, h)],
        "diamond" => vec![(w / 2.0, 0.0), (w, h / 2.0), (w / 2.0, h), (0.0, h / 2.0)],
        "pentagon" => poly(5, -std::f32::consts::FRAC_PI_2),
        "hexagon" => poly(6, 0.0),
        "octagon" => poly(8, std::f32::consts::PI / 8.0),
        "star" => (0..10).map(|i| {
            let a = -std::f32::consts::FRAC_PI_2 + i as f32 / 10.0 * std::f32::consts::TAU;
            let r = if i % 2 == 0 { 1.0 } else { 0.4 };
            (w / 2.0 + w / 2.0 * r * a.cos(), h / 2.0 + h / 2.0 * r * a.sin())
        }).collect(),
        "rhombus" => vec![(w * 0.25, 0.0), (w, 0.0), (w * 0.75, h), (0.0, h)],
        "rhombus-2" => vec![(0.0, 0.0), (w * 0.75, 0.0), (w, h), (w * 0.25, h)],
        "trapezoid" => vec![(w * 0.25, 0.0), (w * 0.75, 0.0), (w, h), (0.0, h)],
        "arrow-right" => vec![(0.0, h * 0.25), (w * 0.65, h * 0.25), (w * 0.65, 0.0), (w, h / 2.0), (w * 0.65, h), (w * 0.65, h * 0.75), (0.0, h * 0.75)],
        "arrow-left" => vec![(w, h * 0.25), (w * 0.35, h * 0.25), (w * 0.35, 0.0), (0.0, h / 2.0), (w * 0.35, h), (w * 0.35, h * 0.75), (w, h * 0.75)],
        "arrow-up" => vec![(w * 0.25, h), (w * 0.25, h * 0.35), (0.0, h * 0.35), (w / 2.0, 0.0), (w, h * 0.35), (w * 0.75, h * 0.35), (w * 0.75, h)],
        "arrow-down" => vec![(w * 0.25, 0.0), (w * 0.25, h * 0.65), (0.0, h * 0.65), (w / 2.0, h), (w, h * 0.65), (w * 0.75, h * 0.65), (w * 0.75, 0.0)],
        _ => vec![(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)],
    })
}

fn fill_of(fill: &str, colour: &str, dark: bool) -> Option<Hsla> {
    let p = tldraw::paint(colour, dark);
    match fill {
        "semi" => Some(hsla(tldraw::background(dark))),
        "solid" | "pattern" => Some(hsla(p.semi)),
        "fill" | "lined-fill" => Some(hsla(p.solid)),
        _ => None,
    }
}

fn paint_scene(scene: &Scene, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut gpui::App) {
    let origin = bounds.origin;
    let zoom = scene.zoom;
    let board = &scene.board;
    for s in board.in_order(&scene.page) {
        let mut place = board.place(&s.id);
        if scene.moving.contains(&s.id) {
            place.e += scene.shift.0;
            place.f += scene.shift.1;
        }
        let fade = if scene.erasing.contains(&s.id) { 0.3 } else { 1.0 };
        let alpha = (s.opacity * fade).clamp(0.0, 1.0);
        let ink = hsla(tldraw::paint(&s.colour, scene.dark).solid).opacity(alpha);
        paint_shape(scene, s, &place, ink, alpha, origin, window, cx);
    }
    // The shape picked.
    if let Some(sel) = &scene.selected {
        if let Some(mut r) = board.page_box(sel) {
            if scene.moving.contains(sel) {
                r = r.moved(scene.shift.0, scene.shift.1);
            }
            let r = r.grow(4.0 / zoom);
            let corners = [(r.x, r.y), (r.x + r.w, r.y), (r.x + r.w, r.y + r.h), (r.x, r.y + r.h)].map(|p| scene.screen(origin, p));
            paint_polygon(window, &corners, None, Some(scene.accent), 1.5, "solid");
        }
    }
    // What is being drawn.
    if let Some((tool, gesture)) = &scene.preview {
        let p = tldraw::paint(scene.colour, scene.dark);
        let stroke = tldraw::stroke_size(scene.size);
        match gesture {
            Gesture::Pen { points } => {
                let pts: Vec<Point<Pixels>> = points.iter().map(|p| scene.screen(origin, *p)).collect();
                if *tool == Tool::Highlight {
                    paint_line(window, &pts, (stroke * 2.0 + 1.0) * 5.0 * zoom, hsla(p.highlight).opacity(0.55), "solid", true);
                } else {
                    paint_line(window, &pts, (stroke * 2.0 + 1.0) * zoom, hsla(p.solid), "solid", true);
                }
            }
            Gesture::Shape { from, to } => {
                let ink = hsla(p.solid);
                match tool {
                    Tool::Arrow => paint_arrow(window, scene.screen(origin, *from), scene.screen(origin, *to), None, stroke * 2.0 * zoom, ink, false, true, "draw"),
                    Tool::Ellipse => {
                        let r = Rect::around([*from, *to].into_iter());
                        paint_ellipse(window, scene.screen(origin, (r.x + r.w / 2.0, r.y + r.h / 2.0)), r.w / 2.0 * zoom, r.h / 2.0 * zoom, None, Some(ink), stroke * 2.0 * zoom);
                    }
                    _ => {
                        let r = Rect::around([*from, *to].into_iter());
                        let corners = [(r.x, r.y), (r.x + r.w, r.y), (r.x + r.w, r.y + r.h), (r.x, r.y + r.h)].map(|q| scene.screen(origin, q));
                        paint_polygon(window, &corners, None, Some(ink), stroke * 2.0 * zoom, "solid");
                    }
                }
            }
            _ => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_arrow(window: &mut Window, a: Point<Pixels>, b: Point<Pixels>, control: Option<Point<Pixels>>, width: f32, ink: Hsla, head_start: bool, head_end: bool, dash: &str) {
    let mut builder = PathBuilder::stroke(px(width.max(0.5)));
    if dash == "dashed" {
        builder = builder.dash_array(&[px(width * 2.0 + 4.0), px(width * 2.0 + 4.0)]);
    } else if dash == "dotted" {
        builder = builder.dash_array(&[px(0.1), px(width * 2.0 + 2.0)]);
    }
    builder.move_to(a);
    match control {
        Some(c) => builder.curve_to(b, c),
        None => builder.line_to(b),
    }
    if let Ok(path) = builder.build() {
        window.paint_path(path, ink);
    }
    let length = (f32::from(b.x - a.x).powi(2) + f32::from(b.y - a.y).powi(2)).sqrt();
    let head = (8.0 + width * 3.0).min(length / 3.0);
    let mut heads = Vec::new();
    if head_end {
        heads.push((b, control.unwrap_or(a)));
    }
    if head_start {
        heads.push((a, control.unwrap_or(b)));
    }
    for (tip, from) in heads {
        let (dx, dy) = (f32::from(tip.x - from.x), f32::from(tip.y - from.y));
        let len = (dx * dx + dy * dy).sqrt().max(0.001);
        let (ux, uy) = (dx / len, dy / len);
        for side in [-0.45f32, 0.45] {
            let (s, c) = side.sin_cos();
            let (rx, ry) = (ux * c - uy * s, ux * s + uy * c);
            paint_line(window, &[point(tip.x - px(rx * head), tip.y - px(ry * head)), tip], width, ink, "solid", false);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_shape(scene: &Scene, s: &Shape, place: &tldraw::Affine, ink: Hsla, alpha: f32, origin: Point<Pixels>, window: &mut Window, cx: &mut gpui::App) {
    let to_screen = |p: (f32, f32)| scene.screen(origin, place.apply(p));
    let zoom = scene.zoom;
    let stroke = tldraw::stroke_size(&s.size) * s.scale;
    let paint = tldraw::paint(&s.colour, scene.dark);
    match &s.kind {
        Kind::Draw { lines, closed, fill, highlight } => {
            for line in lines {
                let pts: Vec<Point<Pixels>> = line.iter().map(|p| to_screen(*p)).collect();
                if *closed && fill != "none" {
                    paint_polygon(window, &pts, fill_of(fill, &s.colour, scene.dark).map(|f| f.opacity(alpha)), None, 0.0, "solid");
                }
                if *highlight {
                    paint_line(window, &pts, (stroke * 2.0 + 1.0) * 5.0 * zoom, hsla(paint.highlight).opacity(0.55 * alpha), "solid", true);
                } else {
                    let dash = if s.dash == "draw" { "solid" } else { s.dash.as_str() };
                    paint_line(window, &pts, (stroke * 2.0 + 1.0) * zoom, ink, dash, true);
                }
            }
        }
        Kind::Geo { geo, w, h, fill, label } => {
            let dash = if s.dash == "draw" { "solid" } else { s.dash.as_str() };
            let fill = fill_of(fill, &s.colour, scene.dark).map(|f| f.opacity(alpha));
            match geo_points(geo, *w, *h) {
                Some(points) => {
                    let pts: Vec<Point<Pixels>> = points.into_iter().map(to_screen).collect();
                    paint_polygon(window, &pts, fill, Some(ink), stroke * 2.0 * zoom, dash);
                }
                None => {
                    let pts: Vec<Point<Pixels>> = (0..64).map(|i| {
                        let a = i as f32 / 64.0 * std::f32::consts::TAU;
                        to_screen((w / 2.0 + w / 2.0 * a.cos(), h / 2.0 + h / 2.0 * a.sin()))
                    }).collect();
                    paint_polygon(window, &pts, fill, Some(ink), stroke * 2.0 * zoom, dash);
                }
            }
            let tl = to_screen((0.0, 0.0));
            let label_ink = hsla(tldraw::paint(&s.label_colour, scene.dark).solid).opacity(alpha);
            paint_words(window, cx, label, tl, tldraw::label_size(&s.size) * s.scale * zoom, label_ink, Some((w - 16.0).max(10.0) * zoom), Some((w * zoom, h * zoom)));
        }
        Kind::Text { words, w, auto } => {
            let size = tldraw::font_size(&s.size) * s.scale * zoom;
            let wrap = if *auto { None } else { Some(w * zoom) };
            paint_words(window, cx, words, to_screen((0.0, 0.0)), size, ink, wrap, None);
        }
        Kind::Note { words, h } => {
            let side = tldraw::NOTE_SIDE * s.scale;
            let corners = [(0.0, 0.0), (side, 0.0), (side, h * s.scale), (0.0, h * s.scale)].map(to_screen);
            paint_polygon(window, &corners, Some(hsla(paint.note).opacity(alpha)), None, 0.0, "solid");
            let tl = to_screen((0.0, 0.0));
            paint_words(window, cx, words, tl, tldraw::label_size(&s.size) * s.scale * zoom, hsla(paint.note_text).opacity(alpha), Some((side - 32.0) * zoom), Some((side * zoom, h * s.scale * zoom)));
        }
        Kind::Arrow { bend, head_start, head_end, label, start, end } => {
            let Some((mut a, mut b)) = scene.board.arrow_ends(s) else { return };
            if scene.moving.contains(&s.id) {
                a = (a.0 + scene.shift.0, a.1 + scene.shift.1);
                b = (b.0 + scene.shift.0, b.1 + scene.shift.1);
            }
            let _ = (start, end);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len = (dx * dx + dy * dy).sqrt().max(0.001);
            let control = if bend.abs() > 0.5 {
                let mid = ((a.0 + b.0) / 2.0 + dy / len * bend, (a.1 + b.1) / 2.0 - dx / len * bend);
                Some(scene.screen(origin, (2.0 * mid.0 - (a.0 + b.0) / 2.0, 2.0 * mid.1 - (a.1 + b.1) / 2.0)))
            } else {
                None
            };
            let dash = if s.dash == "draw" { "solid" } else { s.dash.as_str() };
            paint_arrow(window, scene.screen(origin, a), scene.screen(origin, b), control, stroke * 2.0 * zoom, ink, *head_start, *head_end, dash);
            if !label.is_empty() {
                let mid = scene.screen(origin, ((a.0 + b.0) / 2.0 - 60.0, (a.1 + b.1) / 2.0 - 20.0));
                paint_words(window, cx, label, mid, tldraw::label_size(&s.size) * 0.9 * zoom, ink, Some(120.0 * zoom), Some((120.0 * zoom, 40.0 * zoom)));
            }
        }
        Kind::Line { points } => {
            let pts: Vec<Point<Pixels>> = points.iter().map(|p| to_screen(*p)).collect();
            let dash = if s.dash == "draw" { "solid" } else { s.dash.as_str() };
            paint_line(window, &pts, stroke * 2.0 * zoom, ink, dash, false);
        }
        Kind::Frame { w, h, name } => {
            let corners = [(0.0, 0.0), (*w, 0.0), (*w, *h), (0.0, *h)].map(to_screen);
            paint_polygon(window, &corners, Some(hsla(tldraw::background(scene.dark)).opacity(0.5 * alpha)), Some(scene.frame_ink.opacity(alpha)), 1.0, "solid");
            let tl = to_screen((0.0, 0.0));
            paint_words(window, cx, if name.is_empty() { "Frame" } else { name }, point(tl.x, tl.y - px(20.)), 12.0, scene.frame_ink, None, None);
        }
        Kind::Group | Kind::Other => {}
    }
}
