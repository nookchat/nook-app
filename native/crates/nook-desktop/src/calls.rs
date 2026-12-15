//! Calls, as the other apps make them: a call button on a direct message, a card while somebody
//! rings you with the ringtone and a notification when Nook is not in front, and a strip in the
//! conversation while the call rings out or is on.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{div, px, Context, FontWeight, SharedString, Window};
use nook_core::registry;
use nook_core::space::{is_call_channel, Space};

use crate::app::{NookApp, Page};
use crate::theme::theme;
use crate::widgets::{avatar, icon};

/// The ringing this window is doing, for which call.
pub struct Ring {
    pub room: String,
    pub id: String,
    _sound: Option<crate::cues::Ringing>,
}

fn name_of(space: &Space, key: &str) -> String {
    let name = space.chat.lock().log.names().get(key).cloned().unwrap_or_default();
    if name.is_empty() { "Somebody".into() } else { name }
}

fn clock(since: i64) -> String {
    let s = ((chrono::Utc::now().timestamp_millis() - since) / 1000).max(0);
    format!("{}:{:02}", s / 60, s % 60)
}

/// What the call strip or the voice panel says for a call channel.
pub fn call_words(space: &Space, channel: &str) -> Option<String> {
    if !is_call_channel(channel) {
        return None;
    }
    let with = space.call().map(|c| c.with).unwrap_or_default();
    Some(format!("Call with {}", name_of(space, &with)))
}

impl NookApp {
    /// A call rang, was answered, ended or failed somewhere.
    pub fn calls_changed(&mut self, room: &str, cx: &mut Context<Self>) {
        if let Some(space) = registry::get(room) {
            if let Some(why) = space.take_call_end() {
                crate::cues::play(crate::cues::Cue::Hangup);
                self.say(why, cx);
            }
        }
        let ringing = registry::all().into_iter().find_map(|s| s.ringing().map(|r| (s, r)));
        match ringing {
            Some((space, ring)) => {
                if self.ring.as_ref().is_some_and(|r| r.room == space.room.id && r.id == ring.id) {
                    return;
                }
                if !self.window_active {
                    let name = name_of(&space, &ring.from);
                    let place = space.chat.lock().log.space_name();
                    let place = if place.is_empty() { "a space".to_string() } else { place };
                    crate::notify::show(format!("{name} is calling"), format!("In {place}"), Some(crate::notify::Target { room: space.room.id.clone(), channel: format!("@{}", ring.from) }));
                }
                self.ring = Some(Ring { room: space.room.id.clone(), id: ring.id, _sound: crate::cues::ring() });
            }
            None => self.ring = None,
        }
    }

    pub fn start_call(&mut self, space: Arc<Space>, key: String, cx: &mut Context<Self>) {
        if space.call().is_some() {
            return;
        }
        if let Err(err) = space.start_call(&key) {
            self.say(err, cx);
        }
        cx.notify();
    }

    fn answer_call(&mut self, room: String, window: &mut Window, cx: &mut Context<Self>) {
        self.ring = None;
        let Some(space) = registry::get(&room) else { return };
        let Some(ring) = space.ringing() else { return };
        match space.answer() {
            Ok(()) => {
                self.go(Page::Home, window, cx);
                self.open_home_dm(room, ring.from, window, cx);
            }
            Err(err) => self.say(if err.is_empty() { "The call could not start.".to_string() } else { err }, cx),
        }
        cx.notify();
    }

    fn decline_call(&mut self, room: String, cx: &mut Context<Self>) {
        self.ring = None;
        if let Some(space) = registry::get(&room) {
            space.decline();
        }
        cx.notify();
    }

    /// The card at the top while somebody rings you.
    pub fn render_call_card(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let ring = self.ring.as_ref()?;
        let space = registry::get(&ring.room)?;
        let rang = space.ringing()?;
        let t = theme(cx);
        let name = name_of(&space, &rang.from);
        let picture = space.chat.lock().log.avatars().get(&rang.from).cloned().unwrap_or_default();
        let place = space.chat.lock().log.space_name();
        let place = if place.is_empty() { "a space".to_string() } else { place };
        let room = ring.room.clone();
        let room2 = ring.room.clone();
        let round = |id: &'static str, icon_name: &'static str, bg: gpui::Hsla| {
            div()
                .id(id)
                .size(px(44.))
                .flex_none()
                .rounded_full()
                .bg(bg)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.opacity(0.85))
                .child(icon(icon_name, 20., t.surface_0))
        };
        Some(
            div()
                .absolute()
                .top(px(56.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("call-card")
                        .occlude()
                        .w(px(400.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .p(px(14.))
                        .rounded(px(18.))
                        .bg(t.surface_1)
                        .border_1()
                        .border_color(t.border)
                        .shadow_lg()
                        .child(avatar(&rang.from, &name, &picture, 48., cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .line_height(px(19.))
                                .child(div().truncate().font_weight(FontWeight::BOLD).text_size(px(16.)).child(name))
                                .child(div().truncate().text_size(px(13.)).text_color(t.text_muted).child(format!("Calling you, in {place}"))),
                        )
                        .child(round("call-decline", "phone-off", t.danger).on_click(cx.listener(move |this, _, _, cx| this.decline_call(room.clone(), cx))))
                        .child(round("call-answer", "phone", t.good()).on_click(cx.listener(move |this, _, window, cx| this.answer_call(room2.clone(), window, cx)))),
                )
                .into_any_element(),
        )
    }

    /// Under a direct message's heading, while a call with them rings out or is on.
    pub fn render_call_strip(&mut self, space: &Arc<Space>, key: &str, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let call = space.call().filter(|c| c.with == key)?;
        let t = theme(cx);
        let name = name_of(space, key);
        let words = if call.live { format!("In a call with {name} · {}", clock(call.since)) } else { format!("Calling {name}…") };
        let muted = nook_media::voice::voice_of(&space.room.id).is_some_and(|v| v.muted());
        let end = space.clone();
        Some(
            div()
                .mx(px(16.))
                .mb(px(6.))
                .px(px(12.))
                .py(px(6.))
                .rounded(px(12.))
                .bg(if call.live { t.good().opacity(0.12) } else { t.surface_1 })
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().size(px(8.)).rounded_full().bg(if call.live { t.good() } else { t.warn() }))
                .child(div().flex_1().min_w_0().truncate().text_size(px(14.)).child(SharedString::from(words)))
                .child(
                    div()
                        .id("call-mute")
                        .size(px(32.))
                        .rounded(px(8.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(muted, |d| d.bg(t.danger.opacity(0.16)))
                        .hover(move |s| s.bg(t.hover()))
                        .tooltip(crate::emoji::gpui_tooltip(if muted { "Unmute" } else { "Mute" }))
                        .child(icon(if muted { "mic-off" } else { "mic" }, 16., if muted { t.danger } else { t.text_secondary }))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_mute(cx))),
                )
                .child(
                    div()
                        .id("call-hang-up")
                        .size(px(32.))
                        .rounded_full()
                        .bg(t.danger)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.85))
                        .tooltip(crate::emoji::gpui_tooltip("Hang up"))
                        .child(icon("phone-off", 16., t.surface_0))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            end.end_call("");
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }
}
