//! Voice messages in the composer and in the chat, as the web app has them: the mic button
//! records, with the time and the level; Stop ends it, to play back and then send or throw away.
//! A voice message in the chat is a card with play, how far in, and its length.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{div, px, relative, Context, SharedString};
use nook_core::clean::Attachment;
use nook_media::voice_note::{self, Recording};

use crate::app::NookApp;
use crate::theme::theme;
use crate::widgets::icon;

pub enum VoiceNote {
    Recording(Arc<Recording>),
    /// Recorded: mono at 48kHz, to hear and then send.
    Review(Arc<Vec<f32>>),
}

/// The id the one in the composer plays under.
const REVIEW_ID: &str = "composer";

#[derive(Default)]
pub struct VoiceNotes {
    pub now: Option<VoiceNote>,
    /// Where a paused voice message stopped, by file id.
    paused: HashMap<String, f32>,
    /// Voice messages being fetched.
    loading: std::collections::HashSet<String>,
    tick: Option<gpui::Task<()>>,
}

pub fn clock(seconds: f32) -> String {
    let s = seconds.max(0.0) as u32;
    format!("{}:{:02}", s / 60, s % 60)
}

impl NookApp {
    /// While something records or plays, the window is drawn often enough for the time and level.
    fn keep_ticking(&mut self, cx: &mut Context<Self>) {
        if self.voice_notes.tick.is_some() {
            return;
        }
        self.voice_notes.tick = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(80)).await;
            let going = this
                .update(cx, |this, cx| {
                    if let Some(VoiceNote::Recording(r)) = &this.voice_notes.now {
                        if r.full() {
                            this.stop_voice_note(cx);
                        }
                    }
                    let busy = matches!(this.voice_notes.now, Some(VoiceNote::Recording(_))) || voice_note::playing().is_some();
                    if !busy {
                        this.voice_notes.tick = None;
                    }
                    cx.notify();
                    busy
                })
                .unwrap_or(false);
            if !going {
                break;
            }
        }));
    }

    pub fn start_voice_note(&mut self, cx: &mut Context<Self>) {
        if self.voice_notes.now.is_some() {
            return;
        }
        let opening = cx.background_executor().spawn(async move { voice_note::record() });
        cx.spawn(async move |this, cx| {
            let made = opening.await;
            let _ = this.update(cx, |this, cx| match made {
                Ok(r) => {
                    this.voice_notes.now = Some(VoiceNote::Recording(Arc::new(r)));
                    this.keep_ticking(cx);
                    cx.notify();
                }
                Err(err) => this.say(err, cx),
            });
        })
        .detach();
    }

    pub fn stop_voice_note(&mut self, cx: &mut Context<Self>) {
        let Some(VoiceNote::Recording(r)) = &self.voice_notes.now else { return };
        let r = r.clone();
        match r.finish() {
            Some(samples) => self.voice_notes.now = Some(VoiceNote::Review(Arc::new(samples))),
            None => {
                self.voice_notes.now = None;
                self.say("That was too short. Hold on a little longer.", cx);
            }
        }
        cx.notify();
    }

    pub fn drop_voice_note(&mut self, cx: &mut Context<Self>) {
        if let Some(VoiceNote::Recording(r)) = self.voice_notes.now.take() {
            r.cancel();
        }
        if voice_note::playing().is_some_and(|(id, _)| id == REVIEW_ID) {
            voice_note::pause();
        }
        cx.notify();
    }

    fn send_voice_note(&mut self, cx: &mut Context<Self>) {
        let Some(VoiceNote::Review(samples)) = self.voice_notes.now.take() else { return };
        if voice_note::playing().is_some_and(|(id, _)| id == REVIEW_ID) {
            voice_note::pause();
        }
        let Some(space) = self.space() else { return };
        let channel = self.channel_in(&space);
        if !channel.starts_with('@') {
            let may = {
                let chat = space.chat.lock();
                chat.log.may_talk(&chat.me, &channel)
            };
            if !may {
                self.say("You can't write in this channel.", cx);
                return;
            }
        }
        let reply = self.reply.take().map(|m| m.id.clone());
        self.uploading += 1;
        cx.notify();
        let (server, room, write) = (space.server.clone(), space.room.id.clone(), space.room.write.clone());
        let work = nook_core::rt::spawn(async move {
            let file = voice_note::encode(&samples).ok_or("The voice message could not be made.")?;
            let mut sent = nook_core::files::send_file(&server, &room, &write, voice_note::NAME, voice_note::MIME, file, None).await?;
            sent.dur = Some(voice_note::seconds_of(&samples));
            Ok::<_, String>(sent)
        });
        let awake = crate::keep_awake::hold();
        cx.spawn(async move |this, cx| {
            let done = work.await.map_err(|e| e.to_string()).and_then(|r| r);
            drop(awake);
            let _ = this.update(cx, |this, cx| {
                this.uploading -= 1;
                match done {
                    Ok(file) => {
                        let files = [file];
                        if let Some(to) = channel.strip_prefix('@') {
                            if space.write(|c| c.say_direct(to, "", &files)).is_none() {
                                this.say("They can't get direct messages here yet.", cx);
                            }
                        } else {
                            space.write(|c| c.say("", &channel, reply.as_deref(), false, false, &files));
                        }
                    }
                    Err(err) => this.say(format!("The voice message did not send: {err}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_review_play(&mut self, cx: &mut Context<Self>) {
        let Some(VoiceNote::Review(samples)) = &self.voice_notes.now else { return };
        let samples = samples.clone();
        self.toggle_play(REVIEW_ID.to_string(), samples, cx);
    }

    fn toggle_play(&mut self, id: String, samples: Arc<Vec<f32>>, cx: &mut Context<Self>) {
        if let Some((now, at)) = voice_note::playing() {
            voice_note::pause();
            if now == id {
                self.voice_notes.paused.insert(id, at);
                cx.notify();
                return;
            }
        }
        let from = self.voice_notes.paused.remove(&id).unwrap_or(0.0);
        voice_note::play(&id, &samples, from);
        self.keep_ticking(cx);
        cx.notify();
    }

    /// Play or pause a voice message in the chat, fetching it the first time.
    fn play_voice_message(&mut self, server: String, room: String, f: Attachment, cx: &mut Context<Self>) {
        if let Some(samples) = voice_note::decoded(&f.id) {
            self.toggle_play(f.id.clone(), samples, cx);
            return;
        }
        if !self.voice_notes.loading.insert(f.id.clone()) {
            return;
        }
        cx.notify();
        let id = f.id.clone();
        let work = nook_core::rt::spawn(async move {
            let bytes = nook_core::files::open_file(&server, &room, &f.id, &f.key, f.size, f.chunk).await?;
            voice_note::decode(&f.id, &bytes).ok_or_else(|| "That voice message could not be played.".to_string())
        });
        cx.spawn(async move |this, cx| {
            let got = work.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                this.voice_notes.loading.remove(&id);
                match got {
                    Ok(samples) => this.toggle_play(id, samples, cx),
                    Err(err) => this.say(err, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The row in place of the composer's while a voice message is made.
    pub fn render_voice_bar(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let now = self.voice_notes.now.as_ref()?;
        let t = theme(cx);
        let round = |id: &'static str, name: &'static str, label: &'static str, bg: gpui::Hsla, fg: gpui::Hsla| {
            div().id(id).flex_none().size(px(44.)).rounded(px(22.)).bg(bg).flex().items_center().justify_center().cursor_pointer().hover(|s| s.opacity(0.85)).tooltip(crate::emoji::gpui_tooltip(label)).child(icon(name, 18., fg))
        };
        let track = |part: f32| {
            div()
                .flex_1()
                .h(px(6.))
                .rounded(px(3.))
                .bg(t.surface_2)
                .child(div().h_full().rounded(px(3.)).bg(t.accent).w(relative(part.clamp(0.0, 1.0))))
        };
        let row = div().flex().items_center().gap(px(10.)).min_h(px(56.)).px(px(6.)).py(px(4.)).child(
            div()
                .id("voice-bin")
                .flex_none()
                .size(px(44.))
                .rounded(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(t.surface_2))
                .tooltip(crate::emoji::gpui_tooltip("Throw it away"))
                .child(icon("trash", 19., t.text_muted))
                .on_click(cx.listener(|this, _, _, cx| this.drop_voice_note(cx))),
        );
        let row = match now {
            VoiceNote::Recording(r) => row
                .child(div().flex_none().size(px(10.)).rounded_full().bg(t.danger))
                .child(div().flex_none().w(px(44.)).text_size(px(14.)).child(clock(r.seconds())))
                .child(track(r.level().max(0.04)))
                .child(round("voice-stop", "stop", "Stop recording", t.danger, t.surface_0).on_click(cx.listener(|this, _, _, cx| this.stop_voice_note(cx)))),
            VoiceNote::Review(samples) => {
                let total = samples.len() as f32 / nook_media::audio::RATE as f32;
                let playing = voice_note::playing().filter(|(id, _)| id == REVIEW_ID).map(|(_, at)| at);
                let at = playing.or_else(|| self.voice_notes.paused.get(REVIEW_ID).copied()).unwrap_or(0.0);
                row.child(round("voice-play", if playing.is_some() { "pause" } else { "play" }, if playing.is_some() { "Pause" } else { "Play" }, t.surface_2, t.text_primary).on_click(cx.listener(|this, _, _, cx| this.toggle_review_play(cx))))
                    .child(track(at / total.max(0.1)))
                    .child(div().flex_none().w(px(44.)).text_size(px(14.)).child(clock(if playing.is_some() || at > 0.0 { at } else { total })))
                    .child(round("voice-send", "send", "Send the voice message", t.accent, t.on_accent).on_click(cx.listener(|this, _, _, cx| this.send_voice_note(cx))))
            }
        };
        Some(row.into_any_element())
    }

    /// A voice message in the chat.
    pub fn render_voice_card(&mut self, server: &str, room: &str, f: &Attachment, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let total = f.dur.unwrap_or(0.0) as f32;
        let playing = voice_note::playing().filter(|(id, _)| *id == f.id).map(|(_, at)| at);
        let at = playing.or_else(|| self.voice_notes.paused.get(&f.id).copied());
        let loading = self.voice_notes.loading.contains(&f.id);
        let (server, room, file) = (server.to_string(), room.to_string(), f.clone());
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .mt(px(4.))
            .px(px(8.))
            .py(px(6.))
            .w(px(320.))
            .rounded(px(24.))
            .bg(t.surface_1)
            .border_1()
            .border_color(t.border)
            .child(
                div()
                    .id(SharedString::from(format!("vm-{}", f.id)))
                    .flex_none()
                    .size(px(36.))
                    .rounded_full()
                    .bg(t.accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.85))
                    .when(loading, |d| d.opacity(0.6))
                    .tooltip(crate::emoji::gpui_tooltip(if playing.is_some() { "Pause" } else { "Play" }))
                    .child(icon(if playing.is_some() { "pause" } else { "play" }, 16., t.on_accent))
                    .on_click(cx.listener(move |this, _, _, cx| this.play_voice_message(server.clone(), room.clone(), file.clone(), cx))),
            )
            .child(
                div()
                    .flex_1()
                    .h(px(6.))
                    .rounded(px(3.))
                    .bg(t.surface_2)
                    .child(div().h_full().rounded(px(3.)).bg(t.accent).w(relative(if total > 0.0 { (at.unwrap_or(0.0) / total).clamp(0.0, 1.0) } else { 0.0 }))),
            )
            .child(div().flex_none().pr(px(8.)).text_size(px(12.)).text_color(t.text_muted).child(if total > 0.0 || at.is_some() { clock(at.unwrap_or(total)) } else { String::new() }))
            .into_any_element()
    }
}
