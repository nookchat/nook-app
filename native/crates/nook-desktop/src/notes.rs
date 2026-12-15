//! Notes: a shared page of markdown in a space. Write on the left, read it on the right; what you
//! write goes out after a short pause, and what others change comes in, merged with yours.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{div, prelude::*, px, relative, AnyElement, Context, FontWeight, SharedString, Window};
use nook_core::log::NoteInfo;
use nook_core::space::Space;

use crate::app::NookApp;
use crate::format::Reader;
use crate::theme::{mono, theme};
use crate::widgets::icon;

/// A pause this long in the typing sends what was written.
const SAVE_AFTER: Duration = Duration::from_millis(400);
/// And typing that does not pause is sent this often, so others see it as it comes.
const SAVE_WITHIN: Duration = Duration::from_millis(1500);

/// The note open in a space.
pub struct OpenNote {
    pub room: String,
    pub id: String,
    /// The version the editor was last in step with, and its text. What differs is ours.
    base: String,
    was: String,
    /// When the oldest change not yet sent was made.
    dirty_since: Option<Instant>,
    /// Which change to the editor this is, so a pause is counted from the last one.
    typed: u64,
    /// The box has had the focus since the note opened: before that, there is no cursor to show.
    touched: bool,
}

fn find(space: &Space, id: &str) -> Option<NoteInfo> {
    space.chat.lock().log.notes().iter().find(|n| n.id == id).cloned()
}

impl NookApp {
    /// The note open in this space, if one is.
    pub fn note_in(&self, space: &Space) -> Option<String> {
        self.open_note.as_ref().filter(|n| n.room == space.room.id).map(|n| n.id.clone())
    }

    pub fn open_note_page(&mut self, space: &Arc<Space>, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.save_note_now(cx);
        self.open_board = None;
        let Some(note) = find(space, &id) else { return };
        self.note_editor.update(cx, |f, cx| f.open_text(note.text.clone(), cx));
        self.open_note = Some(OpenNote { room: space.room.id.clone(), id, base: note.version.clone(), was: note.text.clone(), dirty_since: None, typed: 0, touched: false });
        self.side = None;
        self.note_reader.set_offset(gpui::point(px(0.), px(0.)));
        crate::widgets::input::focus(&self.note_editor, window, cx);
        cx.notify();
    }

    pub fn close_note(&mut self, cx: &mut Context<Self>) {
        self.save_note_now(cx);
        self.open_note = None;
        cx.notify();
    }

