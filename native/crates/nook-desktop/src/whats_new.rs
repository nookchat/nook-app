//! After an update, What's new shows what came with it, once, over the app, as the web app does,
//! from the same list: src/changelog.ts, read in when the app is built. Somebody new, who signed
//! up just now, has nothing new to see: everything is new.

use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, Window};
use nook_core::store::store;
use once_cell::sync::Lazy;

use crate::app::NookApp;
use crate::theme::{theme, DISPLAY};
use crate::widgets::{button, icon_button, Kind};

/// The newest entry this device has shown, so each one shows once.
const SEEN_KEY: &str = "nook.changelog-seen.v1";
/// At most this many entries at once, after a long time away: the rest are in Settings, About.
const MOST_AT_ONCE: usize = 3;
/// A moment after the start, so it comes over the app and not over its loading.
const SETTLE_MS: u64 = 1500;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub items: Vec<String>,
}

/// What shows: some entries, what they are, and whether there are more.
pub struct WhatsNew {
    entries: Vec<Entry>,
    about: &'static str,
    more: bool,
}

pub static CHANGELOG: Lazy<Vec<Entry>> = Lazy::new(|| parse(include_str!("../../../../src/changelog.ts")));

/// The strings of a list of TypeScript objects, as changelog.ts writes them: each value in single
/// quotes, with \' and \\ inside.
fn parse(source: &str) -> Vec<Entry> {
    let Some(start) = source.find("export const CHANGELOG") else { return Vec::new() };
    let text = &source[start..];
    let mut out: Vec<Entry> = Vec::new();
    let mut field = String::new();
    let mut chars = text.char_indices().peekable();
    let mut word = String::new();
    while let Some((_, c)) = chars.next() {
        match c {
            '\'' => {
                let mut value = String::new();
                while let Some((_, c)) = chars.next() {
                    match c {
                        '\\' => match chars.next().map(|(_, c)| c) {
                            Some('n') => value.push('\n'),
                            Some(c) => value.push(c),
                            None => break,
                        },
                        '\'' => break,
                        c => value.push(c),
                    }
                }
                match field.as_str() {
                    "id" => out.push(Entry { id: value, title: String::new(), items: Vec::new() }),
                    "title" => {
                        if let Some(e) = out.last_mut() {
                            e.title = value;
                        }
                    }
                    "items" => {
                        if let Some(e) = out.last_mut() {
                            e.items.push(value);
                        }
                    }
                    _ => {}
                }
            }
            ':' => field = std::mem::take(&mut word),
            c if c.is_alphanumeric() || c == '_' => word.push(c),
            _ => word.clear(),
        }
    }
    out.retain(|e| !e.title.is_empty() && !e.items.is_empty());
    out
}

pub fn mark_seen() {
    if let Some(first) = CHANGELOG.first() {
        store().set(SEEN_KEY, &first.id);
    }
}

/// The entries since this device last showed one. Somebody from before there was a changelog
/// sees the newest.
fn unseen() -> Vec<Entry> {
    match store().get(SEEN_KEY) {
        None => CHANGELOG.iter().take(1).cloned().collect(),
        Some(last) => CHANGELOG.iter().filter(|e| e.id.as_str() > last.as_str()).cloned().collect(),
    }
}

/// "11 December", from an id such as 2026-12-11-2.
fn day_of(id: &str) -> String {
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let mut parts = id.split('-').skip(1);
    let month: usize = parts.next().and_then(|m| m.parse().ok()).unwrap_or(0);
    let day: u32 = parts.next().and_then(|d| d.parse().ok()).unwrap_or(0);
    match MONTHS.get(month.wrapping_sub(1)) {
        Some(name) if day > 0 => format!("{day} {name}"),
        _ => String::new(),
    }
}

/// The newest few, the newest first.
pub fn newest(n: usize) -> Vec<Entry> {
    CHANGELOG.iter().take(n).cloned().collect()
}

