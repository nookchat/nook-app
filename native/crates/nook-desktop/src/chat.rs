//! The chat pane: a channel's head, its messages, and the composer.

use std::ops::Range;
use std::sync::Arc;

use gpui::{
    canvas, div, img, list, ObjectFit, prelude::*, px, AnyElement, App, ClipboardItem, Context, FontStyle, FontWeight, HighlightStyle, InteractiveText, SharedString, StrikethroughStyle, StyledText, UnderlineStyle,
    Window,
};
use nook_core::log::Message;
use nook_core::space::Space;
use nook_core::words::known_names;

use crate::app::{Dialog, NookApp};
use crate::emoji::gpui_tooltip;
use crate::select::{list_mark, plain_piece, shown_words, Area, Piece};
use crate::format::{only_emoji, preview, Block, Mark, Reader, Rich};
use crate::theme::{theme, Theme, DISPLAY};
use crate::outbox::{Download, Pending, Sending};
use crate::widgets::{avatar, button, clock, day, icon, icon_button, progress, skip_to_present, Kind};

const QUICK: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🎉"];
/// Messages closer than this from one person share a head.
const GROUP_MS: f64 = 7.0 * 60.0 * 1000.0;

/// What one row needs that is the same for every row: read once per frame.
#[derive(Clone)]
pub struct RowContext {
    pub me: String,
    pub names: Arc<Vec<(String, String)>>,
    pub avatars: Arc<std::collections::HashMap<String, String>>,
    pub may_delete: bool,
    pub may_pin: bool,
    pub direct: bool,
    pub auth: Arc<nook_core::log::Authority>,
    pub server: String,
    pub room: String,
    /// The channel is marked NSFW: pictures are blurred until somebody clicks one.
    pub nsfw: bool,
}

impl NookApp {
    /// The newest message here is out of sight: the way back down to it is offered.
    fn far_from_present(&self) -> bool {
        let last = self.messages.len().saturating_sub(1);
        !self.list.is_following_tail() && self.list.item_is_below_viewport(last) != Some(false)
    }

