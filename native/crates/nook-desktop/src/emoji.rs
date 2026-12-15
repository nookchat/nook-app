//! The emoji picker: a search, a tab for each group, and the grid. It puts an emoji in the
//! message box, or reacts with it to a message. Also the codes, as in :laugh:, that stand for one.

use std::collections::{HashMap, HashSet};

use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, SharedString, Window};
use once_cell::sync::Lazy;

use crate::app::NookApp;
use crate::emoji_data::{ALIASES, GROUPS};
use crate::theme::{theme, SANS};

#[derive(Clone, Debug, PartialEq)]
pub enum EmojiFor {
    Composer,
    /// A reaction to this message.
    React(String),
}

/// The emoji whose words start with what was typed, or contain it: the first come first.
pub fn find(query: &str) -> Vec<&'static str> {
    let q = query.trim().to_lowercase();
    let mut first = Vec::new();
    let mut later = Vec::new();
    for (_, _, _, items) in GROUPS {
        for item in items.iter() {
            let (emoji, words) = item.split_once(' ').unwrap_or((item, ""));
            if words.split(' ').any(|w| w.starts_with(&q)) {
                first.push(emoji);
            } else if words.contains(&q) {
                later.push(emoji);
            }
        }
    }
    first.extend(later);
    first
}

/// The longest code there is room for.
const LONGEST_CODE: usize = 32;
/// The most the list over a message box shows.
const MOST_CODES: usize = 8;

/// Every code in order, and where each is. As the web client makes them in src/ui/emoji.ts: a
/// word means the first emoji that has it, unless Slack's codes say another.
struct Codes {
    list: Vec<(&'static str, &'static str)>,
    at: HashMap<&'static str, usize>,
}

static CODES: Lazy<Codes> = Lazy::new(|| {
    let mut codes = Codes { list: Vec::new(), at: HashMap::new() };
    for (_, _, _, items) in GROUPS {
        for item in items.iter() {
            let Some((emoji, words)) = item.split_once(' ') else { continue };
            for word in words.split_whitespace() {
                if !codes.at.contains_key(word) {
                    codes.at.insert(word, codes.list.len());
                    codes.list.push((word, emoji));
                }
            }
        }
    }
    for (code, emoji) in ALIASES {
        match codes.at.get(code) {
            Some(i) => codes.list[*i].1 = emoji,
            None => {
                codes.at.insert(code, codes.list.len());
                codes.list.push((code, emoji));
            }
        }
    }
    codes
});

/// The emoji a code stands for, without its colons.
pub fn emoji_for(code: &str) -> Option<&'static str> {
    CODES.at.get(code.to_lowercase().as_str()).map(|i| CODES.list[*i].1)
}

/// What a list offers for a code being written: each emoji once, with the words beside it. The
/// code itself is first, then the codes that start so. After them come the other emoji the word
/// describes, each under a code of its own: more than the web client offers, which has one emoji
/// for "laugh".
pub fn starting_with(typed: &str) -> Vec<(String, &'static str)> {
    let typed = typed.to_lowercase();
    let exact = CODES.at.get(typed.as_str()).map(|i| CODES.list[*i]);
    let codes = exact.into_iter().chain(CODES.list.iter().copied().filter(|(code, _)| code.starts_with(&typed))).map(|(code, emoji)| (format!(":{code}:"), emoji));
    let described = GROUPS.iter().flat_map(|group| group.3.iter()).filter_map(|item| item.split_once(' ')).filter(|(_, words)| words.split(' ').any(|w| w.starts_with(&typed)));
    let described = described.map(|(emoji, words)| {
        let own = CODES.list.iter().find(|(_, e)| *e == emoji);
        (own.map(|(code, _)| format!(":{code}:")).unwrap_or_else(|| words.to_string()), emoji)
    });
    let mut seen = HashSet::new();
    codes.chain(described).filter(|(_, emoji)| seen.insert(*emoji)).take(MOST_CODES).collect()
}

fn in_code(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-')
}

/// A code being written just before the cursor.
#[derive(Debug, PartialEq)]
pub struct Written<'a> {
    /// Where its first colon is, in bytes.
    pub at: usize,
    pub code: &'a str,
    /// Its second colon is there.
    pub closed: bool,
}

