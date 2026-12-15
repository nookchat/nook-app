//! The small pieces every screen is built from: icons, faces, buttons, fields.

mod history;
pub mod input;

use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine;
use gpui::{div, img, prelude::*, px, svg, AnyElement, App, ClickEvent, ElementId, FontWeight, Hsla, Image, ImageFormat, Pixels, SharedString, Stateful, Div, Window};
use once_cell::sync::Lazy;
use parking_lot::Mutex;

use crate::theme::{theme, Theme, DISPLAY};

/// One of the app's icons, drawn in the colour given.
pub fn icon(name: &str, size: f32, colour: Hsla) -> impl IntoElement {
    svg().path(SharedString::from(format!("icons/{name}.svg"))).size(px(size)).flex_none().text_color(colour)
}

static PICTURES: Lazy<Mutex<HashMap<u64, Option<Arc<Image>>>>> = Lazy::new(|| Mutex::new(HashMap::new()));

/// A picture from a `data:` address, as profiles and spaces carry them. Decoded once.
pub fn picture(data_url: &str) -> Option<Arc<Image>> {
    if data_url.is_empty() {
        return None;
    }
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        data_url.hash(&mut h);
        h.finish()
    };
    if let Some(found) = PICTURES.lock().get(&key) {
        return found.clone();
    }
    let decoded = (|| {
        let rest = data_url.strip_prefix("data:")?;
        let (head, body) = rest.split_once(',')?;
        let format = match head.split(';').next()? {
            "image/png" => ImageFormat::Png,
            "image/jpeg" | "image/jpg" => ImageFormat::Jpeg,
            "image/webp" => ImageFormat::Webp,
            "image/gif" => ImageFormat::Gif,
            "image/svg+xml" => ImageFormat::Svg,
            "image/bmp" => ImageFormat::Bmp,
            _ => return None,
        };
        let bytes = if head.ends_with(";base64") { base64::engine::general_purpose::STANDARD.decode(body.trim()).ok()? } else { body.as_bytes().to_vec() };
        Some(Arc::new(Image::from_bytes(format, bytes)))
    })();
    PICTURES.lock().insert(key, decoded.clone());
    decoded
}

/// Up to two letters for a face with no picture.
pub fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().filter(|w| w.chars().next().is_some_and(|c| c.is_alphanumeric())).collect();
    let mut out: String = match words.len() {
        0 => name.chars().find(|c| !c.is_whitespace()).map(|c| c.to_string()).unwrap_or_else(|| "?".into()),
        1 => words[0].chars().take(1).collect(),
        _ => words[0].chars().take(1).chain(words[words.len() - 1].chars().take(1)).collect(),
    };
    out = out.to_uppercase();
    out
}

/// A person's face: their picture, or their initials on their own hue.
pub fn avatar(key: &str, name: &str, picture_url: &str, size: f32, cx: &App) -> AnyElement {
    face(key, name, picture_url, size, size / 2.0, cx)
}

/// A space's face: rounder corners than a square, less than a circle.
pub fn space_face(room: &str, name: &str, picture_url: &str, size: f32, cx: &App) -> AnyElement {
    face(room, name, picture_url, size, size * 0.3, cx)
}

fn face(key: &str, name: &str, picture_url: &str, size: f32, radius: f32, cx: &App) -> AnyElement {
    let t = theme(cx);
    if let Some(image) = picture(picture_url) {
        return img(image).size(px(size)).flex_none().rounded(px(radius)).into_any_element();
    }
    div()
        .size(px(size))
        .flex_none()
        .rounded(px(radius))
        .bg(t.face_fill(key))
        .text_color(t.face_text(key))
        .flex()
        .items_center()
        .justify_center()
        .font_family(DISPLAY)
        .font_weight(FontWeight::BOLD)
        .text_size(px((size * 0.4).max(9.0)))
        .child(initials(name))
        .into_any_element()
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// The one main thing on a screen: the brand ink.
    Primary,
    /// Accent: the thing to do next.
    Accent,
    Secondary,
    Ghost,
    Danger,
}