    pub fn render_chat(&mut self, space: &Arc<Space>, channel: &str, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let direct = channel.starts_with('@');
        let (title, topic, may_talk, row) = {
            let chat = space.chat.lock();
            let names = chat.log.names();
            let mut row = RowContext {
                me: chat.me.clone(),
                names: Arc::new(known_names(&names)),
                avatars: chat.log.avatars(),
                may_delete: chat.can("delete"),
                may_pin: chat.can("pin"),
                direct,
                auth: chat.log.authority(),
                server: space.server.clone(),
                room: space.room.id.clone(),
                nsfw: false,
            };
            if let Some(other) = channel.strip_prefix('@') {
                (names.get(other).cloned().unwrap_or_else(|| "Someone".into()), String::new(), true, row)
            } else {
                let info = chat.log.channel_list(false).into_iter().find(|c| c.name == channel);
                row.nsfw = info.as_ref().is_some_and(|c| c.nsfw);
                let title = info.as_ref().map(|c| if c.label.is_empty() { c.name.clone() } else { c.label.clone() }).unwrap_or_else(|| channel.to_string());
                (title, info.map(|c| c.topic).unwrap_or_default(), chat.log.may_talk(&chat.me, channel), row)
            }
        };
        let row_cx = row.clone();
        let view = cx.entity();
        let rows = list(self.list.clone(), move |ix, window, cx| view.update(cx, |this, cx| this.render_row(ix, &row_cx, window, cx)))
            .flex_1()
            .w_full();
        let composer_focused = self.composer.read(cx).focus_handle_ref().is_focused(window);
        let placeholder = if may_talk || direct { "Say something".to_string() } else { "You can't write here".to_string() };
        if self.composer.read(cx).placeholder_text() != placeholder {
            self.composer.update(cx, |c, cx| c.set_placeholder(placeholder.clone(), cx));
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(t.surface_0)
            .child(
                div()
                    .min_h(px(60.))
                    .border_b_1().border_color(t.border)
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .pl(px(16.))
                    .pr(px(10.))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(6.))
                            .child(if direct { icon("user", 18., t.text_muted).into_any_element() } else { icon("hash", 18., t.text_muted).into_any_element() })
                            .child(div().font_family(DISPLAY).font_weight(FontWeight::EXTRA_BOLD).text_size(px(19.)).child(title)),
                    )
                    .child(
                        div()
                            .id("topic")
                            .flex_1()
                            .min_w_0()
                            .ml(px(8.))
                            .when(!topic.is_empty(), |d| d.pl(px(10.)).border_l_1().border_color(t.border))
                            .truncate()
                            .text_size(px(13.))
                            .text_color(t.text_muted)
                            .when(!direct, |d| d.cursor_pointer().on_click(cx.listener(|this, _, window, cx| this.open_dialog(Dialog::Topic, window, cx))))
                            .child(topic),
                    )
                    .when_some(channel.strip_prefix('@').filter(|k| space.call().is_none_or(|c| c.with != *k)), |d, key| {
                        let (space, key) = (space.clone(), key.to_string());
                        d.child(head_button("head-call", "phone", cx).tooltip(gpui_tooltip("Call")).on_click(cx.listener(move |this, _, _, cx| this.start_call(space.clone(), key.clone(), cx))))
                    })
                    .child(head_button("head-search", "search", cx).tooltip(gpui_tooltip("Search")).on_click(cx.listener(|this, _, window, cx| this.open_side(crate::side::Side::Search, window, cx))))
                    .when(!direct, |d| d.child(head_button("head-threads", "thread", cx).tooltip(gpui_tooltip("Threads")).on_click(cx.listener(|this, _, window, cx| this.open_side(crate::side::Side::Threads, window, cx)))))
                    .when(!direct, |d| d.child(head_button("head-pins", "pin", cx).tooltip(gpui_tooltip("Pinned messages")).on_click(cx.listener(|this, _, window, cx| this.open_side(crate::side::Side::Pins, window, cx)))))
                    .when(!direct, |d| {
                        d.child(head_button("members-toggle", "people", cx).tooltip(gpui_tooltip(if self.show_members && self.side.is_none() { "Hide people" } else { "Show people" })).when(self.show_members && self.side.is_none(), |d| d.bg(t.accent_soft)).on_click(cx.listener(|this, _, _, cx| {
                            this.show_members = this.side.take().is_some() || !this.show_members;
                            cx.notify();
                        })))
                    }),
            )
            .children(channel.strip_prefix('@').and_then(|key| self.render_call_strip(space, key, cx)))
            .child(if self.messages.is_empty() {
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .p(px(24.))
                    .gap(px(6.))
                    .child(div().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(28.)).child(if direct { "The start of your messages".to_string() } else { "Say hello".to_string() }))
                    .child(div().text_color(t.text_secondary).child(if direct { "Only the two of you can read these." } else { "Nothing here yet: be the first." }))
                    .into_any_element()
            } else {
                div().relative().flex_1().min_h_0().w_full().flex().flex_col().child(self.select_layer(Area::Chat, cx)).child(rows).when(self.far_from_present(), |d| {
                    d.child(skip_to_present("chat-present", cx).on_click(cx.listener(|this, _, _, cx| {
                        this.to_present();
                        cx.notify();
                    })))
                }).into_any_element()
            })
            .child({
                let typing = crate::typing::who(space, channel);
                // In the messages' column, level with the left of their faces.
                div().flex_none().w_full().flex().justify_center().child(
                    div()
                        .w_full()
                        .max_w(px(960.))
                        .h(px(20.))
                        .px(px(16.))
                        .truncate()
                        .text_size(px(12.5))
                        .text_color(t.text_muted)
                        .when(!typing.is_empty(), |d| d.child(format!("{}…", crate::typing::words(&typing)))),
                )
            })
            .child(self.render_composer(&row, composer_focused, may_talk, cx))
    }

    fn render_composer(&mut self, row: &RowContext, focused: bool, may_talk: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        self.tag_box(false, &row.names, &row.auth, cx);
        let suggest = self.render_suggest(false, focused, cx);
        let direct_here = self.space().is_some_and(|s| self.channel_in(&s).starts_with('@'));
        let above: Option<AnyElement> = if let Some(m) = &self.reply {
            let p = preview(&m.text, &row.names, Some(&row.auth));
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(6.))
                    .text_size(px(13.))
                    .text_color(t.text_secondary)
                    .child(icon("reply", 14., t.text_muted))
                    .child(div().flex_none().child("Replying to"))
                    .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(t.name_colour(&m.author)).child(m.name.clone()))
                    .child(div().flex_1().min_w_0().truncate().child(rich_text(SharedString::from(format!("reply-{}", m.id)), &p, &t, &Default::default(), "")))
                    .child(icon_button("cancel-reply", "close", 14., cx).tooltip(gpui_tooltip("Cancel the reply")).on_click(cx.listener(|this, _, _, cx| {
                        this.reply = None;
                        cx.notify();
                    })))
                    .into_any_element(),
            )
        } else if self.editing.is_some() {
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(6.))
                    .text_size(px(13.))
                    .text_color(t.accent_text)
                    .child(icon("edit", 14., t.accent_text))
                    .child(div().flex_1().child("Editing: Enter saves, Esc stops"))
                    .into_any_element(),
            )
        } else {
            None
        };
        let typed = !self.composer.read(cx).text().trim().is_empty();
        let tool = |id: &'static str, name: &'static str, size: f32, label: &'static str| {
            div()
                .id(id)
                .flex_none()
                .size(px(44.))
                .rounded(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(t.surface_2))
                .tooltip(gpui_tooltip(label))
                .child(icon(name, size, t.text_muted))
        };
        div().flex_none().w_full().flex().justify_center().px(px(16.)).pb(px(16.)).child(
            div()
                .w_full()
                .max_w(px(960.))
                .flex()
                .flex_col()
                .rounded(px(17.))
                .bg(t.surface_1)
                .border_1()
                .border_color(if focused { t.focus_ring } else { t.border })
                .children(above.map(|a| div().pl(px(10.)).pr(px(6.)).pt(px(4.)).child(a)))
                .children(self.sending.iter().map(|s| self.render_sending(s, cx)).collect::<Vec<_>>())
                .when(!self.outbox.is_empty() || self.uploading > 0 || self.preparing > 0, |d| d.child(self.render_outbox(cx)))
                .child(if let Some(bar) = self.render_voice_bar(cx) { bar } else {
                    div()
                        .flex()
                        .flex_wrap()
                        .items_end()
                        .gap(px(2.))
                        .min_h(px(56.))
                        .pl(px(6.))
                        .pr(px(6.))
                        .py(px(4.))
                        .when(!may_talk, |d| d.opacity(0.5))
                        .child(tool("attach", "paperclip", 20., "Attach files").on_click(cx.listener(|this, _, _, cx| this.pick_files(cx))))
                        .child(tool("clip", "clapper", 20., "Share a clip from your recordings").on_click(cx.listener(|this, _, _, cx| this.open_clips(cx))))
                        .when(!direct_here, |d| d.child(tool("poll", "poll", 20., "Make a poll").on_click(cx.listener(|this, _, window, cx| this.open_poll("", window, cx)))))
                        // A narrow chat puts the buttons on the right under what you type.
                        .child(div().relative().flex_1().min_w(px(110.)).py(px(11.)).px(px(4.)).child(self.composer.clone()).children(suggest))
                        .child(div().ml_auto().flex_none().flex().items_end().gap(px(2.)).child(
                            div()
                                .id("gif")
                                .flex_none()
                                .h(px(44.))
                                .px(px(10.))
                                .rounded(px(22.))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_muted)
                                .hover(move |s| s.bg(t.surface_2))
                                .tooltip(gpui_tooltip("Find a GIF"))
                                .child("GIF")
                                .on_click(cx.listener(|this, _, window, cx| this.toggle_gifs(window, cx))),
                        )
                        .child(tool("emoji", "smile", 21., "Emoji").on_click(cx.listener(|this, _, window, cx| this.open_emoji(crate::emoji::EmojiFor::Composer, window, cx))))
                        .child(if typed || !self.outbox.is_empty() {
                            div()
                                .id("send")
                                .flex_none()
                                .size(px(44.))
                                .rounded(px(13.))
                                .bg(t.accent)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .tooltip(gpui_tooltip("Send"))
                                .child(icon("send", 19., t.on_accent))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.composer.update(cx, |_, cx| cx.emit(crate::widgets::input::InputEvent::Submit));
                                }))
                                .into_any_element()
                        } else {
                            tool("mic", "mic", 20., "Record a voice message").on_click(cx.listener(|this, _, _, cx| this.start_voice_note(cx))).into_any_element()
                        }))
                        .into_any_element()
                }),
        )
    }

    fn render_row(&mut self, ix: usize, row: &RowContext, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let Some(m) = self.messages.get(ix).cloned() else { return div().into_any_element() };
        let previous = ix.checked_sub(1).and_then(|p| self.messages.get(p)).cloned();
        let new_day = previous.as_ref().is_none_or(|p| day(p.at) != day(m.at));
        let grouped = !new_day && m.reply_to.is_none() && previous.as_ref().is_some_and(|p| p.author == m.author && !p.emote && !m.emote && m.at - p.at < GROUP_MS && p.hook == m.hook);
        let mut out = div().flex().flex_col().w_full().max_w(px(960.)).when(ix + 1 == self.messages.len(), |d| d.pb(px(16.)));
        if new_day {
            out = out.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .mx(px(16.))
                    .mt(px(24.))
                    .mb(px(4.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text_muted)
                    .child(div().flex_1().h(px(1.)).bg(t.border))
                    .child(day(m.at))
                    .child(div().flex_1().h(px(1.)).bg(t.border)),
            );
        }
        let first = !grouped;
        div()
            .w_full()
            .flex()
            .justify_center()
            .when(ix == 0, |d| d.pt(px(8.)))
            .child(out.child(self.render_message(&m, grouped, row, cx)).when(first && !new_day, |d| d.pt(px(12.))))
            .into_any_element()
    }

    fn render_message(&mut self, m: &Arc<Message>, grouped: bool, row: &RowContext, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let id = m.id.clone();
        let mine = m.author == row.me;
        let mentioned = !mine && nook_core::words::mentions_me(&m.text, &row.names, &row.me);
        let picture = row.avatars.get(&m.author).map(String::as_str).unwrap_or("");
        let picture = match &m.hook {
            Some((_, p)) if p.starts_with("data:") => p.as_str(),
            _ => picture,
        };
        let name_colour = t.level_colour(&row.auth.level_of(&m.author).colour).unwrap_or_else(|| t.name_colour(&m.author));

        // A click on their face or name opens their profile. A webhook has none, and neither does a
        // conversation opened from Home, which is not in its space.
        let author = (m.hook.is_none() && self.space().is_some()).then(|| m.author.clone());
        let name_of = author.clone();

        let mut body = div().flex().flex_col().flex_1().min_w_0();
        if let Some(target) = m.reply_to.as_ref() {
            let target = self.by_id.get(target).and_then(|i| self.messages.get(*i)).cloned();
            body = body.child(self.render_reply_line(target.as_ref(), row, &t, cx));
        }
        if !grouped {
            body = body.child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(8.))
                    .mb(px(2.))
                    .child(
                        div()
                            .id(SharedString::from(format!("name-{id}")))
                            .font_weight(FontWeight::BOLD)
                            .line_height(px(20.))
                            .text_color(name_colour)
                            .when_some(name_of, |d, who| d.cursor_pointer().hover(|s| s.underline()).on_click(cx.listener(move |this, _, window, cx| this.open_dialog(Dialog::Profile(who.clone()), window, cx))))
                            .child(m.name.clone()),
                    )
                    .when(m.hook.is_some(), |d| d.child(div().px(px(5.)).rounded(px(4.)).bg(t.accent_soft).text_color(t.accent_text).text_size(px(10.)).font_weight(FontWeight::BOLD).child("BOT")))
                    .child(div().text_size(px(12.)).line_height(px(16.)).font_weight(FontWeight::MEDIUM).text_color(t.text_muted).child(clock(m.at))),
            );
        }
        if m.retracted {
            body = body.child(div().italic().text_color(t.text_muted).child("This message was deleted."));
        } else if m.emote {
            let piece = plain_piece(0, shown_words(m).unwrap_or_default());
            body = body.child(div().italic().text_color(t.text_secondary).child(self.plain_words(&id, piece, &t)));
        } else {
            let pictures = nook_core::pictures::image_links(&m.text);
            if let Some(shown) = shown_words(m) {
                let big = only_emoji(&shown);
                let reader = Reader { names: &row.names, me: &row.me, auth: Some(&row.auth) };
                let blocks = reader.blocks(&shown);
                let mut content = div().flex().flex_col().gap(px(4.)).when(big, |d| d.text_size(px(36.)).line_height(px(44.)));
                let opened: std::collections::HashSet<usize> = self.open_spoilers.iter().filter(|(mid, _)| *mid == id).map(|(_, n)| *n).collect();
                for (bi, block) in blocks.into_iter().enumerate() {
                    content = content.child(self.render_block(&id, bi, block, &t, &opened, cx));
                }
                if m.edited {
                    content = content.child(div().text_size(px(11.)).text_color(t.text_muted).child("(edited)"));
                }
                body = body.child(content);
            }
            // The message these pictures are hidden in, until a click on one shows them all.
            let veiled = (row.nsfw && !self.unveiled.contains(&id)).then_some(id.as_str());
            // Every picture and video of the message, for the viewer to step through.
            let viewable = crate::viewer::items_of(&row.server, &row.room, &m.files, &pictures);
            for (n, src) in pictures.iter().enumerate() {
                body = body.child(self.render_web_picture(&id, n, src, &viewable, veiled, &t, cx));
            }
            let media: Vec<&nook_core::clean::Attachment> = m.files.iter().filter(|f| f.is_image() || f.is_video()).collect();
            let (most_w, most_h) = if media.len() == 1 { (440., 340.) } else { (260., 220.) };
            if !media.is_empty() {
                let mut tiles = div().flex().flex_wrap().gap(px(4.)).mt(px(4.));
                for (k, f) in media.iter().enumerate() {
                    tiles = tiles.child(self.render_tile(f, row, most_w, most_h, &viewable, pictures.len() + k, veiled, &t, cx));
                }
                body = body.child(tiles);
            }
            for file in m.files.iter().filter(|f| !f.is_image() && !f.is_video()) {
                if f_is_voice(file) {
                    body = body.child(self.render_voice_card(&row.server, &row.room, file, cx));
                    continue;
                }
                let (server, room, f) = (row.server.clone(), row.room.clone(), file.clone());
                let along = crate::transfers::along(&format!("down:{}", file.id));
                let state = self.downloads.get(&file.id);
                let going = matches!(state, Some(Download::Going(_)));
                let (about, colour) = match state {
                    Some(Download::Going(_)) => (along.map(|a| a.words()).unwrap_or_else(|| "Starting…".into()), t.text_secondary),
                    Some(Download::Done(_)) => ("Saved · Click to show it in its folder".to_string(), t.good()),
                    Some(Download::Failed) => ("Not saved · Click to try again".to_string(), t.danger),
                    None => (size_label(file.size), t.text_muted),
                };
                let end = match state {
                    Some(Download::Going(_)) => {
                        let id = file.id.clone();
                        icon_button(SharedString::from(format!("stop-{id}")), "close", 14., cx)
                            .tooltip(gpui_tooltip("Stop the download"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.stop_download(&id, cx);
                            }))
                            .into_any_element()
                    }
                    Some(Download::Done(_)) => icon("check", 18., t.good()).into_any_element(),
                    Some(Download::Failed) => icon("refresh", 18., t.danger).into_any_element(),
                    None => icon("download", 18., t.text_secondary).into_any_element(),
                };
                body = body.child(
                    div()
                        .id(SharedString::from(format!("file-{}", file.id)))
                        .relative()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .mt(px(4.))
                        .px(px(14.))
                        .py(px(10.))
                        .min_w(px(320.))
                        .max_w(px(440.))
                        .rounded(px(10.))
                        .bg(t.surface_1)
                        .border_1()
                        .border_color(t.border)
                        .cursor_pointer()
                        .hover(move |s| s.border_color(t.border_strong))
                        .child(icon("file", 20., t.text_muted))
                        .child(div().flex_1().min_w_0().flex().flex_col().child(div().truncate().font_weight(FontWeight::MEDIUM).child(file.name.clone())).child(div().text_size(px(12.)).line_height(px(16.)).truncate().text_color(colour).child(about)))
                        .child(div().flex_none().size(px(28.)).flex().items_center().justify_center().child(end))
                        .when(state.is_none(), |d| d.tooltip(gpui_tooltip("Download")))
                        .when(going, |d| d.child(div().absolute().left_0().right_0().bottom_0().child(progress(along.map(|a| a.part()).unwrap_or(0.), t.accent, t.surface_2))))
                        .on_click(cx.listener(move |this, _, _, cx| this.download_clicked(&server, &room, &f, cx))),
                );
            }
            if !m.text.is_empty() && m.poll.is_none() {
                if let Some(link) = first_link(&m.text).filter(|l| !pictures.contains(l)) {
                    if let Some(Some(card)) = crate::media::card(&row.server, &link) {
                        body = body.child(self.render_card(&id, &link, &card, veiled, &t, cx));
                    }
                }
            }
            if let Some(poll) = &m.poll {
                body = body.child(self.render_poll(m, poll, &t, cx));
            }
        }
        let roomy = !m.reactions.is_empty() || m.poll.is_some() || !m.files.is_empty() || !nook_core::pictures::image_links(&m.text).is_empty();
        if m.reactions.values().any(|w| !w.is_empty()) {
            let mut chips = div().flex().flex_wrap().gap(px(4.)).mt(px(4.)).mb(px(2.));
            for (emoji, who) in m.reactions.iter() {
                if who.is_empty() {
                    continue;
                }
                let on = who.contains(&row.me);
                let (target, e) = (id.clone(), emoji.clone());
                chips = chips.child(
                    div()
                        .id(SharedString::from(format!("re-{id}-{emoji}")))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(32.))
                        .px(px(10.))
                        .rounded(px(16.))
                        .border_1()
                        .border_color(if on { t.accent } else { t.border })
                        .bg(if on { t.accent_soft } else { t.surface_1 })
                        .cursor_pointer()
                        .text_size(px(14.))
                        .tooltip(gpui_tooltip(format!("{emoji} {} reacted", who_reacted(who, row))))
                        .child(div().text_size(px(18.)).line_height(px(20.)).child(emoji.clone()))
                        .child(div().font_weight(FontWeight::MEDIUM).text_color(t.text_primary).child(who.len().to_string()))
                        .on_click(cx.listener(move |this, _, _, cx| this.react(&target, &e, !on, cx))),
                );
            }
            let add_for = id.clone();
            chips = chips.child(
                div()
                    .id(SharedString::from(format!("re-add-{id}")))
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(32.))
                    .w(px(40.))
                    .rounded(px(16.))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface_1)
                    .cursor_pointer()
                    .tooltip(gpui_tooltip("React to this message"))
                    .child(icon("plus", 16., t.text_muted))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.picker_for = Some(add_for.clone());
                        cx.notify();
                    })),
            );
            body = body.child(chips);
        }
        if m.replies > 0 && !row.direct {
            let root = m.id.clone();
            body = body.child(
                div()
                    .id(SharedString::from(format!("thread-{}", m.id)))
                    .mt(px(2.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.accent_text)
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child(if m.replies == 1 { "1 reply in thread".to_string() } else { format!("{} replies in thread", m.replies) })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.side = None;
                        this.open_side(crate::side::Side::Thread(root.clone()), window, cx);
                    })),
            );
        }

        let hover_group = SharedString::from(format!("msg-{id}"));
        let left = if grouped {
            div()
                .w(px(40.))
                .flex_none()
                .pt(px(3.))
                .text_size(px(11.))
                .line_height(px(16.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_muted)
                .flex()
                .justify_end()
                .invisible()
                .group_hover(hover_group.clone(), |s| s.visible())
                .child(clock(m.at))
                .into_any_element()
        } else {
            div()
                .w(px(40.))
                .flex_none()
                .pt(px(2.))
                .child(
                    div()
                        .id(SharedString::from(format!("face-of-{id}")))
                        .when_some(author, |d, who| d.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| this.open_dialog(Dialog::Profile(who.clone()), window, cx))))
                        .child(avatar(&m.author, &m.name, picture, 40., cx)),
                )
                .into_any_element()
        };
        let picker_open = self.picker_for.as_deref() == Some(id.as_str());
        div()
            .id(SharedString::from(format!("row-{id}")))
            .group(hover_group.clone())
            .relative()
            .flex()
            .gap(px(16.))
            .mx(px(8.))
            .pl(px(8.))
            .pr(px(8.))
            .pt(px(if grouped { 2. } else { 7. }))
            .pb(px(if roomy { 10. } else { 2. }))
            .rounded(px(6.))
            .when(m.pinned, |d| d.bg(t.accent_soft.opacity(0.4)))
            .when(mentioned, |d| d.bg(t.accent_soft.opacity(0.7)).border_l_2().border_color(t.accent))
            .when(self.editing.as_deref() == Some(id.as_str()), |d| d.bg(t.accent_soft.opacity(0.5)))
            .hover(move |s| s.bg(t.hover()))
            .on_mouse_down(gpui::MouseButton::Right, {
                let id = id.clone();
                cx.listener(move |this, _, _, _| this.select.under = Some(id.clone()))
            })
            .child(left)
            .child(body)
            .when(!m.retracted, |d| d.child(self.render_tools(m, &hover_group, row, picker_open, cx)))
            .into_any_element()
    }

    fn render_tools(&mut self, m: &Arc<Message>, group: &SharedString, row: &RowContext, picker_open: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let id = m.id.clone();
        let mine = m.author == row.me;
        let mut bar = div()
            .absolute()
            .top(px(-14.))
            .right(px(16.))
            .flex()
            .items_center()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(10.))
            .bg(t.surface_1)
            .border_1()
            .border_color(t.border)
            .shadow_md()
            .invisible()
            .group_hover(group.clone(), |s| s.visible())
            // A press here is not one on the name or link it stands over.
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if picker_open {
            bar = bar.visible();
            for e in QUICK {
                let target = id.clone();
                bar = bar.child(
                    div()
                        .id(SharedString::from(format!("pick-{id}-{e}")))
                        .size(px(30.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.hover()))
                        .child(e)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.picker_for = None;
                            this.react(&target, e, true, cx);
                        })),
                );
            }
            let more = id.clone();
            bar = bar.child(icon_button(SharedString::from(format!("more-{id}")), "plus", 14., cx).tooltip(gpui_tooltip("More emoji")).on_click(cx.listener(move |this, _, window, cx| this.open_emoji(crate::emoji::EmojiFor::React(more.clone()), window, cx))));
            return bar.child(icon_button(SharedString::from(format!("unpick-{id}")), "close", 14., cx).tooltip(gpui_tooltip("Cancel")).on_click(cx.listener(|this, _, _, cx| {
                this.picker_for = None;
                cx.notify();
            })));
        }
        let react_id = id.clone();
        bar = bar.child(icon_button(SharedString::from(format!("t-react-{id}")), "smile", 16., cx).tooltip(gpui_tooltip("React")).on_click(cx.listener(move |this, _, _, cx| {
            this.picker_for = Some(react_id.clone());
            cx.notify();
        })));
        if !row.direct {
            let target = m.clone();
            bar = bar.child(icon_button(SharedString::from(format!("t-reply-{id}")), "reply", 16., cx).tooltip(gpui_tooltip("Reply")).on_click(cx.listener(move |this, _, window, cx| {
                this.reply = Some(target.clone());
                this.editing = None;
                crate::widgets::input::focus(&this.composer, window, cx);
                cx.notify();
            })));
        }
        if !row.direct && !m.in_thread {
            let root = id.clone();
            bar = bar.child(icon_button(SharedString::from(format!("t-thread-{id}")), "thread", 16., cx).tooltip(gpui_tooltip("Reply in a thread")).on_click(cx.listener(move |this, _, window, cx| {
                this.side = None;
                this.open_side(crate::side::Side::Thread(root.clone()), window, cx);
            })));
        }
        if mine && m.poll.is_none() {
            let target = m.clone();
            bar = bar.child(icon_button(SharedString::from(format!("t-edit-{id}")), "edit", 16., cx).tooltip(gpui_tooltip("Edit")).on_click(cx.listener(move |this, _, window, cx| {
                this.start_edit(&target, cx);
                crate::widgets::input::focus(&this.composer, window, cx);
            })));
        }
        if row.may_pin && !row.direct {
            let (target, on) = (id.clone(), !m.pinned);
            bar = bar.child(icon_button(SharedString::from(format!("t-pin-{id}")), "pin", 16., cx).tooltip(gpui_tooltip(if on { "Pin" } else { "Unpin" })).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(space) = this.space() {
                    space.write(|c| c.pin(&target, on));
                }
                this.say(if on { "Pinned." } else { "Unpinned." }, cx);
            })));
        }
        let text = m.text.clone();
        bar = bar.child(icon_button(SharedString::from(format!("t-copy-{id}")), "copy", 16., cx).tooltip(gpui_tooltip("Copy text")).on_click(cx.listener(move |this, _, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            this.say("Copied.", cx);
        })));
        if mine || row.may_delete {
            let target = id.clone();
            bar = bar.child(icon_button(SharedString::from(format!("t-del-{id}")), "trash", 16., cx).tooltip(gpui_tooltip("Delete")).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(space) = this.space() {
                    space.write(|c| c.retract(&target));
                }
                cx.notify();
            })));
        }
        bar
    }

    /// The files waiting to go, each with a way to take it out, and what is on its way up.
    fn render_outbox(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let mut row = div().flex().flex_wrap().gap(px(8.)).px(px(14.)).pt(px(12.));
        for f in &self.outbox {
            let id = f.id;
            let face = face_of(f, &t);
            row = row.child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .p(px(6.))
                    .pr(px(30.))
                    .max_w(px(260.))
                    .rounded(px(12.))
                    .bg(t.surface_0)
                    .border_1()
                    .border_color(t.border)
                    .child(face)
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(f.name.clone()))
                            .child(div().text_size(px(12.)).text_color(t.text_muted).child(crate::outbox::size_label(f.bytes.len()))),
                    )
                    .child(div().absolute().top(px(4.)).right(px(4.)).child(icon_button(SharedString::from(format!("unsend-{id}")), "close", 12., cx).tooltip(gpui_tooltip("Take this file out")).on_click(cx.listener(move |this, _, _, cx| this.drop_pending(id, cx))))),
            );
        }
        let quiet = |words: String| div().flex().items_center().px(px(10.)).text_size(px(13.)).text_color(t.text_muted).child(words);
        if self.preparing > 0 {
            row = row.child(quiet(if self.preparing == 1 { "Getting a file ready…".into() } else { format!("Getting {} files ready…", self.preparing) }));
        }
        if self.uploading > 0 {
            row = row.child(quiet(if self.uploading == 1 { "Sending a voice message…".into() } else { format!("Sending {} voice messages…", self.uploading) }));
        }
        row
    }

    /// A message whose files are on their way up: how far each is, and a way to call it off. One
    /// that did not make it stays, to try again.
    fn render_sending(&self, s: &Sending, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let id = s.id;
        let up = s.sent.lock().len();
        let here = self.space().is_some_and(|space| space.room.id == s.space.room.id && self.channel_in(&space) == s.channel);
        let place = match &s.channel {
            _ if here => String::new(),
            c if c.starts_with('@') => " in a direct message".into(),
            c => format!(" to #{c}"),
        };
        let (title, colour) = match &s.error {
            Some(why) => (format!("Not sent{place}: {why}"), t.danger),
            None if s.files.len() > 1 => (format!("Sending{place} · {} of {}", (up + 1).min(s.files.len()), s.files.len()), t.text_secondary),
            None => (format!("Sending{place}"), t.text_secondary),
        };
        let mut files = div().flex().flex_wrap().gap(px(8.));
        for (n, f) in s.files.iter().enumerate() {
            let along = crate::transfers::along(&f.key());
            let (words, part) = match along {
                _ if n < up => ("Uploaded".to_string(), 1.),
                _ if s.error.is_some() => (if n == up { "Did not upload".into() } else { "Waiting".into() }, 0.),
                _ if n > up => (format!("Waiting · {}", crate::outbox::size_label(f.bytes.len())), 0.),
                None => ("Encrypting…".into(), 0.),
                Some(a) if a.whole() => ("Finishing…".into(), 1.),
                Some(a) => (a.words(), a.part()),
            };
            let failed = s.error.is_some() && n == up;
            files = files.child(
                div()
                    .w(px(260.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .p(px(6.))
                    .pr(px(12.))
                    .rounded(px(12.))
                    .bg(t.surface_0)
                    .border_1()
                    .border_color(if failed { t.danger } else { t.border })
                    .child(face_of(f, &t))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(div().truncate().text_size(px(13.)).line_height(px(17.)).font_weight(FontWeight::SEMIBOLD).child(f.name.clone()))
                            .child(div().truncate().text_size(px(12.)).line_height(px(15.)).text_color(if failed { t.danger } else { t.text_muted }).child(words))
                            .child(progress(part, if n < up { t.good() } else { t.accent }, t.surface_2)),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(14.))
            .pt(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().text_size(px(13.)).text_color(colour).child(title))
                    .when(s.error.is_some(), |d| {
                        d.child(button(SharedString::from(format!("resend-{id}")), "Try again", Kind::Secondary, cx).h(px(30.)).text_size(px(13.)).on_click(cx.listener(move |this, _, _, cx| this.send_up(id, cx))))
                    })
                    .child(
                        button(SharedString::from(format!("stop-sending-{id}")), if s.error.is_some() { "Discard" } else { "Cancel" }, Kind::Ghost, cx)
                            .h(px(30.))
                            .text_size(px(13.))
                            .on_click(cx.listener(move |this, _, _, cx| this.stop_sending(id, cx))),
                    ),
            )
            .when(!s.text.is_empty(), |d| d.child(div().truncate().text_size(px(13.)).text_color(t.text_primary).child(s.text.lines().next().unwrap_or("").to_string())))
            .child(files)
            .into_any_element()
    }

    /// Shows the pictures of a message in a channel marked NSFW, here only.
    fn unveil(&mut self, id: &str, cx: &mut Context<Self>) {
        self.unveiled.insert(id.to_string());
        cx.notify();
    }

    /// A picture or a video sent as a file: the picture itself, or the video's first frame.
    #[allow(clippy::too_many_arguments)]
    fn render_tile(&mut self, f: &nook_core::clean::Attachment, row: &RowContext, most_w: f32, most_h: f32, viewable: &[crate::viewer::ViewItem], at: usize, veiled: Option<&str>, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (w, h) = crate::media::fit(f.w, f.h, most_w, most_h);
        let thumb = f.thumb.as_deref().and_then(crate::widgets::picture);
        // Hidden, the small picture that came with the message is enough to blur.
        let shown = match &thumb {
            Some(_) if veiled.is_some() => None,
            _ if f.is_image() => Some(crate::media::file(&row.server, &row.room, f)),
            _ => crate::media::poster(&row.server, &row.room, f),
        };
        let items = viewable.to_vec();
        let video = f.is_video();
        let hidden = veiled.map(str::to_string);
        let key = crate::media::file_key(f);
        let failed = !video && matches!(shown, Some(crate::media::Media::Failed));
        let again = key.clone();
        let mut tile = div()
            .id(SharedString::from(format!("tile-{}", f.id)))
            .relative()
            .w(px(w))
            .h(px(h))
            .rounded(px(14.))
            .overflow_hidden()
            .bg(t.surface_1)
            .border_1()
            .border_color(t.border)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| match &hidden {
                Some(id) => this.unveil(id, cx),
                None if failed => {
                    crate::media::again(&again);
                    cx.notify();
                }
                None => this.open_viewer(items.clone(), at, window, cx),
            }));
        if veiled.is_some() {
            let picture = match shown {
                Some(crate::media::Media::Ready(image)) => Some(image),
                _ => thumb,
            };
            return tile.child(veil(picture.and_then(|p| crate::media::veil(&p)), w, 13.)).into_any_element();
        }
        match shown {
            Some(crate::media::Media::Ready(image)) => tile = tile.child(img(image).size_full().rounded(px(13.)).object_fit(ObjectFit::Cover)),
            Some(crate::media::Media::Failed) if !video => tile = tile.child(did_not_come(w, t)),
            Some(crate::media::Media::Unreadable) if !video && thumb.is_none() => tile = tile.child(cannot_show(w, &f.name, t)),
            _ => {
                if let Some(thumb) = thumb {
                    tile = tile.child(img(thumb).size_full().rounded(px(13.)).object_fit(ObjectFit::Cover).opacity(0.6));
                }
                if !video {
                    tile = tile.children(crate::transfers::along(&key).map(|a| on_its_way(a, w)));
                }
            }
        }
        if video {
            let meta = match f.dur {
                Some(d) => format!("{}:{:02}", (d.round() as u64) / 60, (d.round() as u64) % 60),
                None => "Video".to_string(),
            };
            tile = tile
                .child(div().absolute().inset_0().flex().items_center().justify_center().child(div().size(px(52.)).rounded(px(26.)).bg(gpui::black().opacity(0.55)).flex().items_center().justify_center().child(icon("play", 22., gpui::white()))))
                .child(div().absolute().left(px(8.)).bottom(px(8.)).px(px(8.)).rounded(px(6.)).bg(gpui::black().opacity(0.55)).text_color(gpui::white()).text_size(px(12.)).child(format!("{meta} · {}", size_label(f.size))));
        }
        tile.into_any_element()
    }

    /// A picture from a link in the text, or a clip playing by itself, silent and looping.
    #[allow(clippy::too_many_arguments)]
    fn render_web_picture(&mut self, id: &str, n: usize, src: &str, viewable: &[crate::viewer::ViewItem], veiled: Option<&str>, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let tag = crate::media::size_tag(src);
        let clip = nook_core::pictures::is_clip(src);
        let shown = if clip { None } else { Some(crate::media::web(src)) };
        // A hidden clip plays only until its first frame is there to blur.
        let mut clip_veil = if clip && veiled.is_some() { crate::media::clip_veil(src) } else { None };
        let (frame, clip_failed) = if clip && clip_veil.is_none() { self.clip_frame(src) } else { (None, false) };
        if let (Some(_), Some(frame)) = (veiled, &frame) {
            crate::media::veil_clip(src, frame);
            clip_veil = crate::media::clip_veil(src);
        }
        let natural = match &shown {
            Some(crate::media::Media::Ready(image)) => image_size(image).or(tag),
            _ => frame.as_ref().map(|f| { let s = f.size(0); (s.width.0 as u32, s.height.0 as u32) }).or(clip_veil.as_ref().map(|v| v.size)).or(tag),
        };
        let (w, h) = crate::media::fit(natural.map(|s| s.0), natural.map(|s| s.1), 320., 240.);
        let items = viewable.to_vec();
        let hidden = veiled.map(str::to_string);
        let key = crate::media::web_key(src);
        let failed = matches!(shown, Some(crate::media::Media::Failed));
        let again = key.clone();
        let mut tile = div()
            .id(SharedString::from(format!("pic-{id}-{n}")))
            .relative()
            .mt(px(4.))
            .w(px(w))
            .h(px(h))
            .rounded(px(14.))
            .overflow_hidden()
            .bg(t.surface_1)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| match &hidden {
                Some(id) => this.unveil(id, cx),
                None if failed => {
                    crate::media::again(&again);
                    cx.notify();
                }
                None => this.open_viewer(items.clone(), n, window, cx),
            }));
        if veiled.is_some() {
            let picture = match shown {
                Some(crate::media::Media::Ready(image)) => crate::media::veil(&image),
                _ => clip_veil.and_then(|v| v.image),
            };
            return tile.child(veil(picture, w, 14.)).into_any_element();
        }
        match shown {
            Some(crate::media::Media::Ready(image)) => tile = tile.child(img(image).size_full().rounded(px(13.)).object_fit(ObjectFit::Cover)),
            Some(crate::media::Media::Failed) => tile = tile.child(did_not_come(w, t)),
            Some(crate::media::Media::Unreadable) => tile = tile.child(cannot_show(w, src, t)),
            Some(crate::media::Media::Loading) => tile = tile.children(crate::transfers::along(&key).map(|a| on_its_way(a, w))),
            None => match frame {
                Some(frame) => tile = tile.child(img(gpui::ImageSource::Render(frame)).size_full().rounded(px(13.)).object_fit(ObjectFit::Cover)),
                None if clip_failed => {
                    tile = tile.border_1().border_color(t.border).child(div().absolute().inset_0().flex().items_center().justify_center().child(div().size(px(52.)).rounded(px(26.)).bg(gpui::black().opacity(0.55)).flex().items_center().justify_center().child(icon("play", 22., gpui::white()))));
                }
                None => tile = tile.border_1().border_color(t.border),
            },
        }
        tile.into_any_element()
    }

    /// The card the server made for a link: the site, the title, the words and a picture.
    fn render_card(&mut self, id: &str, link: &str, card: &nook_core::files::LinkPreview, veiled: Option<&str>, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let host = url::Url::parse(link).ok().and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string())).unwrap_or_default();
        let site_name = if card.site.is_empty() { host } else { card.site.clone() };
        let icon_pic = (!card.icon.is_empty()).then(|| crate::media::web(&card.icon));
        let picture = (!card.image.is_empty()).then(|| crate::media::web(&card.image));
        let large = card.large;
        let bar = (card.colour.len() == 7).then(|| t.level_colour(&card.colour)).flatten().filter(|_| true);
        let open = link.to_string();
        let open2 = link.to_string();
        let mut words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(t.text_muted)
                    .children(match icon_pic {
                        Some(crate::media::Media::Ready(image)) => Some(img(image).size(px(16.)).rounded(px(3.)).flex_none()),
                        _ => None,
                    })
                    .child(div().truncate().child(site_name)),
            );
        if !card.title.is_empty() {
            words = words.child(
                div()
                    .id(SharedString::from(format!("card-title-{id}")))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(15.))
                    .line_height(px(19.5))
                    .line_clamp(2)
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child(card.title.clone())
                    .on_click(move |_, _, cx| cx.open_url(&open)),
            );
        }
        if !card.description.is_empty() {
            words = words.child(div().text_size(px(13.5)).line_height(px(19.)).text_color(t.text_secondary).line_clamp(3).child(card.description.clone()));
        }
        let mut frame = div()
            .mt(px(6.))
            .max_w(px(440.))
            .flex()
            .gap(px(14.))
            .pl(px(14.))
            .pr(px(14.))
            .pt(px(10.))
            .pb(px(12.))
            .rounded(px(10.))
            .when(large, |d| d.flex_col().gap(px(8.)).bg(t.surface_1).border_1().border_color(t.border))
            .when(!large, |d| d.bg(t.surface_2))
            .when_some(bar, |d, c| d.border_l_4().border_color(c));
        frame = frame.child(words);
        if let Some(pic) = picture {
            let ready = match pic {
                crate::media::Media::Ready(image) => Some(image),
                _ => None,
            };
            if large {
                let ratio = match (card.width, card.height) {
                    (Some(w), Some(h)) if w > 0. && h > 0. => (h / w) as f32,
                    _ => ready.as_ref().and_then(|i| image_size(i)).map(|(w, h)| h as f32 / w as f32).unwrap_or(1.0 / 1.91),
                };
                let height = (410.0 * ratio).min(300.0);
                let hidden = veiled.map(str::to_string);
                let (ready, cover) = if veiled.is_some() { (None, Some(veil(ready.and_then(|i| crate::media::veil(&i)), 410., 6.))) } else { (ready, None) };
                frame = frame.child(
                    div()
                        .id(SharedString::from(format!("card-hero-{id}")))
                        .relative()
                        .w_full()
                        .h(px(height))
                        .mt(px(4.))
                        .rounded(px(6.))
                        .overflow_hidden()
                        .bg(t.surface_2)
                        .cursor_pointer()
                        .children(ready.map(|i| img(i).size_full().rounded(px(6.)).object_fit(ObjectFit::Cover)))
                        .children(cover)
                        .when(card.video && veiled.is_none(), |d| d.child(div().absolute().inset_0().flex().items_center().justify_center().child(div().size(px(52.)).rounded(px(26.)).bg(gpui::black().opacity(0.55)).flex().items_center().justify_center().child(icon("play", 22., gpui::white())))))
                        .on_click(cx.listener(move |this, _, _, cx| match &hidden {
                            Some(id) => this.unveil(id, cx),
                            None => cx.open_url(&open2),
                        })),
                );
            } else if let (Some(i), Some(id)) = (&ready, veiled) {
                let message = id.to_string();
                frame = frame.child(
                    div()
                        .id(SharedString::from(format!("card-side-{id}")))
                        .relative()
                        .size(px(80.))
                        .flex_none()
                        .rounded(px(6.))
                        .overflow_hidden()
                        .bg(t.surface_1)
                        .cursor_pointer()
                        .child(veil(crate::media::veil(i), 80., 6.))
                        .on_click(cx.listener(move |this, _, _, cx| this.unveil(&message, cx))),
                );
            } else if let Some(i) = ready {
                frame = frame.child(img(i).size(px(80.)).flex_none().rounded(px(6.)).object_fit(ObjectFit::Cover));
            }
        }
        frame.into_any_element()
    }

    /// A click on a file in a message: saves it, or shows where it was saved.
    fn download_clicked(&mut self, server: &str, room: &str, f: &nook_core::clean::Attachment, cx: &mut Context<Self>) {
        match self.downloads.get(&f.id) {
            Some(Download::Going(_)) => {}
            // Unless it was moved or deleted since.
            Some(Download::Done(path)) if path.exists() => cx.reveal_path(path),
            _ => self.download(server, room, f, false, cx),
        }
    }

    /// Puts a file in the Downloads folder. Its card says how it goes.
    pub fn download(&mut self, server: &str, room: &str, f: &nook_core::clean::Attachment, reveal: bool, cx: &mut Context<Self>) {
        if matches!(self.downloads.get(&f.id), Some(Download::Going(_))) {
            return;
        }
        let (server, room, f) = (server.to_string(), room.to_string(), f.clone());
        let id = f.id.clone();
        let work = nook_core::rt::spawn(async move {
            let watch = crate::transfers::watch(format!("down:{}", f.id));
            let bytes = nook_core::files::open_file_with(&server, &room, &f.id, &f.key, f.size, f.chunk, watch.told()).await?;
            let path = unused_path(&dirs::download_dir().unwrap_or_else(std::env::temp_dir), &safe_name(&f.name));
            if let Err(e) = tokio::fs::write(&path, bytes).await {
                let _ = tokio::fs::remove_file(&path).await;
                return Err(format!("It could not be saved: {e}."));
            }
            Ok(path)
        });
        self.downloads.insert(id.clone(), Download::Going(work.abort_handle()));
        cx.notify();
        let awake = crate::keep_awake::hold();
        cx.spawn(async move |this, cx| {
            let got = match work.await {
                // Called off: the card is as it was.
                Err(e) if e.is_cancelled() => return,
                Err(e) => Err(e.to_string()),
                Ok(got) => got,
            };
            drop(awake);
            let _ = this.update(cx, |this, cx| {
                let now = match got {
                    Ok(path) => {
                        this.say(format!("Saved to {}", path.display()), cx);
                        if reveal {
                            cx.reveal_path(&path);
                        }
                        Download::Done(path)
                    }
                    Err(why) => {
                        this.say(format!("The file was not saved. {why}"), cx);
                        Download::Failed
                    }
                };
                this.downloads.insert(id, now);
                cx.notify();
            });
        })
        .detach();
    }

    fn stop_download(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(Download::Going(task)) = self.downloads.remove(id) {
            task.abort();
        }
        cx.notify();
    }

    /// Puts something from the web in the Downloads folder, and shows it there.
    pub fn save_download(&mut self, name: String, coming: tokio::task::JoinHandle<Result<Vec<u8>, String>>, cx: &mut Context<Self>) {
        self.say(format!("Saving {name}…"), cx);
        cx.spawn(async move |this, cx| {
            let saved = coming.await.map_err(|e| e.to_string()).and_then(|r| r).and_then(|bytes| {
                let mut name = safe_name(&name);
                // Some addresses do not end in a kind of file: the picture itself says what it is.
                if std::path::Path::new(&name).extension().is_none() {
                    if let Some(kind) = image::guess_format(&bytes).ok().and_then(|f| f.extensions_str().first().copied()) {
                        name = format!("{name}.{kind}");
                    }
                }
                let path = unused_path(&dirs::download_dir().unwrap_or_else(std::env::temp_dir), &name);
                std::fs::write(&path, bytes).map(|_| path).map_err(|e| e.to_string())
            });
            let _ = this.update(cx, |this, cx| match saved {
                Ok(path) => {
                    this.say(format!("Saved to {}", path.display()), cx);
                    cx.reveal_path(&path);
                }
                Err(why) => this.say(format!("Could not save it: {why}"), cx),
            });
        })
        .detach();
    }

    pub fn react(&mut self, target: &str, emoji: &str, on: bool, cx: &mut Context<Self>) {
        let Some(space) = self.space() else { return };
        space.write(|c| c.react(target, emoji, on));
        cx.notify();
    }

    fn render_reply_line(&self, target: Option<&Arc<Message>>, row: &RowContext, t: &Theme, _cx: &mut Context<Self>) -> AnyElement {
        let Some(target) = target else {
            return div().text_size(px(13.)).text_color(t.text_muted).italic().child("Replying to a message that isn't here").into_any_element();
        };
        let p = if target.retracted { Rich { text: "deleted message".into(), marks: vec![] } } else { preview(&target.text, &row.names, Some(&row.auth)) };
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(13.))
            .line_height(px(18.))
            .text_color(t.text_secondary)
            .child(div().w(px(18.)).h(px(8.)).flex_none().border_l_2().border_t_2().border_color(t.border).rounded_tl(px(6.)).mt(px(6.)))
            .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(t.name_colour(&target.author)).child(target.name.clone()))
            .child(div().flex_1().min_w_0().truncate().child(rich_text(SharedString::from(format!("rp-{}", target.id)), &p, t, &Default::default(), "")))
            .into_any_element()
    }

    fn render_poll(&mut self, m: &Arc<Message>, poll: &nook_core::log::Poll, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let total = poll.total.max(1) as f32;
        let mut card = div().flex().flex_col().gap(px(6.)).mt(px(6.)).p(px(14.)).max_w(px(440.)).rounded(px(14.)).bg(t.surface_1).border_1().border_color(t.border);
        card = card.child(div().font_weight(FontWeight::BOLD).child(poll.question.clone()));
        for (i, option) in poll.options.iter().enumerate() {
            let votes = poll.votes.get(&i).map(|v| v.len()).unwrap_or(0);
            let share = votes as f32 / total;
            let chosen = poll.mine == Some(i);
            let target = m.id.clone();
            card = card.child(
                div()
                    .id(SharedString::from(format!("vote-{}-{i}", m.id)))
                    .relative()
                    .h(px(36.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if chosen { t.accent } else { t.border })
                    .overflow_hidden()
                    .cursor_pointer()
                    .child(div().absolute().top_0().left_0().bottom_0().w(gpui::relative(share)).bg(if chosen { t.accent_soft } else { t.surface_2 }))
                    .child(div().absolute().inset_0().flex().items_center().px(px(12.)).gap(px(8.)).child(div().flex_1().truncate().child(option.clone())).child(div().text_size(px(13.)).text_color(t.text_muted).child(votes.to_string())))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(space) = this.space() {
                            space.write(|c| c.vote(&target, i));
                        }
                        cx.notify();
                    })),
            );
        }
        card.child(div().text_size(px(12.)).text_color(t.text_muted).child(if poll.total == 1 { "1 vote".to_string() } else { format!("{} votes", poll.total) })).into_any_element()
    }

    pub(crate) fn render_block(&mut self, id: &str, bi: usize, block: Block, t: &Theme, opened: &std::collections::HashSet<usize>, cx: &mut Context<Self>) -> AnyElement {
        let key = |n: usize| SharedString::from(format!("b-{id}-{bi}-{n}"));
        match block {
            Block::Para(rich) => self.clickable(key(0), (bi, 0, String::new()), &rich, t, opened, id, cx),
            Block::Heading(level, rich) => div()
                .font_family(DISPLAY)
                .font_weight(FontWeight::BOLD)
                .text_size(px(match level {
                    1 => 22.,
                    2 => 19.,
                    _ => 17.,
                }))
                .line_height(px(28.))
                .child(self.clickable(key(0), (bi, 0, String::new()), &rich, t, opened, id, cx))
                .into_any_element(),
            Block::Code { text, .. } => div()
                .id(key(0))
                .w_full()
                .max_w(px(720.))
                .px(px(12.))
                .py(px(10.))
                .rounded(px(10.))
                .bg(t.surface_2)
                .border_1()
                .border_color(t.border)
                .font_family(crate::theme::mono())
                .text_size(px(13.))
                .line_height(px(19.))
                .overflow_x_scroll()
                .child(self.plain_words(id, plain_piece(bi, text), t))
                .into_any_element(),
            Block::Quote(rows) => {
                let mut q = div().flex().flex_col().pl(px(12.)).border_l_4().border_color(t.border_strong.opacity(0.5)).text_color(t.text_secondary);
                for (n, r) in rows.iter().enumerate() {
                    q = q.child(self.clickable(key(n), (bi, n, String::new()), r, t, opened, id, cx));
                }
                q.into_any_element()
            }
            Block::List { ordered, items } => {
                let mut l = div().flex().flex_col().pl(px(6.));
                for (n, item) in items.iter().enumerate() {
                    let mark = list_mark(ordered, n);
                    l = l.child(div().flex().gap(px(8.)).child(div().flex_none().min_w(px(16.)).text_color(t.text_muted).child(mark.clone())).child(div().flex_1().min_w_0().child(self.clickable(key(n), (bi, n, format!("{mark} ")), item, t, opened, id, cx))));
                }
                l.into_any_element()
            }
        }
    }

    /// Plain words that can be picked and copied.
    pub(crate) fn plain_words(&self, item: &str, piece: Piece, t: &Theme) -> AnyElement {
        let text = rich_styled(&piece.rich, t, &Default::default(), false, self.picked_in(item, &piece));
        let layout = text.layout().clone();
        self.selectable(item, piece, layout, text).into_any_element()
    }

    /// Rich text whose links open, whose mentions open a profile and whose spoilers open on a click.
    /// `place` is its block, its row in that, and what stands before it.
    #[allow(clippy::too_many_arguments)]
    fn clickable(&mut self, key: SharedString, place: (usize, usize, String), rich: &Rich, t: &Theme, opened: &std::collections::HashSet<usize>, message: &str, cx: &mut Context<Self>) -> AnyElement {
        let padded = pad_mentions(rich);
        let rich = padded.as_ref().unwrap_or(rich);
        let targets: Vec<(Range<usize>, Mark)> = rich.marks.iter().filter(|(_, m)| matches!(m, Mark::Link(_) | Mark::Mention { .. } | Mark::Spoiler(_))).cloned().collect();
        let piece = Piece { block: place.0, row: place.1, lead: place.2, rich: rich.clone() };
        let text = rich_styled(rich, t, opened, false, self.picked_in(message, &piece));
        let layout = text.layout().clone();
        let tags = mention_tags(&text, rich, t);
        let item = message;
        if targets.is_empty() {
            return self.selectable(item, piece, layout, text).into_any_element();
        }
        let ranges: Vec<Range<usize>> = targets.iter().map(|(r, _)| r.clone()).collect();
        let view = cx.entity();
        let message = message.to_string();
        let text = InteractiveText::new(key, text)
            .on_click(ranges, move |ix, window, cx: &mut App| {
                let Some((_, mark)) = targets.get(ix) else { return };
                // The end of a drag over it, not a click on it.
                if view.read(cx).select.dragged {
                    return;
                }
                match mark {
                    Mark::Link(url) => cx.open_url(url),
                    Mark::Mention { key, .. } if key != nook_core::words::EVERYONE => {
                        let who = key.clone();
                        view.update(cx, |this, cx| this.open_dialog(Dialog::Profile(who), window, cx));
                    }
                    Mark::Spoiler(n) => {
                        let (m, n) = (message.clone(), *n);
                        view.update(cx, |this, cx| {
                            this.open_spoilers.insert((m, n));
                            let count = this.list.item_count();
                            this.list.splice(0..count, count);
                            cx.notify();
                        });
                    }
                    _ => {}
                }
            });
        match tags {
            Some(tags) => self.selectable(item, piece, layout, div().relative().child(tags).child(text)).into_any_element(),
            None => self.selectable(item, piece, layout, text).into_any_element(),
        }
    }
}