/// The code just before the cursor. Its colon starts a word, so a time or an address is none, and
/// an open one has two letters, so :D and :p are left alone.
pub fn being_written(before: &str) -> Option<Written<'_>> {
    let (open, closed) = match before.strip_suffix(':') {
        Some(open) => (open, true),
        None => (before, false),
    };
    let (at, colon) = open.char_indices().rev().find(|(_, c)| !in_code(*c))?;
    let code = &open[at + colon.len_utf8()..];
    let starts_word = open[..at].chars().next_back().is_none_or(|c| c.is_whitespace() || c == '(');
    let least = if closed { 1 } else { 2 };
    (colon == ':' && starts_word && (least..=LONGEST_CODE).contains(&code.len())).then_some(Written { at, code, closed })
}

/// A message as it goes out: its codes made emoji, but not in `code`, nor in a command.
pub fn with_emoji(text: &str) -> String {
    let mut letters = text.chars();
    if letters.next() == Some('/') && letters.next().is_some_and(|c| c != '/' && !c.is_whitespace()) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let whole = match c {
            '`' => rest[1..].find('`').map(|end| end + 2),
            ':' => {
                let length = rest[1..].find(|c| !in_code(c)).unwrap_or(0);
                ((1..=LONGEST_CODE).contains(&length) && rest[1 + length..].starts_with(':')).then_some(length + 2)
            }
            _ => None,
        };
        let length = whole.unwrap_or(c.len_utf8());
        let part = &rest[..length];
        out.push_str(whole.filter(|_| c == ':').and_then(|_| emoji_for(&part[1..length - 1])).unwrap_or(part));
        rest = &rest[length..];
    }
    out
}

impl NookApp {
    pub fn open_emoji(&mut self, target: EmojiFor, window: &mut Window, cx: &mut Context<Self>) {
        if self.emoji_for.as_ref() == Some(&target) {
            return self.close_emoji(window, cx);
        }
        self.emoji_for = Some(target);
        self.picker_for = None;
        self.emoji_search.update(cx, |f, cx| f.clear(cx));
        crate::widgets::input::focus(&self.emoji_search, window, cx);
        cx.notify();
    }

    pub fn close_emoji(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.emoji_for = None;
        crate::widgets::input::focus(&self.composer, window, cx);
        cx.notify();
    }

    pub fn pick_emoji(&mut self, emoji: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self.emoji_for.clone() {
            Some(EmojiFor::Composer) => {
                self.composer.update(cx, |c, cx| c.insert(emoji, cx));
            }
            Some(EmojiFor::React(id)) => self.react(&id, emoji, true, cx),
            None => {}
        }
        self.close_emoji(window, cx);
    }

    pub fn render_emoji_panel(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.emoji_for.as_ref()?;
        let t = theme(cx);
        let query = self.emoji_search.read(cx).text().to_string();
        let searching = !query.trim().is_empty();
        let shown: Vec<&'static str> = if searching {
            find(&query)
        } else {
            GROUPS[self.emoji_group.min(GROUPS.len() - 1)].3.iter().map(|i| i.split_once(' ').map(|p| p.0).unwrap_or(i)).collect()
        };
        let mut tabs = div().flex().gap(px(2.)).px(px(8.));
        for (i, (_, label, tab, _)) in GROUPS.iter().enumerate() {
            let on = !searching && i == self.emoji_group;
            tabs = tabs.child(
                div()
                    .id(SharedString::from(format!("emoji-tab-{i}")))
                    .size(px(34.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .text_size(px(18.))
                    .cursor_pointer()
                    .when(on, |d| d.bg(t.accent_soft))
                    .hover(move |s| s.bg(t.hover()))
                    .tooltip(gpui_tooltip(*label))
                    .child(*tab)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.emoji_group = i;
                        this.emoji_search.update(cx, |f, cx| f.clear(cx));
                        cx.notify();
                    })),
            );
        }
        let mut grid = div().grid().grid_cols(8).gap(px(2.)).p(px(8.));
        for (n, e) in shown.iter().enumerate() {
            let e: &'static str = e;
            grid = grid.child(
                div()
                    .id(SharedString::from(format!("emoji-{n}")))
                    .h(px(38.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .text_size(px(24.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.hover()))
                    .child(e)
                    .on_click(cx.listener(move |this, _, window, cx| this.pick_emoji(e, window, cx))),
            );
        }
        let title = if searching { if shown.is_empty() { "No emoji found".to_string() } else { "Found".to_string() } } else { GROUPS[self.emoji_group.min(GROUPS.len() - 1)].1.to_string() };
        Some(
            div()
                .id("emoji-panel")
                .absolute()
                .bottom(px(96.))
                .right(px(24.))
                .w(px(372.))
                .h(px(420.))
                .flex()
                .flex_col()
                .rounded(px(16.))
                .bg(t.surface_1)
                .border_1()
                .border_color(t.border)
                .shadow_lg()
                .occlude()
                .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_emoji(window, cx)))
                .child(div().p(px(10.)).child(crate::widgets::field_frame(true, cx).child(self.emoji_search.clone())))
                .child(tabs)
                .child(div().px(px(16.)).pt(px(8.)).text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(t.text_muted).child(title))
                .child(div().id("emoji-grid").flex_1().min_h_0().overflow_y_scroll().child(grid))
                .into_any_element(),
        )
    }
}

