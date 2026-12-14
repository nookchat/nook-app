//! Home with no conversation open: the newest talk of every space you are in, and the way to make
//! a space or join one.

use std::sync::Arc;

use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, SharedString, Window};
use nook_core::log::Message;
use nook_core::registry;
use nook_core::space::Space;
use nook_core::words::known_names;

use crate::app::{Dialog, NookApp, Page};
use crate::theme::{theme, DISPLAY};
use crate::widgets::{ago, avatar, button, ghost, icon, pill, space_face, Kind};

/// At most this many channels at once, the one talked in last first.
const MOST_CHANNELS: usize = 30;
/// The newest messages shown of each.
const MOST_MESSAGES: usize = 3;
/// How much of a message is shown.
const MOST_LETTERS: usize = 280;

/// One channel in the feed, with the newest of what was said in it.
struct Talk {
    space: Arc<Space>,
    space_name: String,
    space_picture: String,
    label: String,
    unread: usize,
    mentions: usize,
    /// When the newest message came.
    last: f64,
    lines: Vec<Line>,
}

struct Line {
    message: Arc<Message>,
    name: String,
    picture: String,
    words: String,
    /// Written since you last read the channel, by somebody else.
    new: bool,
}

/// What a message says, on a line or two.
fn words_of(m: &Message, known: &[(String, String)]) -> String {
    if let Some(poll) = &m.poll {
        return format!("Poll: {}", poll.question);
    }
    let mut said = crate::format::preview(&m.text, known, None).text;
    if said.is_empty() {
        said = m.embeds.iter().find_map(|e| [&e.title, &e.description].into_iter().find(|w| !w.is_empty())).map(|w| crate::format::preview(w, known, None).text).unwrap_or_default();
    }
    if said.chars().count() > MOST_LETTERS {
        said = said.chars().take(MOST_LETTERS).collect::<String>().trim_end().to_string() + "…";
    }
    said
}

/// What came with a message: 2 pictures · notes.txt.
fn files_of(m: &Message) -> String {
    let count = |kind: &str| m.files.iter().filter(|f| f.mime.starts_with(kind)).count();
    let some = |n: usize, one: &str, many: &str| match n {
        0 => None,
        1 => Some(one.to_string()),
        n => Some(format!("{n} {many}")),
    };
    let mut parts: Vec<String> = [some(count("image/"), "Picture", "pictures"), some(count("video/"), "Video", "videos"), some(count("audio/"), "Recording", "recordings")].into_iter().flatten().collect();
    let rest: Vec<&str> = m.files.iter().filter(|f| !["image/", "video/", "audio/"].iter().any(|k| f.mime.starts_with(k))).map(|f| f.name.as_str()).collect();
    match rest.len() {
        0 => {}
        1 => parts.push(rest[0].to_string()),
        n => parts.push(format!("{n} files")),
    }
    parts.join(" · ")
}

