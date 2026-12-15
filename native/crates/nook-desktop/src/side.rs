//! The panel at the right of the chat, in place of the people list: search, the pins, the
//! threads, and one thread open with its own message box.

use std::sync::Arc;

use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, SharedString, Window};
use nook_core::log::Message;
use nook_core::space::Space;
use nook_core::words::known_names;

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
                _ => {}
            }
            self.thread_drawn = Default::default();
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
                // Away from the newest, or the list would go straight back to it.
                self.list.pause_following_tail();
                self.list.scroll_to_reveal_item(*i);
            }
        }
    }

    /// A reply in the open thread.
    pub fn send_in_thread(&mut self, cx: &mut Context<Self>) {
        let Some(Side::Thread(root)) = self.side.clone() else { return };
        let Some(space) = self.space() else { return };
        let text = crate::emoji::with_emoji(self.thread_composer.read(cx).text().trim_end());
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
                        d.child(icon_button("side-back", "chevron-left", 16., cx).tooltip(crate::emoji::gpui_tooltip("All threads")).on_click(cx.listener(|this, _, window, cx| this.open_side(Side::Threads, window, cx))))
                    })
                    .child(div().flex_1().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(17.)).child(title))
                    .child(icon_button("side-close", "close", 14., cx).tooltip(crate::emoji::gpui_tooltip("Close")).on_click(cx.listener(|this, _, window, cx| this.close_side(window, cx)))),
            )
            .child(body)
            .into_any_element()
    }

    /// One message as a card in the panel: who, where, when, and its words.
    fn side_card(&self, m: &Arc<Message>, show_channel: bool, in_thread: bool, open: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let (name, picture) = self
            .space()
            .map(|s| {
                let chat = s.chat.lock();
                (chat.log.names().get(&m.author).cloned().unwrap_or_else(|| m.name.clone()), chat.log.avatars().get(&m.author).cloned().unwrap_or_default())
            })
            .unwrap_or_default();
        let words = if m.retracted { "This message was deleted.".to_string() } else { crate::format::preview(&m.text, &[], None).text };
        let files = m.files.len();
        div()
            .id(SharedString::from(format!("side-{}", m.id)))
            .flex()
            .gap(px(10.))
            .p(px(10.))
            .rounded(px(10.))
            .cursor_pointer()
            .hover(move |s| s.bg(t.hover()))
            .on_click(cx.listener(move |this, _, window, cx| {
                // Letting go of a drag over its words is not a click on it.
                if !this.select.dragged {
                    open(this, window, cx)
                }
            }))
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
                    .when(!words.is_empty(), |d| {
                        let card = div().text_size(px(13.5)).line_height(px(19.)).text_color(t.text_secondary);
                        // In a thread its words are read, and picked, where they are.
                        d.child(if in_thread { card.child(self.plain_words(&format!("{}{}", crate::select::SIDE, m.id), crate::select::plain_piece(0, words), &t)) } else { card.line_clamp(4).child(words) })
                    })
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
        let mut list = div().id("side-found").track_scroll(&self.scroll("side-found")).flex_1().min_h_0().overflow_y_scroll().flex().flex_col().p(px(8.));
        if query.is_empty() {
            list = list.child(div().p(px(12.)).text_size(px(13.5)).text_color(t.text_muted).child("Words from a message, a file's name, or a person's name."));
        } else if found.is_empty() {
            list = list.child(div().p(px(12.)).text_size(px(13.5)).text_color(t.text_muted).child("Nothing found."));
        } else {
            list = list.child(div().px(px(10.)).py(px(4.)).text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(t.text_muted).child(if found.len() >= MOST_FOUND { format!("The newest {MOST_FOUND}") } else { format!("{} found", found.len()) }));
            for m in &found {
                let target = m.clone();
                list = list.child(self.side_card(m, true, false, move |this, window, cx| this.jump_to(&target, window, cx), cx));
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
        let mut list = div().id("side-pins").track_scroll(&self.scroll("side-pins")).flex_1().min_h_0().overflow_y_scroll().flex().flex_col().p(px(8.));
        if pins.is_empty() {
            list = list.child(div().p(px(12.)).text_size(px(13.5)).text_color(t.text_muted).child("Nothing is pinned here yet. Pin a message from its menu."));
        }
        for m in &pins {
            let target = m.clone();
            list = list.child(self.side_card(m, false, false, move |this, window, cx| this.jump_to(&target, window, cx), cx));
        }
        list.into_any_element()
    }

    fn side_threads(&mut self, space: &Arc<Space>, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let channel = self.channel_in(space);
        let threads: Vec<_> = space.chat.lock().log.threads().iter().filter(|th| th.root.channel == channel).cloned().collect();
        let mut list = div().id("side-threads").track_scroll(&self.scroll("side-threads")).flex_1().min_h_0().overflow_y_scroll().flex().flex_col().p(px(8.));
        if threads.is_empty() {
            list = list.child(div().p(px(12.)).text_size(px(13.5)).text_color(t.text_muted).child("No threads here yet. Start one from a message's menu."));
        }
        for th in &threads {
            let root = th.root.id.clone();
            list = list.child(self.side_card(&th.root, false, false, move |this, window, cx| this.open_side(Side::Thread(root.clone()), window, cx), cx)).child(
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
        self.select_order(first.iter().chain(replies.iter().filter(|m| m.id != root)).map(|m| format!("{}{}", crate::select::SIDE, m.id)));
        // A thread opens at its newest reply, and stays there as more come in, unless somebody is
        // reading further up.
        let place = self.scroll("side-thread");
        let below = place.max_offset().y + place.offset().y;
        let to_newest = self.thread_drawn.0 != root || (self.thread_drawn.1 != replies.len() && below < px(24.));
        if to_newest {
            place.scroll_to_bottom();
        }
        self.thread_drawn = (root.to_string(), replies.len());
        let far = !to_newest && below > place.bounds().size.height.max(px(200.));
        let focused = self.thread_composer.read(cx).focus_handle_ref().is_focused(window);
        let (names, auth) = {
            let chat = space.chat.lock();
            (known_names(&chat.log.names()), chat.log.authority())
        };
        self.tag_box(true, &names, &auth, cx);
        let suggest = self.render_suggest(true, focused, cx);
        let mut list = div().id("side-thread").track_scroll(&self.scroll("side-thread")).flex_1().min_h_0().overflow_y_scroll().flex().flex_col().p(px(8.));
        if let Some(first) = &first {
            let target = first.clone();
            list = list.child(self.side_card(first, false, true, move |this, window, cx| this.jump_to(&target, window, cx), cx)).child(div().mx(px(10.)).my(px(6.)).h(px(1.)).bg(t.border));
        }
        for m in replies.iter().filter(|m| m.id != root) {
            list = list.child(self.side_card(m, false, true, |_, _, _| {}, cx));
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(div().relative().flex_1().min_h_0().flex().flex_col().child(self.select_layer(crate::select::Area::Side, cx)).child(list).when(far, |d| {
                d.child(crate::widgets::skip_to_present("thread-present", cx).on_click(cx.listener(|this, _, _, cx| {
                    // Set at once, and not as it is next drawn: the button goes by where the list is.
                    let place = this.scroll("side-thread");
                    place.set_offset(gpui::point(place.offset().x, -place.max_offset().y));
                    cx.notify();
                })))
            }))
            .child(div().p(px(12.)).child(crate::widgets::field_frame(focused, cx).child(div().relative().flex_1().py(px(6.)).child(self.thread_composer.clone()).children(suggest))))
            .into_any_element()
    }
}