/// Rich text as styled runs. Overlapping marks are cut into pieces that each carry them all.
/// `behind` gives a mention its own colour behind the words, where no tag is drawn under them.
/// `picked` is the part picked to copy.
fn rich_styled(rich: &Rich, t: &Theme, opened: &std::collections::HashSet<usize>, behind: bool, picked: Option<Range<usize>>) -> StyledText {
    let mut cuts: Vec<usize> = vec![0, rich.text.len()];
    for (r, _) in &rich.marks {
        cuts.push(r.start);
        cuts.push(r.end);
    }
    cuts.extend(picked.iter().flat_map(|r| [r.start, r.end]));
    cuts.sort_unstable();
    cuts.dedup();
    let mut highlights = Vec::new();
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a >= b {
            continue;
        }
        let mut style = HighlightStyle::default();
        let mut any = false;
        for (r, mark) in &rich.marks {
            if r.start <= a && b <= r.end {
                any = true;
                let add = match mark {
                    Mark::Bold => HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() },
                    Mark::Italic => HighlightStyle { font_style: Some(FontStyle::Italic), ..Default::default() },
                    Mark::Strike => HighlightStyle { strikethrough: Some(StrikethroughStyle { thickness: px(1.), color: Some(t.text_secondary) }), ..Default::default() },
                    Mark::Code => HighlightStyle { background_color: Some(t.surface_2), color: Some(t.accent_text), ..Default::default() },
                    Mark::Spoiler(n) if !opened.contains(n) => HighlightStyle { background_color: Some(t.text_primary), color: Some(t.text_primary), ..Default::default() },
                    Mark::Spoiler(_) => HighlightStyle { background_color: Some(t.surface_2), ..Default::default() },
                    Mark::Link(_) => HighlightStyle { color: Some(t.accent_text), underline: Some(UnderlineStyle { thickness: px(1.), color: Some(t.accent_text), wavy: false }), ..Default::default() },
                    Mark::Mention { mine, colour, .. } => {
                        let tag = t.tag(colour, *mine);
                        HighlightStyle { color: Some(tag.ink), background_color: behind.then_some(tag.fill), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() }
                    }
                };
                style = style.highlight(add);
            }
        }
        // A spoiler nobody opened stays black.
        let hidden = rich.marks.iter().any(|(r, m)| r.start <= a && b <= r.end && matches!(m, Mark::Spoiler(n) if !opened.contains(n)));
        if !hidden && picked.as_ref().is_some_and(|r| r.start <= a && b <= r.end) {
            any = true;
            style.background_color = Some(t.accent.opacity(0.3));
        }
        if any {
            // Byte ranges must land on characters: cuts come from marks, which do.
            highlights.push((a..b, style));
        }
    }
    StyledText::new(SharedString::from(rich.text.clone())).with_highlights(highlights)
}