/// Every channel with something said in it, the newest first. Muted ones stay out of it.
fn talks() -> Vec<Talk> {
    let mut out = Vec::new();
    // Only the newest few are made ready to show: this runs each time Home is drawn.
    let spaces = registry::all();
    let mut when: Vec<f64> = Vec::new();
    for space in &spaces {
        let chat = space.chat.lock();
        for channel in chat.log.channel_list(false) {
            if let Some(m) = chat.log.messages_in(&channel.name).iter().rev().find(|m| !m.retracted) {
                if !crate::notify::channel_muted(&space.room.id, &channel.name) {
                    when.push(m.at);
                }
            }
        }
    }
    when.sort_by(|a, b| b.total_cmp(a));
    let oldest = when.get(MOST_CHANNELS - 1).copied().unwrap_or(f64::MIN);
    for space in spaces {
        let room = space.room.id.clone();
        let marks = space.note().and_then(|n| n.read).unwrap_or_default();
        let title = space.note().map(|n| n.title).unwrap_or_default();
        let chat = space.chat.lock();
        let names = chat.log.names();
        let known = known_names(&names);
        let avatars = chat.log.avatars();
        let unread = chat.unread(&marks);
        let space_name = [chat.log.space_name(), title, "Unnamed space".to_string()].into_iter().find(|n| !n.is_empty()).unwrap_or_default();
        let space_picture = chat.log.space_picture();
        for channel in chat.log.channel_list(false) {
            if crate::notify::channel_muted(&room, &channel.name) {
                continue;
            }
            let messages = chat.log.messages_in(&channel.name);
            let newest: Vec<Arc<Message>> = messages.iter().rev().filter(|m| !m.retracted).take(MOST_MESSAGES).cloned().collect();
            let Some(last) = newest.first().map(|m| m.at).filter(|at| *at >= oldest) else { continue };
            let mark = marks.get(&channel.name).copied().unwrap_or(0);
            let lines = newest
                .into_iter()
                .rev()
                .map(|m| Line {
                    name: names.get(&m.author).cloned().filter(|_| m.hook.is_none()).unwrap_or_else(|| m.name.clone()),
                    picture: if m.hook.is_some() { String::new() } else { avatars.get(&m.author).cloned().unwrap_or_default() },
                    words: words_of(&m, &known),
                    new: m.author != chat.me && m.lamport > mark,
                    message: m,
                })
                .collect();
            let waiting = unread.get(&channel.name).copied().unwrap_or_default();
            out.push(Talk {
                space: space.clone(),
                space_name: space_name.clone(),
                space_picture: space_picture.clone(),
                label: channel.label.clone(),
                unread: waiting.count,
                mentions: waiting.mentions,
                last,
                lines,
            });
        }
    }
    out.sort_by(|a, b| b.last.total_cmp(&a.last));
    out.truncate(MOST_CHANNELS);
    out
}

impl NookApp {
    /// Opens the channel a message is in, at that message.
    fn open_from_feed(&mut self, space: &Arc<Space>, m: &Message, window: &mut Window, cx: &mut Context<Self>) {
        self.home_dm = None;
        self.side = None;
        self.go(Page::Space(space.room.id.clone()), window, cx);
        self.jump_to(m, window, cx);
    }

