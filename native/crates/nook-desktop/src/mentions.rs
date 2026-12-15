//! Picking a person to mention, as the web client does it: write @ in a message box and the names
//! that fit stand over it. Up and down move, Enter or Tab takes one, Escape closes the list. The
//! same list offers emoji for a code being written, as in :laugh.

use std::collections::HashSet;
use std::ops::Range;

use gpui::{anchored, deferred, div, fill, point, prelude::*, px, AnyElement, Bounds, Context, Entity, Hsla, MouseButton, PaintQuad, Pixels, Point, SharedString};
use nook_core::log::Authority;
use nook_core::words::{find_mentions, known_names, EVERYONE};

use crate::app::NookApp;
use crate::emoji;
use crate::theme::{theme, Tag};
use crate::widgets::input::{InputEvent, Pick, TextInput};
use crate::widgets::{avatar, icon, presence_dot};

/// The most people the list shows, beside everyone.
const MOST: usize = 6;
/// No name is longer, so past this it is not one being written.
const LONGEST: usize = 24;

/// What the list offers.
enum Choices {
    /// Key and name, as they show.
    People(Vec<(String, String)>),
    /// What stands beside it, and the emoji.
    Emoji(Vec<(String, &'static str)>),
}

impl Choices {
    fn len(&self) -> usize {
        match self {
            Choices::People(people) => people.len(),
            Choices::Emoji(codes) => codes.len(),
        }
    }
}

/// The list of names or emoji over a message box.
pub struct Suggest {
    /// Over the thread's box, not the channel's.
    thread: bool,
    /// Where the @ or the colon is, in bytes.
    at: usize,
    choices: Choices,
    on: usize,
}

/// The @ being written just before the cursor, and what of a name comes after it.
fn being_written(before: &str) -> Option<(usize, &str)> {
    let at = before.rfind('@')?;
    let starts_word = before[..at].chars().next_back().is_none_or(|c| c.is_whitespace() || c == '(');
    let part = &before[at + 1..];
    (starts_word && part.encode_utf16().count() <= LONGEST && !part.contains('\n')).then_some((at, part))
}

/// Everyone, then the people whose name starts with `part`: those who are here first.
fn fitting(part: &str, names: &[(String, String)], me: &str, online: &HashSet<String>) -> Vec<(String, String)> {
    let part = part.to_lowercase();
    let mut people: Vec<(String, String)> = names.iter().filter(|(key, name)| key != me && name.to_lowercase().starts_with(&part)).cloned().collect();
    people.sort_by_cached_key(|(key, name)| (!online.contains(key), name.to_lowercase(), key.clone()));
    people.truncate(MOST);
    if "everyone".starts_with(&part) {
        people.insert(0, (EVERYONE.to_string(), "everyone".to_string()));
    }
    people
}

/// The boxes behind a stretch of drawn text, one for each line it is on, from where `position`
/// says each byte is. `first` is how many bytes its first character has.
pub fn tag_boxes(range: &Range<usize>, first: usize, left: Pixels, right: Pixels, line_height: Pixels, position: impl Fn(usize) -> Option<Point<Pixels>>) -> Vec<Bounds<Pixels>> {
    let (Some(mut a), Some(next), Some(b)) = (position(range.start), position(range.start + first), position(range.end)) else { return Vec::new() };
    // At a wrap the start counts as the end of the line before: the words are on the next one.
    if next.y > a.y {
        a = point(left, next.y);
    }
    let last = ((b.y - a.y) / line_height).round().max(0.) as usize;
    (0..=last)
        .map(|n| {
            let top = a.y + line_height * n as f32;
            let from = if n == 0 { a.x } else { left };
            let to = if n == last { b.x } else { right };
            Bounds::from_corners(point(from, top), point(to, top + line_height))
        })
        .filter(|b| b.right() > b.left())
        .collect()
}

/// One box of a tag, rounded.
pub fn tag_quad(bounds: Bounds<Pixels>, tag: &Tag, radius: f32) -> PaintQuad {
    let quad = fill(bounds, tag.fill).corner_radii(px(radius));
    match tag.edge {
        Some(edge) => quad.border_widths(px(1.)).border_color(edge),
        None => quad,
    }
}

impl NookApp {
    fn message_box(&self, thread: bool) -> Entity<TextInput> {
        if thread { self.thread_composer.clone() } else { self.composer.clone() }
    }

    /// What a message box says, for the list over it. True when the list took it.
    pub fn on_suggest(&mut self, thread: bool, event: &InputEvent, cx: &mut Context<Self>) -> bool {
        match event {
            InputEvent::Changed => {
                self.look_for_choices(thread, cx);
                false
            }
            InputEvent::Pick(pick) => {
                let Some(list) = self.suggest.as_mut().filter(|s| s.thread == thread) else { return true };
                let count = list.choices.len();
                match pick {
                    Pick::Up => list.on = (list.on + count - 1) % count,
                    Pick::Down => list.on = (list.on + 1) % count,
                    Pick::Take => {
                        let on = list.on;
                        self.take_choice(on, cx);
                    }
                    Pick::Close => self.close_suggest(cx),
                }
                cx.notify();
                true
            }
            _ => false,
        }
    }

    fn look_for_choices(&mut self, thread: bool, cx: &mut Context<Self>) {
        let field = self.message_box(thread);
        let code = {
            let field = field.read(cx);
            emoji::being_written(&field.text()[..field.cursor()]).filter(|_| field.by_hand).map(|w| (w.at, w.code.to_string(), w.closed))
        };
        match code {
            // The second colon was typed: the code turns into its emoji there and then.
            Some((at, code, true)) => {
                if let Some(emoji) = emoji::emoji_for(&code) {
                    self.close_suggest(cx);
                    field.update(cx, |f, cx| f.replace(at..f.cursor(), emoji, cx));
                    return;
                }
                self.suggest_names(thread, cx);
            }
            Some((at, code, false)) => {
                let codes = emoji::starting_with(&code);
                self.show_choices(thread, (!codes.is_empty()).then_some((at, Choices::Emoji(codes))), cx);
            }
            None => self.suggest_names(thread, cx),
        }
    }

    fn suggest_names(&mut self, thread: bool, cx: &mut Context<Self>) {
        let found = {
            let field = self.message_box(thread);
            let field = field.read(cx);
            // Words put in the box by the app, as when a message is edited, are nobody writing a name.
            being_written(&field.text()[..field.cursor()]).filter(|_| field.by_hand).map(|(at, part)| (at, part.to_string()))
        };
        let found = found.zip(self.space()).and_then(|((at, part), space)| {
            let online = space.online();
            let chat = space.chat.lock();
            let people = fitting(&part, &known_names(&chat.log.names()), &chat.me, &online);
            (!people.is_empty()).then_some((at, Choices::People(people)))
        });
        self.show_choices(thread, found, cx);
    }

    /// Opens the list with these, or closes it when there are none.
    fn show_choices(&mut self, thread: bool, found: Option<(usize, Choices)>, cx: &mut Context<Self>) {
        if found.is_none() && self.suggest.as_ref().is_none_or(|s| s.thread != thread) {
            return;
        }
        self.close_suggest(cx);
        if let Some((at, choices)) = found {
            self.suggest = Some(Suggest { thread, at, choices, on: 0 });
            self.message_box(thread).update(cx, |f, _| f.picking = true);
        }
        cx.notify();
    }

    fn close_suggest(&mut self, cx: &mut Context<Self>) {
        if let Some(list) = self.suggest.take() {
            self.message_box(list.thread).update(cx, |f, _| f.picking = false);
            cx.notify();
        }
    }

    /// Puts the name or the emoji in, in place of the @ or the colon and what was written after it.
    fn take_choice(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(list) = &self.suggest else { return };
        let (thread, at) = (list.thread, list.at);
        let words = match &list.choices {
            Choices::People(people) => people.get(index).map(|(_, name)| format!("@{name} ")),
            Choices::Emoji(codes) => codes.get(index).map(|(_, emoji)| emoji.to_string()),
        };
        let Some(words) = words else { return };
        self.close_suggest(cx);
        self.message_box(thread).update(cx, |f, cx| {
            let cursor = f.cursor();
            if cursor > at {
                f.replace(at..cursor, &words, cx);
                // "@Sam " could still be the start of "@Sam Two": the list stays closed.
                f.by_hand = false;
            }
        });
    }

    /// Colours the names in a message box as they will look in the message.
    pub fn tag_box(&mut self, thread: bool, names: &[(String, String)], auth: &Authority, cx: &mut Context<Self>) {
        let t = theme(cx);
        let field = self.message_box(thread);
        let tags: Vec<(Range<usize>, Tag)> = find_mentions(field.read(cx).text(), names).into_iter().map(|m| (m.at..m.at + m.length, t.tag(colour_of(auth, &m.key), false))).collect();
        if field.read(cx).tags != tags {
            field.update(cx, |f, cx| {
                f.tags = tags;
                cx.notify();
            });
        }
    }

    /// The list, for the element that holds the box: it stands over that element's top left.
    pub fn render_suggest(&mut self, thread: bool, focused: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.suggest.as_ref().filter(|s| s.thread == thread)?;
        if !focused {
            self.close_suggest(cx);
            return None;
        }
        let space = self.space()?;
        let list = self.suggest.as_ref()?;
        let t = theme(cx);
        let online = space.online();
        let (avatars, auth) = {
            let chat = space.chat.lock();
            (chat.log.avatars(), chat.log.authority())
        };
        let picked: Hsla = t.text_primary.opacity(0.08);
        let mut menu = div()
            .id("mention-list")
            .flex()
            .flex_col()
            .min_w(px(160.))
            .max_w(px(260.))
            .p(px(4.))
            .rounded(px(14.))
            .bg(t.surface_1)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_suggest(cx)));
        // On the press, so the box keeps the keys.
        let option = |id: String, i: usize| {
            div()
                .id(SharedString::from(id))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .px(px(8.))
                .rounded(px(10.))
                .text_size(px(13.))
                .cursor_pointer()
                .when(i == list.on, |d| d.bg(picked))
                .hover(move |s| s.bg(picked))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                        this.take_choice(i, cx);
                    }),
                )
        };
        match &list.choices {
            Choices::People(people) => {
                for (i, (key, name)) in people.iter().enumerate() {
                    let face = if key == EVERYONE {
                        div().size(px(24.)).flex_none().rounded(px(12.)).bg(t.surface_2).flex().items_center().justify_center().child(icon("people", 14., t.text_secondary))
                    } else {
                        let here = online.contains(key);
                        let said = if here { space.said_by(key).unwrap_or_default() } else { Default::default() };
                        div()
                            .relative()
                            .flex_none()
                            .child(avatar(key, name, avatars.get(key).map(String::as_str).unwrap_or(""), 24., cx))
                            .child(div().absolute().right(px(-5.)).bottom(px(-5.)).child(presence_dot(crate::views::presence_look(&said, here), 10., t.surface_1, cx)))
                    };
                    menu = menu.child(
                        option(format!("mention-{key}"), i)
                            .min_h(px(36.))
                            .text_color(t.level_colour(colour_of(&auth, key)).unwrap_or(t.text_primary))
                            .child(face)
                            .child(div().min_w_0().truncate().child(name.clone())),
                    );
                }
            }
            Choices::Emoji(codes) => {
                for (i, (label, emoji)) in codes.iter().enumerate() {
                    menu = menu.child(
                        option(format!("emoji-code-{emoji}"), i)
                            .min_h(px(30.))
                            .child(div().flex_none().w(px(24.)).flex().justify_center().text_size(px(18.)).line_height(px(24.)).child(*emoji))
                            .child(div().min_w_0().truncate().text_color(t.text_muted).child(label.clone())),
                    );
                }
            }
        }
        Some(
            div()
                .absolute()
                .top(px(-6.))
                .left_0()
                .child(deferred(anchored().anchor(gpui::Anchor::BottomLeft).snap_to_window_with_margin(px(6.)).child(menu)).with_priority(2))
                .into_any_element(),
        )
    }
}