/// What came with each update, one under the other.
pub fn entries(entries: &[Entry], cx: &gpui::App) -> gpui::Div {
    let t = theme(cx);
    let mut list = div().flex().flex_col().gap(px(18.));
    for entry in entries {
        let mut items = div().flex().flex_col().gap(px(6.));
        for item in &entry.items {
            items = items.child(
                div()
                    .flex()
                    .gap(px(8.))
                    .text_size(px(14.))
                    .text_color(t.text_secondary)
                    .child(div().flex_none().mt(px(9.)).size(px(5.)).rounded_full().bg(t.accent))
                    .child(div().flex_1().min_w_0().child(item.clone())),
            );
        }
        list = list.child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_muted).child(day_of(&entry.id)))
                .child(div().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(17.)).child(entry.title.clone()))
                .child(items),
        );
    }
    list
}

impl NookApp {
    /// After the start, once the app has settled: what came with the update, if anything did.
    pub fn whats_new_after_start(&mut self, cx: &mut Context<Self>) {
        let entries = unseen();
        if entries.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(SETTLE_MS)).await;
            let _ = this.update(cx, |this, cx| {
                mark_seen();
                let more = entries.len() > MOST_AT_ONCE;
                this.whats_new = Some(WhatsNew { entries: entries.into_iter().take(MOST_AT_ONCE).collect(), about: "Since you were last here", more });
                cx.notify();
            });
        })
        .detach();
    }

    /// Every entry there is, from Settings, About.
    pub fn show_all_changes(&mut self, cx: &mut Context<Self>) {
        mark_seen();
        self.whats_new = Some(WhatsNew { entries: CHANGELOG.clone(), about: "Every update, the newest first", more: false });
        cx.notify();
    }

    pub fn close_whats_new(&mut self, cx: &mut Context<Self>) {
        self.whats_new = None;
        cx.notify();
    }

    pub fn render_whats_new(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        // Not over another window of the app.
        if self.dialog.is_some() || self.viewer.is_some() || !self.welcomed || self.came_over {
            return None;
        }
        let w = self.whats_new.as_ref()?;
        let t = theme(cx);
        let list = entries(&w.entries, cx).id("whats-new-list").max_h(px(440.)).overflow_y_scroll();
        let card = div()
            .id("whats-new")
            .w(px(520.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .p(px(24.))
            .rounded(px(20.))
            .bg(t.surface_1)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(crate::widgets::ghost(36., cx))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(div().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(20.)).child("What’s new in Nook"))
                            .child(div().text_size(px(12.)).text_color(t.text_muted).child(w.about)),
                    )
                    .child(icon_button("whats-new-x", "close", 18., cx).on_click(cx.listener(|this, _, _, cx| this.close_whats_new(cx)))),
            )
            .child(list)
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().text_size(px(12.)).text_color(t.text_muted).child(if w.more { "More in Settings, About." } else { "" }))
                    .child(button("whats-new-ok", "Got it", Kind::Primary, cx).on_click(cx.listener(|this, _, _, cx| this.close_whats_new(cx)))),
            );
        Some(
            div()
                .id("whats-new-scrim")
                .absolute()
                .inset_0()
                .occlude()
                .bg(t.scrim)
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(|this, _, _, cx| this.close_whats_new(cx)))
                .child(card)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_changelog_reads_as_the_web_app_has_it() {
        assert!(CHANGELOG.len() > 20, "{}", CHANGELOG.len());
        let newest = &CHANGELOG[0];
        assert!(newest.id.starts_with("20"), "{}", newest.id);
        assert!(!newest.title.is_empty() && !newest.items.is_empty());
        // Newest first.
        assert!(CHANGELOG.windows(2).all(|w| w[0].id >= w[1].id));
    }

    #[test]
    fn quotes_inside_are_kept() {
        let src = "export const CHANGELOG = [\n  {\n    id: '2026-01-02',\n    title: 'It\\'s here',\n    items: ['a \\\\ b', 'two'],\n  },\n]";
        let got = parse(src);
        assert_eq!(got, vec![Entry { id: "2026-01-02".into(), title: "It's here".into(), items: vec!["a \\ b".into(), "two".into()] }]);
    }

    #[test]
    fn days_read_plainly() {
        assert_eq!(day_of("2026-12-11-4"), "11 December");
        assert_eq!(day_of("2026-01-02"), "2 January");
        assert_eq!(day_of("nonsense"), "");
    }
}