/// The small label over something while the pointer rests on it.
pub fn gpui_tooltip(label: impl Into<SharedString>) -> impl Fn(&mut Window, &mut gpui::App) -> gpui::AnyView {
    let label = label.into();
    move |_, cx| cx.new(|_| Tip(label.clone())).into()
}

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div().px(px(8.)).py(px(4.)).rounded(px(6.)).bg(t.brand).text_color(t.on_brand).font_family(SANS).text_size(px(12.)).line_height(px(16.)).max_w(px(280.)).child(self.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_find_emoji() {
        assert_eq!(find("joy").first(), Some(&"😃"));
        assert!(find("pizza").contains(&"🍕"));
        assert!(find("zzzznothing").is_empty());
    }

    #[test]
    fn codes_mean_what_they_do_on_the_web() {
        assert_eq!(emoji_for("laugh"), Some("😆"));
        assert_eq!(emoji_for("LAUGH"), Some("😆"));
        assert_eq!(emoji_for("+1"), Some("👍"));
        assert_eq!(emoji_for("100"), Some("💯"));
        assert_eq!(emoji_for("zzzznothing"), None);
    }

    #[test]
    fn codes_that_start_so() {
        let laugh = starting_with("Laugh");
        assert_eq!(laugh[0], (":laugh:".to_string(), "😆"));
        for other in ["😄", "😅", "🤣", "😂"] {
            let (label, _) = laugh.iter().find(|(_, e)| *e == other).expect(other);
            // What it is called here is what it can be written as.
            assert_eq!(emoji_for(label.trim_matches(':')), Some(other), "{label}");
        }
        assert_eq!(starting_with("pizz"), [(":pizza:".to_string(), "🍕")]);
        let many = starting_with("s");
        assert_eq!(many.len(), MOST_CODES);
        assert_eq!(many.iter().map(|(_, e)| e).collect::<HashSet<_>>().len(), MOST_CODES);
        assert!(starting_with("zzzznothing").is_empty());
    }

    #[test]
    fn a_colon_that_starts_a_word() {
        let open = |at, code| Some(Written { at, code, closed: false });
        assert_eq!(being_written(":laugh"), open(0, "laugh"));
        assert_eq!(being_written("né :la"), open(4, "la"));
        assert_eq!(being_written("(:la"), open(1, "la"));
        assert_eq!(being_written("hi :+1:"), Some(Written { at: 3, code: "+1", closed: true }));
        for none in ["", ":", "::", ":D", "10:30", "10:30:", "https://nook", ":la ugh", "laugh", "é", ":lé"] {
            assert_eq!(being_written(none), None, "{none}");
        }
        assert_eq!(being_written(&format!(":{}", "a".repeat(33))), None);
    }

    #[test]
    fn codes_go_out_as_emoji() {
        assert_eq!(with_emoji("ha :laugh: né :+1::fire:"), "ha 😆 né 👍🔥");
        assert_eq!(with_emoji("`:laugh:` and :laugh:"), "`:laugh:` and 😆");
        assert_eq!(with_emoji("at 10:30:15, :nothinghere: :laugh"), "at 10:30:15, :nothinghere: :laugh");
        assert_eq!(with_emoji("one ` :fire:"), "one ` 🔥");
        assert_eq!(with_emoji("/nick :fire:"), "/nick :fire:");
        assert_eq!(with_emoji("// :fire:"), "// 🔥");
        assert_eq!(with_emoji(""), "");
    }
}
