//! The emoji picker: a search, a tab for each group, and the grid. It puts an emoji in the
//! message box, or reacts with it to a message.

use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, SharedString, Window};

use crate::app::NookApp;
use crate::emoji_data::GROUPS;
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
    use super::find;

    #[test]
    fn words_find_emoji() {
        assert_eq!(find("joy").first(), Some(&"😃"));
        assert!(find("pizza").contains(&"🍕"));
        assert!(find("zzzznothing").is_empty());
    }
}
