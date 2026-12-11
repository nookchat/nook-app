//! Your status, as the other apps keep it: online, idle, do not disturb or invisible, and a few
//! words of your own. It is a synced preference, so it follows you to every device, and it goes
//! out with each announce in every space.

use gpui::{anchored, deferred, div, prelude::*, px, AnyElement, Context, FontWeight, Point, Pixels, SharedString, Window};
use nook_core::store::store;
use serde_json::{json, Map, Value};

use crate::app::{Dialog, NookApp};
use crate::theme::theme;
use crate::widgets::{icon, presence_dot};

pub const STATUS_KEY: &str = "nook.status.v1";
pub const MOST_TEXT: usize = 80;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct MyStatus {
    /// online, idle, dnd or invisible.
    pub mode: String,
    pub text: String,
}

pub const MODES: [(&str, &str, &str); 4] = [
    ("online", "Online", ""),
    ("idle", "Idle", ""),
    ("dnd", "Do not disturb", "No notifications, and no sounds for messages"),
    ("invisible", "Invisible", "You show as offline, and you can still use Nook"),
];

fn clean_mode(raw: Option<&str>) -> String {
    match raw {
        Some(m @ ("idle" | "dnd" | "invisible")) => m.to_string(),
        _ => "online".to_string(),
    }
}

pub fn clean_text(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MOST_TEXT).collect()
}

pub fn mine() -> MyStatus {
    let saved = store().get_json(STATUS_KEY).unwrap_or(Value::Null);
    MyStatus { mode: clean_mode(saved.get("mode").and_then(Value::as_str)), text: clean_text(saved.get("text").and_then(Value::as_str).unwrap_or("")) }
}

pub fn save(mode: Option<&str>, text: Option<&str>) {
    let now = mine();
    let next = MyStatus { mode: clean_mode(Some(mode.unwrap_or(&now.mode))), text: clean_text(text.unwrap_or(&now.text)) };
    if next.mode == "online" && next.text.is_empty() {
        store().remove(STATUS_KEY);
    } else {
        store().set_json(STATUS_KEY, &json!({ "mode": next.mode, "text": next.text }));
    }
    tell_all();
}

/// What each announce carries about this person's status, as the web app sends it.
pub fn extras(status: &MyStatus) -> Map<String, Value> {
    let mut out = Map::new();
    if status.mode != "online" {
        out.insert("status".into(), json!(status.mode));
    }
    if !status.text.is_empty() {
        out.insert("statusText".into(), json!(status.text));
    }
    out
}

/// Every space hears this device's status; a space only announces again when it changed.
pub fn tell_all() {
    let fields = extras(&mine());
    for space in nook_core::registry::all() {
        space.set_extras(fields.clone());
    }
}

/// The dot a status shows.
pub fn look(mode: &str) -> &'static str {
    match mode {
        "dnd" => "bad",
        "invisible" => "idle",
        "idle" => "warn",
        _ => "good",
    }
}

impl NookApp {
    pub fn toggle_status_menu(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.status_menu = if self.status_menu.is_some() { None } else { Some(at) };
        cx.notify();
    }

    pub fn render_status_menu(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self.status_menu?;
        let t = theme(cx);
        let now = mine();
        let row = |id: SharedString| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(10.))
                .min_h(px(36.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(8.))
                .cursor_pointer()
                .text_size(px(14.))
                .hover(move |s| s.bg(t.hover()))
        };
        let mut menu = div()
            .id("status-menu")
            .w(px(300.))
            .p(px(6.))
            .rounded(px(14.))
            .bg(t.surface_1)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(1.))
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.status_menu = None;
                cx.notify();
            }))
            .child(div().px(px(10.)).pt(px(6.)).pb(px(4.)).text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(t.text_muted).child("Your status"));
        for (mode, label, about) in MODES {
            let current = now.mode == mode;
            menu = menu.child(
                row(SharedString::from(format!("status-{mode}")))
                    .child(div().w(px(16.)).flex().justify_center().child(presence_dot(look(mode), 10., t.surface_1, cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().font_weight(if current { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }).child(label))
                            .when(!about.is_empty(), |d| d.child(div().text_size(px(12.)).text_color(t.text_muted).child(about))),
                    )
                    .when(current, |d| d.child(icon("check", 15., t.accent)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        save(Some(mode), None);
                        this.status_menu = None;
                        cx.notify();
                    })),
            );
        }
        menu = menu.child(div().my(px(4.)).h(px(1.)).bg(t.border)).child(
            row("status-words".into())
                .child(icon("edit", 15., t.text_secondary))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(if now.text.is_empty() { "Say what you are up to" } else { "Change your status words" })
                        .when(!now.text.is_empty(), |d| d.child(div().truncate().text_size(px(12.)).text_color(t.text_muted).child(now.text.clone()))),
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.status_menu = None;
                    this.open_dialog(Dialog::StatusWords, window, cx);
                })),
        );
        if !now.text.is_empty() {
            menu = menu.child(row("status-clear".into()).child(icon("close", 15., t.text_secondary)).child("Clear your status words").on_click(cx.listener(|this, _, _, cx| {
                save(None, Some(""));
                this.status_menu = None;
                cx.notify();
            })));
        }
        Some(deferred(anchored().position(at).anchor(gpui::Anchor::BottomLeft).snap_to_window_with_margin(px(12.)).child(menu)).with_priority(2).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_differs_from_online_goes_out() {
        assert!(extras(&MyStatus { mode: "online".into(), text: String::new() }).is_empty());
        let e = extras(&MyStatus { mode: "dnd".into(), text: "lunch".into() });
        assert_eq!(e.get("status").and_then(Value::as_str), Some("dnd"));
        assert_eq!(e.get("statusText").and_then(Value::as_str), Some("lunch"));
        assert_eq!(clean_mode(Some("weird")), "online");
        assert_eq!(clean_text("  out   for\nlunch "), "out for lunch");
    }
}
