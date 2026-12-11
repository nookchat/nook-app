//! The panel at the right of the chat, in place of the people list: search, the pins, the
//! threads, and one thread open with its own message box.

use std::sync::Arc;

use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, SharedString, Window};
use nook_core::log::Message;
use nook_core::space::Space;

use crate::app::NookApp;
use crate::theme::{theme, DISPLAY};
use crate::widgets::{avatar, clock, day, icon, icon_button};

#[derive(Clone, Debug, PartialEq)]
pub enum Side {
    Search,
    Pins,
    Threads,
    /// A thread, by the message it hangs from.
    Thread(String),
    /// The sounds people added, to play in the voice channel.
    Board,
}

/// The most results search shows.
const MOST_FOUND: usize = 80;

impl NookApp {
    pub fn open_side(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        if self.side.as_ref() == Some(&side) {
            self.side = None;
            crate::widgets::input::focus(&self.composer, window, cx);
        } else {
            match &side {
                Side::Search => crate::widgets::input::focus(&self.search_input, window, cx),
                Side::Thread(_) => {
                    self.thread_composer.update(cx, |c, cx| c.clear(cx));
                    crate::widgets::input::focus(&self.thread_composer, window, cx);
                }
                Side::Board => {
                    if let Some(space) = self.space() {
                        crate::sounds::warm(&space);
                    }
                }
                _ => {}
            }
            self.side = Some(side);
        }
        cx.notify();
    }

    pub fn close_side(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.side = None;
        crate::widgets::input::focus(&self.composer, window, cx);
        cx.notify();
    }

    /// Opens a message's channel and brings the message into view.
    pub fn jump_to(&mut self, m: &Message, window: &mut Window, cx: &mut Context<Self>) {
        self.jump = Some(m.id.clone());
        self.pick_channel(m.channel.clone(), window, cx);
        cx.notify();
    }

    /// After the list is rebuilt: a message asked for is scrolled to.
    pub fn take_jump(&mut self) {
        if let Some(id) = self.jump.take() {
            if let Some(i) = self.by_id.get(&id) {
                self.list.scroll_to_reveal_item(*i);
            }
        }
    }

    /// A reply in the open thread.
    pub fn send_in_thread(&mut self, cx: &mut Context<Self>) {
        let Some(Side::Thread(root)) = self.side.clone() else { return };
        let Some(space) = self.space() else { return };
        let text = self.thread_composer.read(cx).text().trim_end().to_string();
        if text.trim().is_empty() {
            return;
        }
        let channel = {
            let chat = space.chat.lock();
            let channel = chat.log.messages().iter().find(|m| m.id == root).map(|m| m.channel.clone());
            match channel {
                Some(c) if chat.log.may_talk(&chat.me, &c) => c,
                Some(_) => {
                    drop(chat);
                    self.say("You can't write in this channel.", cx);
                    return;
                }
                None => return,
            }
        };
        space.write(|c| c.say(&text, &channel, Some(&root), true, false, &[]));
        self.thread_composer.update(cx, |c, cx| c.clear(cx));
        cx.notify();
    }