/// The colour of a person's level, or nothing for a plain member and for everyone.
pub fn colour_of<'a>(auth: &'a Authority, key: &str) -> &'a str {
    if key == EVERYONE { "" } else { &auth.level_of(key).colour }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_at_that_starts_a_word() {
        assert_eq!(being_written("@"), Some((0, "")));
        assert_eq!(being_written("hi @an"), Some((3, "an")));
        assert_eq!(being_written("(@Sam T"), Some((1, "Sam T")));
        assert_eq!(being_written("mail@an"), None);
        assert_eq!(being_written("@an\nil"), None);
        assert_eq!(being_written("@a name that is far too long to be one"), None);
        assert_eq!(being_written("nobody"), None);
    }

    #[test]
    fn people_who_fit() {
        let names: Vec<(String, String)> = [("a", "Anil"), ("b", "andy"), ("c", "Sam"), ("me", "Anna")].map(|(k, n)| (k.to_string(), n.to_string())).into();
        let online = HashSet::from(["a".to_string()]);
        let keys = |part: &str| fitting(part, &names, "me", &online).into_iter().map(|(k, _)| k).collect::<Vec<_>>();
        assert_eq!(keys(""), ["*", "a", "b", "c"]);
        assert_eq!(keys("AN"), ["a", "b"]);
        assert_eq!(keys("every"), ["*"]);
        assert!(keys("zed").is_empty());
    }

    #[test]
    fn a_tag_at_a_wrap() {
        // Five characters a line, ten pixels each; the end of a line wins over the next one's start.
        let position = |i: usize| {
            let line = if i == 0 { 0 } else { (i - 1) / 5 };
            Some(point(px((i - line * 5) as f32 * 10.), px(line as f32 * 20.)))
        };
        let boxes = |r: Range<usize>| tag_boxes(&r, 1, px(0.), px(50.), px(20.), position).into_iter().map(|b| (b.left(), b.top(), b.right())).collect::<Vec<_>>();
        assert_eq!(boxes(1..3), [(px(10.), px(0.), px(30.))]);
        assert_eq!(boxes(5..8), [(px(0.), px(20.), px(30.))]);
        assert_eq!(boxes(3..7), [(px(30.), px(0.), px(50.)), (px(0.), px(20.), px(20.))]);
    }
}