/// The same text with room at both ends of each mention, for the tag drawn behind it. None when
/// it mentions nobody.
pub(crate) fn pad_mentions(rich: &Rich) -> Option<Rich> {
    const ROOM: &str = "\u{a0}";
    let mut names: Vec<Range<usize>> = rich.marks.iter().filter(|(_, m)| matches!(m, Mark::Mention { .. })).map(|(r, _)| r.clone()).collect();
    if names.is_empty() {
        return None;
    }
    names.sort_by_key(|r| r.start);
    let mut text = String::with_capacity(rich.text.len() + names.len() * 2 * ROOM.len());
    let mut from = 0;
    for r in &names {
        text.push_str(&rich.text[from..r.start]);
        text.push_str(ROOM);
        text.push_str(&rich.text[r.clone()]);
        text.push_str(ROOM);
        from = r.end;
    }
    text.push_str(&rich.text[from..]);
    // A mark that starts or ends where a name does takes the room in with it.
    let moved = |at: usize| at + ROOM.len() * names.iter().map(|r| usize::from(r.start < at) + usize::from(r.end <= at)).sum::<usize>();
    let marks = rich.marks.iter().map(|(r, m)| (moved(r.start)..moved(r.end), m.clone())).collect();
    Some(Rich { text, marks })
}