/// A button with words, and an icon before them if given.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, kind: Kind, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    let (bg, fg, border) = colours(kind, &t);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(36.))
        .px(px(14.))
        .rounded(px(10.))
        .bg(bg)
        .text_color(fg)
        .border_1()
        .border_color(border)
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(move |s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .child(label.into())
}

fn colours(kind: Kind, t: &Theme) -> (Hsla, Hsla, Hsla) {
    let clear = gpui::transparent_black();
    match kind {
        Kind::Primary => (t.brand, t.on_brand, clear),
        Kind::Accent => (t.accent, t.on_accent, clear),
        Kind::Secondary => (t.surface_1, t.text_primary, t.border),
        Kind::Ghost => (clear, t.text_secondary, clear),
        Kind::Danger => (t.danger, t.on_brand, clear),
    }
}

/// How much of something is done, as a bar: as wide as it is given.
pub fn progress(part: f32, fill: Hsla, behind: Hsla) -> Div {
    div().h(px(4.)).rounded(px(2.)).overflow_hidden().bg(behind).child(div().h_full().rounded(px(2.)).bg(fill).w(gpui::relative(part.clamp(0., 1.))))
}

/// The way back down to the newest message, in the middle at the foot of the messages. Its parent
/// must be `relative`.
pub fn skip_to_present(id: &'static str, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    div()
        .id(id)
        .absolute()
        .bottom(px(12.))
        .left_1_2()
        .ml(px(-SKIP_WIDTH / 2.))
        .w(px(SKIP_WIDTH))
        .h(px(36.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded_full()
        .bg(t.brand)
        .text_color(t.on_brand)
        .text_size(px(13.5))
        .font_weight(FontWeight::SEMIBOLD)
        .shadow_lg()
        .occlude()
        .cursor_pointer()
        .hover(|s| s.opacity(0.92))
        .child(icon("arrow-down", 15., t.on_brand))
        .child("Skip to present")
}

const SKIP_WIDTH: f32 = 158.;

/// A square button holding one icon.
pub fn icon_button(id: impl Into<ElementId>, name: &str, size: f32, cx: &App) -> Stateful<Div> {
    let t = theme(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size + 14.))
        .rounded(px(8.))
        .text_color(t.text_secondary)
        .cursor_pointer()
        .hover(move |s| s.bg(t.hover()).text_color(t.text_primary))
        .child(icon(name, size, t.text_secondary))
}

/// A field's frame: the border that lights when the field inside has the keys.
pub fn field_frame(focused: bool, cx: &App) -> Div {
    let t = theme(cx);
    div()
        .flex()
        .items_center()
        .w_full()
        .min_h(px(40.))
        .px(px(12.))
        .py(px(9.))
        .rounded(px(10.))
        .bg(t.surface_1)
        .border_1()
        .border_color(if focused { t.focus_ring } else { t.border })
        .text_size(px(15.))
        .line_height(px(22.))
}

/// A label above a field.
pub fn label(text: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    let t = theme(cx);
    div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_secondary).child(text.into())
}

/// A small count on a dark pill: unread messages, or mentions in accent.
pub fn badge(count: usize, loud: bool, cx: &App) -> impl IntoElement {
    let t = theme(cx);
    let text = if count > 99 { "99+".to_string() } else { count.to_string() };
    div()
        .flex_none()
        .min_w(px(18.))
        .h(px(18.))
        .px(px(5.))
        .rounded(px(9.))
        .bg(if loud { t.danger } else { t.text_secondary })
        .text_color(t.on_brand)
        .text_size(px(11.))
        .font_weight(FontWeight::BOLD)
        .flex()
        .items_center()
        .justify_center()
        .child(text)
}

pub fn divider(cx: &App) -> impl IntoElement {
    div().h(px(1.)).w_full().flex_none().bg(theme(cx).border)
}