    pub fn render_side(&mut self, space: &Arc<Space>, side: Side, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let (title, body): (&str, AnyElement) = match &side {
            Side::Search => ("Search", self.side_search(space, window, cx)),
            Side::Pins => ("Pinned", self.side_pins(space, cx)),
            Side::Threads => ("Threads", self.side_threads(space, cx)),
            Side::Thread(root) => ("Thread", self.side_thread(space, root, window, cx)),
            Side::Board => ("Soundboard", self.side_board(space, cx)),
        };
        div()
            .w(px(340.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(t.pane())
            .border_l_1()
            .border_color(t.border)
            .child(
                div()
                    .h(px(56.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(16.))
                    .border_b_1()
                    .border_color(t.border)
                    .when(matches!(side, Side::Thread(_)), |d| {
                        d.child(icon_button("side-back", "chevron-left", 16., cx).on_click(cx.listener(|this, _, window, cx| this.open_side(Side::Threads, window, cx))))
                    })
                    .child(div().flex_1().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(17.)).child(title))
                    .child(icon_button("side-close", "close", 14., cx).on_click(cx.listener(|this, _, window, cx| this.close_side(window, cx)))),
            )
            .child(body)
            .into_any_element()
    }

    /// One message as a card in the panel: who, where, when, and its words.
    fn side_card(&self, m: &Arc<Message>, show_channel: bool, open: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let (name, picture) = self
            .space()
            .map(|s| {
                let chat = s.chat.lock();
                (chat.log.names().get(&m.author).cloned().unwrap_or_else(|| m.name.clone()), chat.log.avatars().get(&m.author).cloned().unwrap_or_default())
            })
            .unwrap_or_default();
        let words = if m.retracted { "This message was deleted.".to_string() } else { crate::format::preview(&m.text, &[]).text };
        let files = m.files.len();
        div()
            .id(SharedString::from(format!("side-{}", m.id)))
            .flex()
            .gap(px(10.))
            .p(px(10.))
            .rounded(px(10.))
            .cursor_pointer()
            .hover(move |s| s.bg(t.hover()))
            .on_click(cx.listener(move |this, _, window, cx| open(this, window, cx)))
            .child(avatar(&m.author, &name, &picture, 32., cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .items_baseline()
                            .child(div().flex_none().max_w(px(150.)).truncate().font_weight(FontWeight::SEMIBOLD).text_size(px(14.)).text_color(t.name_colour(&m.author)).child(name))
                            .when(show_channel, |d| d.child(div().flex_none().text_size(px(12.)).text_color(t.text_muted).child(format!("#{}", m.channel))))
                            .child(div().min_w_0().truncate().text_size(px(11.5)).text_color(t.text_muted).child(format!("{} {}", day(m.at), clock(m.at)))),
                    )
                    .when(!words.is_empty(), |d| d.child(div().text_size(px(13.5)).line_height(px(19.)).text_color(t.text_secondary).line_clamp(4).child(words)))
                    .when(files > 0, |d| d.child(div().flex().gap(px(4.)).items_center().text_size(px(12.5)).text_color(t.text_muted).child(icon("paperclip", 12., t.text_muted)).child(if files == 1 { m.files[0].name.clone() } else { format!("{files} files") }))),
            )
    }

    fn side_search(&mut self, space: &Arc<Space>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let query = self.search_input.read(cx).text().trim().to_lowercase();
        let focused = self.search_input.read(cx).focus_handle_ref().is_focused(window);
        let found: Vec<Arc<Message>> = if query.is_empty() {
            Vec::new()
        } else {
            let chat = space.chat.lock();
            let me = chat.me.clone();
            let names = chat.log.names();
            chat.log
                .messages()
                .iter()
                .rev()
                .filter(|m| !m.retracted && chat.log.may_enter(&me, &m.channel, false))
                .filter(|m| m.text.to_lowercase().contains(&query) || m.files.iter().any(|f| f.name.to_lowercase().contains(&query)) || names.get(&m.author).is_some_and(|n| n.to_lowercase() == query))
                .take(MOST_FOUND)
                .cloned()
                .collect()
        };
        let mut list = div().id("side-found").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().p(px(8.));
        if query.is_empty() {
            list = list.child(div().p(px(12.)).text_size(px(13.5)).text_color(t.text_muted).child("Words from a message, a file's name, or a person's name."));
        } else if found.is_empty() {
            list = list.child(div().p(px(12.)).text_size(px(13.5)).text_color(t.text_muted).child("Nothing found."));
        } else {
            list = list.child(div().px(px(10.)).py(px(4.)).text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(t.text_muted).child(if found.len() >= MOST_FOUND { format!("The newest {MOST_FOUND}") } else { format!("{} found", found.len()) }));
            for m in &found {
                let target = m.clone();
                list = list.child(self.side_card(m, true, move |this, window, cx| this.jump_to(&target, window, cx), cx));
            }
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(div().p(px(12.)).child(crate::widgets::field_frame(focused, cx).child(icon("search", 15., t.text_muted)).child(div().flex_1().child(self.search_input.clone()))))
            .child(list)
            .into_any_element()
    }

    fn side_pins(&mut self, space: &Arc<Space>, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let channel = self.channel_in(space);
        let pins: Vec<Arc<Message>> = space.chat.lock().log.messages_in(&channel).iter().rev().filter(|m| m.pinned && !m.retracted).cloned().collect();
        let mut list = div().id("side-pins").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().p(px(8.));
        if pins.is_empty() {
            list = list.child(div().p(px(12.)).text_size(px(13.5)).text_color(t.text_muted).child("Nothing is pinned here yet. Pin a message from its menu."));
        }
        for m in &pins {
            let target = m.clone();
            list = list.child(self.side_card(m, false, move |this, window, cx| this.jump_to(&target, window, cx), cx));
        }
        list.into_any_element()
    }

    fn side_board(&mut self, space: &Arc<Space>, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let (sounds, groups, can) = {
            let chat = space.chat.lock();
            (chat.log.board_sounds(), chat.log.board_groups(), chat.can("soundboard"))
        };
        let in_voice = nook_media::voice::voice_of(&space.room.id).and_then(|v| v.here()).is_some();
        let mut list = div().id("side-board").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(4.)).p(px(12.));
        if can {
            list = list.child(self.board_tools(space, cx));
        }
        let keeping = self.board.keeping && can;
        let hint = if !can {
            Some("Your level cannot use the soundboard.")
        } else if sounds.is_empty() {
            Some("Nobody has added a sound here yet. Add one from a sound or video file, or a YouTube link.")
        } else if keeping {
            Some("Press a sound or a group to rename it, move it or take it off.")
        } else if !in_voice {
            Some("Join a voice channel to play sounds. Only the people in it hear them.")
        } else {
            None
        };
        if let Some(hint) = hint {
            list = list.child(div().p(px(4.)).pb(px(8.)).text_size(px(13.)).text_color(t.text_muted).child(hint));
        }
        if !sounds.is_empty() && !keeping {
            list = list.child(div().px(px(4.)).pb(px(8.)).text_size(px(12.)).text_color(t.text_muted).child("Right click a sound to hear it yourself first."));
        }
        // Sounds in no group first, then each group in its order.
        let mut sections: Vec<(Option<nook_core::log::BoardGroup>, Vec<_>)> = vec![(None, sounds.iter().filter(|s| s.group.is_empty() || !groups.iter().any(|g| g.id == s.group)).cloned().collect())];
        for g in groups.iter() {
            sections.push((Some(g.clone()), sounds.iter().filter(|s| s.group == g.id).cloned().collect()));
        }
        for (group, items) in sections {
            // An empty group shows only while the board is being kept, so it can be filled or taken off.
            if items.is_empty() && !(keeping && group.is_some()) {
                continue;
            }
            if let Some(g) = group {
                let title = format!("{} {}", g.emoji, g.label).trim().to_string();
                let mine = keeping && crate::sound_maker::may_change(space, &g.maker);
                list = list.child(
                    div()
                        .id(SharedString::from(format!("group-{}", g.id)))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .pt(px(10.))
                        .pb(px(2.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_muted)
                        .child(title)
                        .when(mine, |d| {
                            d.cursor_pointer().child(icon("edit", 12., t.text_muted)).on_click(cx.listener(move |this, _, window, cx| this.edit_group(Some(&g), window, cx)))
                        }),
                );
            }
            let mut grid = div().flex().flex_wrap().gap(px(6.));
            for s in items {
                let id = s.id.clone();
                let preview_id = s.id.clone();
                let mine = keeping && crate::sound_maker::may_change(space, &s.maker);
                let sound = s.clone();
                grid = grid.child(
                    div()
                        .id(SharedString::from(format!("sound-{}", s.id)))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(8.))
                        .bg(t.surface_1)
                        .border_1()
                        .border_color(t.border)
                        .text_size(px(13.5))
                        .when(keeping, |d| d.cursor_pointer().hover(|s| s.bg(t.surface_2)).when(!mine, |d| d.opacity(0.55)))
                        .when(!keeping && can && in_voice, |d| d.cursor_pointer().hover(|s| s.bg(t.surface_2)))
                        .when(!keeping && !(can && in_voice), |d| d.opacity(0.55))
                        .child(div().text_size(px(16.)).child(if s.emoji.is_empty() { "🔊".to_string() } else { s.emoji.clone() }))
                        .child(div().max_w(px(200.)).truncate().child(s.label.clone()))
                        .when(mine, |d| d.child(icon("edit", 12., t.text_muted)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if this.board.keeping {
                                if let Some(space) = this.space() {
                                    if crate::sound_maker::may_change(&space, &sound.maker) {
                                        this.edit_sound(&sound, window, cx);
                                    }
                                }
                            } else {
                                this.play_sound(&id, cx);
                            }
                        }))
                        .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, _, _, cx| {
                            if let Some(space) = this.space() {
                                crate::sounds::preview(&space, &preview_id);
                            }
                            cx.stop_propagation();
                        })),
                );
            }
            list = list.child(grid);
        }
        list.into_any_element()
    }

    pub fn play_sound(&mut self, board_id: &str, cx: &mut Context<Self>) {
        let Some(space) = self.space() else { return };
        if let Err(why) = crate::sounds::send(&space, board_id) {
            self.say(why, cx);
        }
    }

    fn side_threads(&mut self, space: &Arc<Space>, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let channel = self.channel_in(space);
        let threads: Vec<_> = space.chat.lock().log.threads().iter().filter(|th| th.root.channel == channel).cloned().collect();
        let mut list = div().id("side-threads").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().p(px(8.));
        if threads.is_empty() {
            list = list.child(div().p(px(12.)).text_size(px(13.5)).text_color(t.text_muted).child("No threads here yet. Start one from a message's menu."));
        }
        for th in &threads {
            let root = th.root.id.clone();
            list = list.child(self.side_card(&th.root, false, move |this, window, cx| this.open_side(Side::Thread(root.clone()), window, cx), cx)).child(
                div().pl(px(52.)).pb(px(6.)).text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.accent_text).child(if th.replies == 1 { "1 reply".to_string() } else { format!("{} replies", th.replies) }),
            );
        }
        list.into_any_element()
    }

    fn side_thread(&mut self, space: &Arc<Space>, root: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let (first, replies) = {
            let chat = space.chat.lock();
            let first = chat.log.messages().iter().find(|m| m.id == root).cloned();
            (first, chat.log.thread(root))
        };
        let focused = self.thread_composer.read(cx).focus_handle_ref().is_focused(window);
        let mut list = div().id("side-thread").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().p(px(8.));
        if let Some(first) = &first {
            let target = first.clone();
            list = list.child(self.side_card(first, false, move |this, window, cx| this.jump_to(&target, window, cx), cx)).child(div().mx(px(10.)).my(px(6.)).h(px(1.)).bg(t.border));
        }
        for m in replies.iter().filter(|m| m.id != root) {
            list = list.child(self.side_card(m, false, |_, _, _| {}, cx));
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(list)
            .child(div().p(px(12.)).child(crate::widgets::field_frame(focused, cx).child(div().flex_1().py(px(6.)).child(self.thread_composer.clone()))))
            .into_any_element()
    }
}