/// The tags under the names a text mentions, rounded as the web client draws them. Put it before
/// the text: it is drawn first, from where the text was laid out.
fn mention_tags(text: &StyledText, rich: &Rich, t: &Theme) -> Option<impl IntoElement + use<>> {
    let tags: Vec<(Range<usize>, crate::theme::Tag)> = rich
        .marks
        .iter()
        .filter_map(|(r, m)| match m {
            Mark::Mention { mine, colour, .. } => Some((r.clone(), t.tag(colour, *mine))),
            _ => None,
        })
        .collect();
    let layout = text.layout().clone();
    (!tags.is_empty()).then(|| {
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let bounds = layout.bounds();
                for (range, tag) in &tags {
                    for b in crate::mentions::tag_boxes(range, '\u{a0}'.len_utf8(), bounds.left(), bounds.right(), layout.line_height(), |at| layout.position_for_index(at)) {
                        window.paint_quad(crate::mentions::tag_quad(b, tag, 6.));
                    }
                }
            },
        )
        .absolute()
        .size_full()
    })
}

/// Rich text drawn plainly, for a line over a reply.
fn rich_text(_key: SharedString, rich: &Rich, t: &Theme, opened: &std::collections::HashSet<usize>, _message: &str) -> StyledText {
    rich_styled(rich, t, opened, true, None)
}