    /// The editor changed: send it after a pause, or now if typing has gone on a while.
    pub fn note_typed(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.open_note.as_mut() else { return };
        let now = Instant::now();
        let since = *open.dirty_since.get_or_insert(now);
        open.typed += 1;
        let typed = open.typed;
        if now.duration_since(since) >= SAVE_WITHIN {
            self.save_note_now(cx);
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |this, cx| {
                if this.open_note.as_ref().is_some_and(|n| n.typed == typed) {
                    this.save_note_now(cx);
                }
            });
        })
        .detach();
    }

    /// The writing side scrolled: the reading side shows the same part of the note.
    pub fn note_scrolled(&mut self, cx: &mut Context<Self>) {
        let part = self.note_editor.read(cx).scrolled_part();
        let most = self.note_reader.max_offset().y;
        self.note_reader.set_offset(gpui::point(px(0.), -most * part));
        cx.notify();
    }

    /// Sends what is written and not yet sent, as the parts that changed.
    pub fn save_note_now(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.open_note.as_mut() else { return };
        if open.dirty_since.take().is_none() {
            return;
        }
        let Some(space) = nook_core::registry::get(&open.room) else { return };
        let text = self.note_editor.read(cx).text().to_string();
        if text == open.was {
            return;
        }
        let (id, base, was) = (open.id.clone(), open.base.clone(), open.was.clone());
        space.write(|c| c.edit_note(&id, &base, &was, &text));
        // In step with the note as it now is, which has others' changes in it too.
        if let Some(note) = find(&space, &id) {
            open.base = note.version.clone();
            open.was = note.text.clone();
            if note.text != text {
                self.note_editor.update(cx, |f, cx| f.take_text(&note.text, cx));
            }
        }
    }

    /// Takes in what others wrote, when nothing of ours is waiting to go.
    fn follow_note(&mut self, note: &NoteInfo, cx: &mut Context<Self>) {
        let Some(open) = self.open_note.as_mut() else { return };
        if open.dirty_since.is_some() || note.version == open.base {
            return;
        }
        open.base = note.version.clone();
        open.was = note.text.clone();
        let text = note.text.clone();
        if self.note_editor.read(cx).text() != text {
            self.note_editor.update(cx, |f, cx| f.take_text(&text, cx));
        }
    }

    /// Tells the space where the cursor is in the open note, or that the note closed.
    pub fn tell_note_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.open_note.as_ref().map(|n| (n.room.clone(), n.id.clone()));
        // A note closed, or one in another space opened: the space it was in hears it closed.
        if let Some(was) = self.note_cursor_room.clone() {
            if open.as_ref().is_none_or(|(room, _)| *room != was) {
                if let Some(space) = nook_core::registry::get(&was) {
                    crate::note_cursors::say(&space, None, None);
                }
                self.note_cursor_room = None;
            }
        }
        let Some((room, id)) = open else { return };
        let Some(space) = nook_core::registry::get(&room) else { return };
        let editor = self.note_editor.read(cx);
        let focused = editor.focus_handle_ref().is_focused(window);
        let (anchor, head) = editor.selection();
        let text = editor.text();
        let places = (crate::note_cursors::units_of(text, anchor), crate::note_cursors::units_of(text, head));
        let Some(open) = self.open_note.as_mut() else { return };
        open.touched |= focused;
        crate::note_cursors::say(&space, Some(&id), open.touched.then_some(places));
        self.note_cursor_room = Some(room);
    }

    /// Makes a note with this title and opens it.
    pub fn make_note(&mut self, title: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(space) = self.space() else { return };
        let id = nook_core::bytes::random_hex(8);
        let title = if title.trim().is_empty() { "Untitled" } else { title.trim() };
        space.write(|c| c.save_note(&id, Some(title), Some(""), None));
        self.open_note_page(&space, id, window, cx);
    }

    pub fn rename_note(&mut self, title: &str, cx: &mut Context<Self>) {
        let Some(space) = self.space() else { return };
        let Some(id) = self.note_in(&space) else { return };
        let title = if title.trim().is_empty() { "Untitled" } else { title.trim() };
        space.write(|c| c.save_note(&id, Some(title), None, None));
        cx.notify();
    }

    pub fn delete_note(&mut self, cx: &mut Context<Self>) {
        let Some(space) = self.space() else { return };
        let Some(id) = self.note_in(&space) else { return };
        self.open_note = None;
        space.write(|c| c.drop_note(&id));
        cx.notify();
    }

    pub fn render_note(&mut self, space: &Arc<Space>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let Some(id) = self.note_in(space) else { return div().into_any_element() };
        let Some(note) = find(space, &id) else {
            // Deleted while open.
            self.open_note = None;
            return div().into_any_element();
        };
        self.follow_note(&note, cx);
        let text = self.note_editor.read(cx).text().to_string();
        let (names, me, auth) = {
            let chat = space.chat.lock();
            let names: Vec<(String, String)> = chat.log.names().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            (names, chat.me.clone(), chat.log.authority())
        };
        // The others in this note, each in their own colour.
        let others: Vec<crate::widgets::input::OtherCursor> = crate::note_cursors::in_note(space, &id, &me)
            .into_iter()
            .filter(|(_, s, _)| *s >= 0)
            .map(|(key, s, e)| {
                let name = names.iter().find(|(k, _)| *k == key).map(|(_, n)| n.clone()).unwrap_or_else(|| key.chars().take(8).collect());
                let hue = crate::theme::Theme::hue_of(&key) / 360.0;
                crate::widgets::input::OtherCursor {
                    start: crate::note_cursors::byte_of(&text, s),
                    end: crate::note_cursors::byte_of(&text, e),
                    colour: gpui::hsla(hue, 0.62, if t.dark { 0.6 } else { 0.45 }, 1.0),
                    name: name.into(),
                }
            })
            .collect();
        if self.note_editor.read(cx).others != others {
            self.note_editor.update(cx, |f, cx| {
                f.others = others;
                cx.notify();
            });
        }
        let blocks = Reader { names: &names, me: &me, auth: Some(&auth) }.blocks(&text);
        let mut reading = div().flex().flex_col().gap(px(10.));
        let opened = std::collections::HashSet::new();
        for (bi, block) in blocks.into_iter().enumerate() {
            reading = reading.child(self.render_block(&format!("{}{id}", crate::select::NOTE), bi, block, &t, &opened, cx));
        }
        if text.trim().is_empty() {
            reading = reading.child(div().text_color(t.text_muted).child("Nothing here yet. Write on the left: it reads here."));
        }
        let saving = self.open_note.as_ref().is_some_and(|n| n.dirty_since.is_some());
        let by = space.chat.lock().log.names().get(&note.by).cloned().unwrap_or_default();
        let status = if saving { "Saving…".to_string() } else if by.is_empty() { "Saved".to_string() } else { format!("Saved · last changed by {by}") };
        let focused = self.note_editor.read(cx).focus_handle_ref().is_focused(window);

        let tool = |id: &'static str, glyph: &'static str| {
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
        let markdown = text.clone();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                div()
                    .flex_none()
                    .h(px(56.))
                    .px(px(20.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .border_b_1()
                    .border_color(t.border)
                    .child(icon("file", 18., t.text_secondary))
                    .child(div().min_w_0().truncate().font_family(crate::theme::DISPLAY).font_weight(FontWeight::BOLD).text_size(px(19.)).child(note.title.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(t.text_muted).child(status))
                    .child(tool("note-rename", "edit").on_click(cx.listener(|this, _, window, cx| this.open_dialog(crate::app::Dialog::RenameNote, window, cx))))
                    .child(tool("note-copy", "copy").on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(markdown.clone()));
                        this.say("Copied the markdown.", cx);
                    })))
                    .child(tool("note-delete", "trash").on_click(cx.listener(|this, _, window, cx| this.open_dialog(crate::app::Dialog::DeleteNote, window, cx))))
                    .child(tool("note-close", "close").on_click(cx.listener(|this, _, _, cx| this.close_note(cx)))),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .flex_1()
                            .flex_basis(relative(0.))
                            .min_w_0()
                            .h_full()
                            .border_r_1()
                            .border_color(t.border)
                            .bg(if focused { t.surface_1 } else { t.surface_0 })
                            .font_family(mono())
                            .text_size(px(14.))
                            .line_height(px(22.))
                            .child(self.note_editor.clone()),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .flex_basis(relative(0.))
                            .min_w_0()
                            .h_full()
                            .child(self.select_layer(crate::select::Area::Note, cx))
                            .child(div().id(SharedString::from(format!("note-read-{id}"))).size_full().overflow_y_scroll().track_scroll(&self.note_reader).px(px(28.)).py(px(18.)).child(reading)),
                    ),
            )
            .into_any_element()
    }
}