/// Seconds, minutes, hours or days ago, short.
pub fn ago(ms: f64) -> String {
    let now = chrono::Utc::now().timestamp_millis() as f64;
    let s = ((now - ms) / 1000.0).max(0.0);
    if s < 60.0 {
        "now".into()
    } else if s < 3600.0 {
        format!("{}m", (s / 60.0) as i64)
    } else if s < 86400.0 {
        format!("{}h", (s / 3600.0) as i64)
    } else {
        format!("{}d", (s / 86400.0) as i64)
    }
}

/// The time of day a message was sent, in local time.
pub fn clock(ms: f64) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_millis_opt(ms as i64) {
        chrono::LocalResult::Single(t) => t.format("%H:%M").to_string(),
        _ => String::new(),
    }
}

/// The day a message was sent: Today, Yesterday, or the date.
pub fn day(ms: f64) -> String {
    use chrono::TimeZone;
    let Some(t) = chrono::Local.timestamp_millis_opt(ms as i64).single() else { return String::new() };
    let today = chrono::Local::now().date_naive();
    let d = t.date_naive();
    if d == today {
        "Today".into()
    } else if Some(d) == today.pred_opt() {
        "Yesterday".into()
    } else {
        t.format("%A %-d %B %Y").to_string()
    }
}

pub type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

pub fn px_f(p: Pixels) -> f32 {
    p.as_f32()
}

/// The Nook ghost: its body in the brand ink, the eyes and the ember cheeks on it.
pub fn ghost(size: f32, cx: &App) -> impl IntoElement {
    let t = theme(cx);
    let layer = |name: &str, colour: Hsla| svg().path(SharedString::from(format!("icons/{name}.svg"))).absolute().top_0().left_0().size(px(size)).text_color(colour);
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .child(layer("ghost-body", t.brand))
        .child(layer("ghost-eyes", t.on_brand))
        .when(size >= 20.0, |d| d.child(layer("ghost-cheeks", t.accent)))
}

/// A face whose corners come in from a circle to a rounded square on hover or when current,
/// as the bar of spaces draws them.
pub fn bar_face(key: &str, name: &str, picture_url: &str, size: f32, current: bool, group: SharedString, cx: &App) -> AnyElement {
    let t = theme(cx);
    let radius = if current { 16.0 } else { size / 2.0 };
    if let Some(image) = picture(picture_url) {
        return img(image).size(px(size)).flex_none().rounded(px(radius)).group_hover(group, |s| s.rounded(px(16.))).into_any_element();
    }
    div()
        .size(px(size))
        .flex_none()
        .rounded(px(radius))
        .group_hover(group, |s| s.rounded(px(16.)))
        .bg(t.face_fill(key))
        .text_color(t.face_text(key))
        .flex()
        .items_center()
        .justify_center()
        .font_family(DISPLAY)
        .font_weight(FontWeight::BOLD)
        .text_size(px(size * 0.4))
        .child(initials(name))
        .into_any_element()
}

/// A small rounded count or word: the people in a voice channel, a mention.
pub fn pill(text: impl Into<SharedString>, loud: bool, cx: &App) -> impl IntoElement {
    let t = theme(cx);
    div()
        .flex_none()
        .px(px(7.))
        .py(px(1.))
        .rounded(px(6.))
        .bg(if loud { t.danger } else { t.surface_2 })
        .text_color(if loud { t.surface_0 } else { t.text_secondary })
        .text_size(px(11.))
        .line_height(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

/// The dot on a face: online, idle, busy, or a ring for invisible.
pub fn presence_dot(look: &str, size: f32, ring: Hsla, cx: &App) -> impl IntoElement {
    let t = theme(cx);
    let d = div().size(px(size + 6.)).rounded(px((size + 6.) / 2.)).bg(ring).flex().items_center().justify_center();
    let inner = div().size(px(size)).rounded(px(size / 2.));
    d.child(match look {
        "bad" => inner.bg(t.danger),
        "warn" => inner.bg(t.warn()),
        "idle" => inner.border_2().border_color(t.text_muted),
        _ => inner.bg(t.good()),
    })
}