fn size_label(bytes: u64) -> String {
    let b = bytes as f64;
    if b < 1024.0 {
        format!("{bytes} B")
    } else if b < 1024.0 * 1024.0 {
        format!("{:.0} KB", b / 1024.0)
    } else if b < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB", b / 1024.0 / 1024.0)
    } else {
        format!("{:.1} GB", b / 1024.0 / 1024.0 / 1024.0)
    }
}

/// A button in a channel's head: a 36px rounded square with one icon.
fn head_button(id: &'static str, name: &'static str, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = theme(cx);
    div()
        .id(id)
        .flex_none()
        .size(px(36.))
        .rounded(px(10.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(t.hover()))
        .child(icon(name, 20., t.text_secondary))
}

/// A label of who reacted names this many, then how many more.
const REACTED_NAMES_MAX: usize = 12;

/// The names of who reacted, you first, as "You, Ada and Grace".
fn who_reacted<'a>(who: impl IntoIterator<Item = &'a String>, row: &RowContext) -> String {
    let (me, others): (Vec<&String>, Vec<&String>) = who.into_iter().partition(|k| **k == row.me);
    let mut names: Vec<String> = me.iter().map(|_| "You".to_string()).collect();
    names.extend(others.into_iter().map(|key| row.names.iter().find(|(k, _)| k == key).map(|(_, n)| n.clone()).unwrap_or_else(|| key.chars().take(8).collect())));
    listed(names)
}