    pub fn render_feed(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let talks = talks();
        let narrow = window.viewport_size().width < px(900.);
        let head = div()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .flex_1()
                    .min_w(px(200.))
                    .flex()
                    .flex_col()
                    .child(div().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(28.)).line_height(px(34.)).child("Home"))
                    .child(div().text_size(px(14.)).text_color(t.text_muted).child("The latest from all your spaces")),
            )
            .child(button("home-join-space", "Join a space", Kind::Secondary, cx).h(px(40.)).on_click(cx.listener(|this, _, window, cx| this.open_dialog(Dialog::Join, window, cx))))
            .child(button("home-new-space", "New space", Kind::Accent, cx).h(px(40.)).on_click(cx.listener(|this, _, window, cx| this.open_dialog(Dialog::Make, window, cx))));

        let mut feed = div().flex().flex_col().gap(px(12.));
        if talks.is_empty() {
            let coming = !registry::listed() || registry::all().iter().any(|s| !s.history_in());
            feed = feed.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .py(px(56.))
                    .child(ghost(88., cx))
                    .child(div().font_weight(FontWeight::BOLD).text_size(px(16.)).child(if coming { "Loading your spaces" } else { "Nothing said yet" }))
                    .when(!coming, |d| d.child(div().text_size(px(13.)).text_color(t.text_muted).child("What people write in your spaces shows here."))),
            );
        }
        for talk in talks {
            feed = feed.child(self.render_talk(talk, cx));
        }

        div()
            .id("home")
            .track_scroll(&self.scroll("home"))
            .flex_1()
            .h_full()
            .overflow_y_scroll()
            .child(div().w_full().max_w(px(800.)).mx_auto().px(px(if narrow { 16. } else { 28. })).pt(px(24.)).pb(px(40.)).flex().flex_col().gap(px(20.)).child(head).child(feed))
            .into_any_element()
    }

    fn render_talk(&self, talk: Talk, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let Talk { space, space_name, space_picture, label, unread, mentions, last, lines } = talk;
        let room = space.room.id.clone();
        let Some(newest) = lines.last().map(|l| l.message.clone()) else { return div().into_any_element() };
        let channel = newest.channel.clone();
        let go = space.clone();
        let mut card = div()
            .id(SharedString::from(format!("feed-{room}-{channel}")))
            .flex_none()
            .flex()
            .flex_col()
            .p(px(8.))
            .rounded(px(16.))
            .bg(t.surface_1)
            .border_1()
            .border_color(t.border)
            .child(
                div()
                    .id(SharedString::from(format!("feed-head-{room}-{channel}")))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.hover()))
                    .child(space_face(&room, &space_name, &space_picture, 26., cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_baseline()
                            .gap(px(8.))
                            .child(div().flex_none().max_w(px(320.)).truncate().font_weight(FontWeight::BOLD).text_size(px(15.)).child(format!("#{label}")))
                            .child(div().min_w_0().truncate().text_size(px(13.)).text_color(t.text_muted).child(space_name)),
                    )
                    .when(mentions > 0, |d| d.child(pill(format!("@ {mentions}"), true, cx)))
                    .when(mentions == 0 && unread > 0, |d| d.child(pill(format!("{unread} new"), false, cx)))
                    .child(div().flex_none().text_size(px(12.)).text_color(t.text_muted).child(ago(last)))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_from_feed(&go, &newest, window, cx))),
            );
        for line in lines {
            let m = line.message.clone();
            let go = space.clone();
            let files = files_of(&m);
            card = card.child(
                div()
                    .id(SharedString::from(format!("feed-line-{}", m.id)))
                    .flex()
                    .gap(px(10.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.hover()))
                    .child(div().flex_none().w(px(26.)).pt(px(2.)).child(avatar(&m.author, &line.name, &line.picture, 26., cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.))
                                    .child(div().min_w_0().truncate().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(line.name.clone()))
                                    .child(div().flex_none().text_size(px(11.5)).text_color(t.text_muted).child(ago(m.at)))
                                    .when(line.new, |d| d.child(div().flex_none().size(px(7.)).rounded_full().bg(t.accent))),
                            )
                            .when(!line.words.is_empty(), |d| d.child(div().text_size(px(14.)).line_height(px(20.)).text_color(t.text_secondary).line_clamp(3).child(line.words.clone())))
                            .when(!files.is_empty(), |d| {
                                d.child(div().flex().items_center().gap(px(5.)).text_size(px(13.)).line_height(px(20.)).text_color(t.text_muted).child(icon("image", 13., t.text_muted)).child(div().min_w_0().truncate().child(files)))
                            }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| this.open_from_feed(&go, &m, window, cx))),
            );
        }
        card.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nook_core::clean::Attachment;

    fn file(name: &str, mime: &str) -> Attachment {
        Attachment { id: String::new(), name: name.into(), mime: mime.into(), size: 1, key: String::new(), w: None, h: None, dur: None, thumb: None, poster: None, chunk: None }
    }

    #[test]
    fn files_are_said_in_words() {
        let with = |files: Vec<Attachment>| files_of(&Message { files, ..Default::default() });
        assert_eq!(with(vec![]), "");
        assert_eq!(with(vec![file("a.png", "image/png")]), "Picture");
        assert_eq!(with(vec![file("a.png", "image/png"), file("b.png", "image/png"), file("notes.txt", "text/plain")]), "2 pictures · notes.txt");
        assert_eq!(with(vec![file("a.zip", "application/zip"), file("b.zip", "application/zip"), file("c.mp4", "video/mp4")]), "Video · 2 files");
    }

    #[test]
    fn long_words_are_cut_and_spoilers_stay_hidden() {
        let said = |text: &str| words_of(&Message { text: text.into(), ..Default::default() }, &[]);
        assert_eq!(said("**hello** there"), "hello there");
        assert!(!said("it was ||the butler||").contains("butler"));
        assert!(said(&"word ".repeat(200)).chars().count() <= MOST_LETTERS + 1);
    }
}