fn listed(mut names: Vec<String>) -> String {
    if names.len() > REACTED_NAMES_MAX {
        let more = names.len() - REACTED_NAMES_MAX;
        names.truncate(REACTED_NAMES_MAX);
        names.push(format!("{more} more"));
    }
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((only, _)) => only.clone(),
        None => String::new(),
    }
}

/// The first web address in some text.
fn first_link(text: &str) -> Option<String> {
    nook_core::pictures::links(text).into_iter().map(|(a, b)| text[a..b].to_string()).find(|l| l.starts_with("https://") || l.starts_with("http://"))
}

/// A picture's own size, once it is decoded.
/// What stands over a picture in a channel marked NSFW: the picture blurred, once that is made,
/// and what a click does.
fn veil(blurred: Option<Arc<gpui::Image>>, width: f32, corner: f32) -> gpui::Div {
    div()
        .absolute()
        .inset_0()
        .children(blurred.map(|i| img(i).size_full().object_fit(ObjectFit::Cover).rounded(px(corner))))
        .child(
            div().absolute().inset_0().flex().items_center().justify_center().child(
                div()
                    .flex_none()
                    .px(px(if width < 180. { 7. } else { 12. }))
                    .py(px(5.))
                    .rounded(px(14.))
                    .bg(gpui::black().opacity(0.6))
                    .text_color(gpui::white())
                    .text_size(px(12.5))
                    .line_height(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .whitespace_nowrap()
                    .child(if width < 180. { "NSFW" } else { "NSFW · Click to show" }),
            ),
        )
}

pub(crate) fn image_size(image: &Arc<gpui::Image>) -> Option<(u32, u32)> {
    let bytes = image.bytes();
    match image.format() {
        gpui::ImageFormat::Png if bytes.len() > 24 => Some((u32::from_be_bytes(bytes[16..20].try_into().ok()?), u32::from_be_bytes(bytes[20..24].try_into().ok()?))),
        gpui::ImageFormat::Gif if bytes.len() > 10 => Some((u16::from_le_bytes([bytes[6], bytes[7]]) as u32, u16::from_le_bytes([bytes[8], bytes[9]]) as u32)),
        gpui::ImageFormat::Jpeg => jpeg_size(bytes),
        gpui::ImageFormat::Webp => webp_size(bytes),
        _ => None,
    }
}

fn jpeg_size(b: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    while i + 9 < b.len() {
        if b[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = b[i + 1];
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
            let h = u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32;
            let w = u16::from_be_bytes([b[i + 7], b[i + 8]]) as u32;
            return Some((w, h));
        }
        i += 2 + len;
    }
    None
}

fn webp_size(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() < 30 {
        return None;
    }
    match &b[12..16] {
        b"VP8X" => Some((1 + u32::from_le_bytes([b[24], b[25], b[26], 0]), 1 + u32::from_le_bytes([b[27], b[28], b[29], 0]))),
        b"VP8 " => Some(((u16::from_le_bytes([b[26], b[27]]) & 0x3FFF) as u32, (u16::from_le_bytes([b[28], b[29]]) & 0x3FFF) as u32)),
        b"VP8L" => {
            let bits = u32::from_le_bytes([b[21], b[22], b[23], b[24]]);
            Some(((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1))
        }
        _ => None,
    }
}

/// A file name safe to write: no folders, nothing Windows refuses.
/// A waiting file's picture, or a page when it has none.
fn face_of(f: &Pending, t: &Theme) -> AnyElement {
    match f.preview.clone() {
        Some(preview) => img(gpui::ImageSource::Image(preview)).flex_none().size(px(44.)).rounded(px(8.)).object_fit(ObjectFit::Cover).into_any_element(),
        None => div().flex_none().size(px(44.)).rounded(px(8.)).bg(t.surface_2).flex().items_center().justify_center().child(icon("file", 20., t.text_secondary)).into_any_element(),
    }
}

/// Over a picture that is coming: how far it is.
fn on_its_way(along: crate::transfers::Along, width: f32) -> gpui::Div {
    let words = if width < 200. { along.percent().unwrap_or_else(|| "…".into()) } else { along.words() };
    div().absolute().inset_0().flex().items_center().justify_center().child(
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .px(px(12.))
            .py(px(8.))
            .rounded(px(12.))
            .bg(gpui::black().opacity(0.6))
            .text_color(gpui::white())
            .text_size(px(12.))
            .line_height(px(16.))
            .child(words)
            .when(width >= 200., |d| d.child(progress(along.part(), gpui::white(), gpui::white().opacity(0.25)))),
    )
}

/// In place of a picture that did not come. A click on it asks again.
/// A picture that came, of a kind that is not drawn here. A click opens the page to save it.
fn cannot_show(width: f32, name: &str, t: &Theme) -> gpui::Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .px(px(10.))
        .text_size(px(12.))
        .text_color(t.text_muted)
        .child(icon("file", 18., t.text_secondary))
        .when(width >= 120., |d| d.child(div().max_w_full().truncate().text_color(t.text_secondary).child(name.to_string())).child("Click to save it"))
}

fn did_not_come(width: f32, t: &Theme) -> gpui::Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(t.text_muted)
        .child(icon("refresh", 18., t.text_secondary))
        .when(width >= 120., |d| d.child("Did not load").child(div().text_color(t.text_secondary).child("Click to try again")))
}

fn safe_name(name: &str) -> String {
    let cleaned: String = name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).collect();
    let cleaned = cleaned.trim().trim_matches('.').to_string();
    if cleaned.is_empty() { "file".into() } else { cleaned }
}

/// The name in a folder, with (2), (3)… added when it is taken.
fn unused_path(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    (2..).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| !p.exists()).unwrap_or(first)
}

/// A voice message, as the apps name them, rather than any other sound file.
fn f_is_voice(f: &nook_core::clean::Attachment) -> bool {
    f.mime.starts_with("audio/") && nook_media::voice_note::is_voice_message(&f.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_read_as_a_list() {
        let some = |n: usize| (0..n).map(|i| format!("P{i}")).collect::<Vec<_>>();
        assert_eq!(listed(some(1)), "P0");
        assert_eq!(listed(some(2)), "P0 and P1");
        assert_eq!(listed(some(3)), "P0, P1 and P2");
        assert!(listed(some(15)).ends_with("P11 and 3 more"));
    }

    #[test]
    fn room_round_the_names() {
        let names = vec![("k".to_string(), "Anil".to_string())];
        let Block::Para(rich) = Reader { names: &names, me: "", auth: None }.blocks("**hi** @anil, **yo** @anil").remove(0) else { panic!() };
        let padded = pad_mentions(&rich).unwrap();
        assert_eq!(padded.text, "hi \u{a0}@Anil\u{a0}, yo \u{a0}@Anil\u{a0}");
        let words: Vec<&str> = padded.marks.iter().map(|(r, _)| &padded.text[r.clone()]).collect();
        assert_eq!(words, ["hi", "\u{a0}@Anil\u{a0}", "yo", "\u{a0}@Anil\u{a0}"]);
        assert!(pad_mentions(&Rich { text: "hi".into(), marks: vec![] }).is_none());
    }
}
