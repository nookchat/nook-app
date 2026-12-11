//! Adding to the soundboard and keeping it, as the other apps do: pick a sound file, choose up to
//! ten seconds of it on its wave, hear it, name it and add it. Sounds and groups can be renamed,
//! moved and taken off by whoever added them, or by a channel keeper.

use std::sync::Arc;

use gpui::{canvas, div, prelude::*, px, relative, AnyElement, Bounds, Context, DragMoveEvent, Entity, FontWeight, MouseButton, Pixels, Render, SharedString, Window};
use nook_core::log::{BoardGroup, BoardSound};
use nook_core::space::Space;
use nook_media::board;

use crate::app::NookApp;
use crate::theme::{theme, DISPLAY};
use crate::widgets::input::TextInput;
use crate::widgets::{button, field_frame, icon, Kind};

/// The longest a sound may be, in seconds.
const MOST: f32 = board::MOST_SECONDS;
/// The shortest part that may be picked.
const LEAST: f32 = 0.2;
/// How much of the source the wave shows at once.
const VIEW: f32 = 30.0;
const BARS: usize = 180;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Grab {
    Start,
    End,
    /// The whole part, held this far into it.
    Part(f32),
    /// The short strip under the wave: which part of a long file the wave shows.
    Overview,
}

struct WaveDrag;
struct NoGhost;
impl Render for NoGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// A sound being made: the file picked, and the part of it to keep.
pub struct SoundMaker {
    room: String,
    file_name: String,
    /// The file as mono samples at 48kHz, once it is opened.
    samples: Option<Arc<Vec<f32>>>,
    duration: f32,
    start: f32,
    end: f32,
    /// Where the wave's view begins, in seconds.
    view_from: f32,
    grab: Option<Grab>,
    group: String,
    pub name: Entity<TextInput>,
    pub emoji: Entity<TextInput>,
    trouble: Option<String>,
    sending: bool,
    /// Nothing picked yet: the maker asks for a file or a YouTube link.
    choosing: bool,
    pub link: Entity<TextInput>,
    /// Getting a YouTube video's sound.
    fetching: bool,
}

/// A sound or group being changed.
pub struct BoardEdit {
    room: String,
    /// The sound's id; None for a group.
    sound: Option<String>,
    /// The group's id; None for a new group.
    group_id: Option<String>,
    /// Where a sound goes: a group's id or '' for none.
    group: String,
    pub name: Entity<TextInput>,
    pub emoji: Entity<TextInput>,
    /// Asked once before taking it off.
    sure: bool,
}

#[derive(Default)]
pub struct Board {
    pub maker: Option<SoundMaker>,
    pub edit: Option<BoardEdit>,
    /// The panel shows how to change each sound in place of playing it.
    pub keeping: bool,
}

impl SoundMaker {
    /// Moves the wave's view so the whole part is in it.
    fn follow(&mut self) {
        let len = view_len(self.duration);
        if self.end > self.view_from + len {
            self.view_from = self.end - len;
        }
        if self.start < self.view_from {
            self.view_from = self.start;
        }
        self.view_from = self.view_from.clamp(0.0, (self.duration - len).max(0.0));
    }
}

fn view_len(duration: f32) -> f32 {
    duration.min(VIEW).max(0.001)
}

fn seconds(s: f32) -> String {
    if s >= 60.0 {
        format!("{}:{:04.1}", (s / 60.0) as u32, s % 60.0)
    } else {
        format!("{s:.1} s")
    }
}

/// Whether this person may change or take off what `maker` made.
pub fn may_change(space: &Space, maker: &str) -> bool {
    let chat = space.chat.lock();
    !maker.is_empty() && (maker == chat.me || chat.can("channels"))
}

impl NookApp {
    /// Opens the maker, which asks for a file or a YouTube link.
    pub fn add_sound(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(space) = self.space() else { return };
        if !space.chat.lock().can("soundboard") {
            return self.say("Your level cannot use the soundboard.", cx);
        }
        let name = cx.new(|cx| {
            let mut i = TextInput::new(cx, "Name it");
            i.max_len = Some(24);
            i
        });
        let emoji = cx.new(|cx| {
            let mut i = TextInput::new(cx, "🔊");
            i.max_len = Some(16);
            i
        });
        let link = cx.new(|cx| TextInput::new(cx, "https://youtube.com/watch?v=…"));
        cx.subscribe(&link, |this, _, ev: &crate::widgets::input::InputEvent, cx| {
            if matches!(ev, crate::widgets::input::InputEvent::Submit) {
                this.fetch_youtube(cx);
            }
        })
        .detach();
        crate::widgets::input::focus(&link, window, cx);
        self.board.maker = Some(SoundMaker {
            room: space.room.id.clone(),
            file_name: String::new(),
            samples: None,
            duration: 0.0,
            start: 0.0,
            end: 0.0,
            view_from: 0.0,
            grab: None,
            group: String::new(),
            name,
            emoji,
            trouble: None,
            sending: false,
            choosing: true,
            link,
            fetching: false,
        });
        cx.notify();
    }

    /// Asks for a sound file, then opens it in the maker.
    fn choose_sound_file(&mut self, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Make a sound from this".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = asked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| {
                let file_name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let stem = path.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let read = cx.background_executor().spawn(async move { std::fs::read(&path).map_err(|_| "That file could not be read.".to_string()) });
                this.open_sound(file_name, stem, 0.0, read, cx);
            });
        })
        .detach();
    }

    /// Gets the sound of the YouTube link typed in, then opens it in the maker.
    fn fetch_youtube(&mut self, cx: &mut Context<Self>) {
        let Some(maker) = self.board.maker.as_mut() else { return };
        if maker.fetching || !maker.choosing {
            return;
        }
        let Some(url) = crate::youtube::link(maker.link.read(cx).text()) else {
            maker.trouble = Some("That is not a YouTube link.".into());
            cx.notify();
            return;
        };
        maker.fetching = true;
        maker.trouble = None;
        cx.notify();
        let at = crate::youtube::start(&url);
        let got = cx.background_executor().spawn(async move { crate::youtube::audio(&url) });
        cx.spawn(async move |this, cx| {
            let got = got.await;
            let _ = this.update(cx, |this, cx| {
                let Some(maker) = this.board.maker.as_mut() else { return };
                maker.fetching = false;
                match got {
                    Ok((title, bytes)) => {
                        let ready = cx.background_executor().spawn(async move { Ok(bytes) });
                        this.open_sound(title.clone(), title, at, ready, cx);
                    }
                    Err(why) => {
                        maker.trouble = Some(why);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Opens a sound's bytes in the maker, its part starting at `at` seconds.
    fn open_sound(&mut self, file_name: String, stem: String, at: f32, bytes: gpui::Task<Result<Vec<u8>, String>>, cx: &mut Context<Self>) {
        let Some(maker) = self.board.maker.as_mut() else { return };
        maker.choosing = false;
        maker.file_name = file_name;
        maker.trouble = None;
        let label: String = stem.replace(['_', '-'], " ").chars().take(24).collect();
        maker.name.update(cx, |f, cx| f.set_text(label.trim().to_string(), cx));
        cx.notify();
        let opened = cx.background_executor().spawn(async move {
            let bytes = bytes.await?;
            if bytes.len() > board::SOURCE_MOST_BYTES {
                return Err(format!("Nook opens a sound of up to {} MB. That one is bigger.", board::SOURCE_MOST_BYTES / 1024 / 1024));
            }
            let samples = board::decode_plain(&bytes).filter(|s| !s.is_empty()).ok_or_else(|| "Nook could not play that file. Try an MP3, WAV, OGG or a video.".to_string())?;
            let duration = samples.len() as f32 / nook_media::audio::RATE as f32;
            if duration > board::SOURCE_MOST_SECONDS + 1.0 {
                return Err(format!("Nook opens a sound of up to {} minutes.", board::SOURCE_MOST_SECONDS as u32 / 60));
            }
            Ok(Arc::new(samples))
        });
        cx.spawn(async move |this, cx| {
            let opened = opened.await;
            let _ = this.update(cx, |this, cx| {
                let Some(maker) = this.board.maker.as_mut() else { return };
                match opened {
                    Ok(samples) => {
                        maker.duration = samples.len() as f32 / nook_media::audio::RATE as f32;
                        maker.start = at.clamp(0.0, maker.duration);
                        maker.end = (maker.start + MOST).min(maker.duration);
                        maker.samples = Some(samples);
                        maker.follow();
                    }
                    Err(why) => maker.trouble = Some(why),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn close_maker(&mut self, cx: &mut Context<Self>) {
        board::stop_here("board:maker");
        self.board.maker = None;
        cx.notify();
    }

    fn hear_part(&mut self) {
        let Some(maker) = self.board.maker.as_ref() else { return };
        let Some(samples) = maker.samples.as_ref() else { return };
        let part = Arc::new(board::cut(samples, maker.start, maker.end));
        board::play_here("board:maker", &part);
    }

    fn save_sound(&mut self, cx: &mut Context<Self>) {
        let Some(maker) = self.board.maker.as_mut() else { return };
        let Some(samples) = maker.samples.clone() else { return };
        if maker.sending {
            return;
        }
        let Some(space) = nook_core::registry::get(&maker.room) else { return };
        let name = maker.name.read(cx).text().trim().to_string();
        if name.is_empty() {
            maker.trouble = Some("Give the sound a name.".into());
            return cx.notify();
        }
        let emoji = maker.emoji.read(cx).text().trim().to_string();
        let emoji = if emoji.is_empty() { "🔊".to_string() } else { emoji };
        let group = maker.group.clone();
        let wav = board::wav_of(&board::cut(&samples, maker.start, maker.end));
        if wav.len() > board::MOST_SOUND_BYTES {
            maker.trouble = Some("That part is too big for the soundboard.".into());
            return cx.notify();
        }
        maker.sending = true;
        maker.trouble = None;
        board::stop_here("board:maker");
        cx.notify();
        let (server, room, write) = (space.server.clone(), space.room.id.clone(), space.room.write.clone());
        let file_name = format!("{}.wav", name.replace(['/', '\\', ':'], " "));
        let work = nook_core::rt::spawn(async move { nook_core::files::send_file(&server, &room, &write, &file_name, "audio/wav", wav, None).await });
        cx.spawn(async move |this, cx| {
            let sent = work.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                match sent {
                    Ok(file) => {
                        let id = nook_core::bytes::random_hex(8);
                        space.write(|c| c.add_board_sound(&id, &name, &emoji, &file, &group));
                        this.board.maker = None;
                        this.say(format!("{name} is on the soundboard."), cx);
                    }
                    Err(why) => {
                        if let Some(maker) = this.board.maker.as_mut() {
                            maker.sending = false;
                            maker.trouble = Some(format!("That sound could not be added: {why}"));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Where on the wave the mouse went down decides what it moves.
    fn grab_wave(&mut self, at: f32, cx: &mut Context<Self>) {
        let Some(m) = self.board.maker.as_mut() else { return };
        let len = view_len(m.duration);
        let t = m.view_from + at.clamp(0.0, 1.0) * len;
        let near = len * 0.02;
        m.grab = Some(if (t - m.start).abs() <= near {
            Grab::Start
        } else if (t - m.end).abs() <= near {
            Grab::End
        } else if t > m.start && t < m.end {
            Grab::Part(t - m.start)
        } else {
            // Somewhere else: the part starts there, as long as it was.
            let long = (m.end - m.start).max(LEAST);
            m.start = t.min(m.duration - long).max(0.0);
            m.end = (m.start + long).min(m.duration);
            Grab::Part(t - m.start)
        });
        m.follow();
        cx.notify();
    }

    fn drag_wave(&mut self, at: f32, cx: &mut Context<Self>) {
        let Some(m) = self.board.maker.as_mut() else { return };
        let Some(grab) = m.grab else { return };
        let len = view_len(m.duration);
        let t = (m.view_from + at.clamp(0.0, 1.0) * len).clamp(0.0, m.duration);
        match grab {
            // Pulling one end past ten seconds brings the other with it.
            Grab::Start => {
                m.start = t.min(m.end - LEAST).max(0.0);
                if m.end - m.start > MOST {
                    m.end = m.start + MOST;
                }
            }
            Grab::End => {
                m.end = t.max(m.start + LEAST).min(m.duration);
                if m.end - m.start > MOST {
                    m.start = m.end - MOST;
                }
            }
            Grab::Part(held) => {
                let long = m.end - m.start;
                m.start = (t - held).clamp(0.0, (m.duration - long).max(0.0));
                m.end = m.start + long;
            }
            Grab::Overview => {
                let t = at.clamp(0.0, 1.0) * m.duration;
                m.view_from = (t - len / 2.0).clamp(0.0, (m.duration - len).max(0.0));
                let long = m.end - m.start;
                if m.start < m.view_from || m.end > m.view_from + len {
                    m.start = (t - long / 2.0).clamp(0.0, (m.duration - long).max(0.0));
                    m.end = m.start + long;
                }
                return cx.notify();
            }
        }
        m.follow();
        cx.notify();
    }

    pub fn render_sound_maker(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = self.board.maker.as_ref()?;
        let t = theme(cx);
        let groups = nook_core::registry::get(&m.room).map(|s| s.chat.lock().log.board_groups()).unwrap_or_default();
        let name_focused = m.name.read(cx).focus_handle_ref().is_focused(window);
        let emoji_focused = m.emoji.read(cx).focus_handle_ref().is_focused(window);
        let mut card = div()
            .id("sound-maker")
            .w(px(620.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(24.))
            .rounded(px(20.))
            .bg(t.surface_1)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(div().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(22.)).child("Add a sound"))
            .when(!m.file_name.is_empty(), |c| c.child(div().text_size(px(13.)).text_color(t.text_muted).truncate().child(m.file_name.clone())));

        match &m.samples {
            None if m.choosing => {
                let link_focused = m.link.read(cx).focus_handle_ref().is_focused(window);
                card = card
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(button("maker-file", "Choose a file", Kind::Secondary, cx).on_click(cx.listener(|this, _, _, cx| this.choose_sound_file(cx))))
                            .child(div().text_size(px(13.)).text_color(t.text_muted).child("A sound, or a video: Nook keeps its sound.")),
                    )
                    .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_secondary).child("Or a YouTube link"))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(div().flex_1().child(field_frame(link_focused, cx).child(m.link.clone())))
                            .child(
                                button("maker-youtube", if m.fetching { "Getting…" } else { "Get the sound" }, Kind::Secondary, cx)
                                    .when(m.fetching, |b| b.opacity(0.6))
                                    .on_click(cx.listener(|this, _, _, cx| this.fetch_youtube(cx))),
                            ),
                    )
                    .when(m.fetching, |c| {
                        c.child(div().text_size(px(13.)).text_color(t.text_muted).child("Getting the sound from YouTube… The first time takes longer: Nook also gets yt-dlp, which does the work."))
                    });
            }
            None if m.trouble.is_none() => {
                card = card.child(div().h(px(120.)).flex().items_center().justify_center().text_color(t.text_muted).child("Opening the sound…"));
            }
            None => {}
            Some(samples) => {
                let len = view_len(m.duration);
                let from = m.view_from;
                let first = ((from / m.duration.max(0.001)) * samples.len() as f32) as usize;
                let last = (((from + len) / m.duration.max(0.001)) * samples.len() as f32) as usize;
                let peaks = board::peaks(&samples[first.min(samples.len())..last.min(samples.len())], BARS);
                let (a, b) = ((m.start - from) / len, (m.end - from) / len);
                let mut bars = div().absolute().inset_0().flex().items_center().gap(px(1.)).px(px(1.));
                for (i, p) in peaks.iter().enumerate() {
                    let x = (i as f32 + 0.5) / BARS as f32;
                    let inside = x >= a && x <= b;
                    bars = bars.child(div().flex_1().h(relative((p.min(1.0) * 0.92).max(0.02))).rounded(px(1.)).bg(if inside { t.accent } else { t.text_muted.opacity(0.45) }));
                }
                let handle = |at: f32| div().absolute().top_0().bottom_0().left(relative(at.clamp(0.0, 1.0))).ml(px(-2.)).w(px(4.)).rounded(px(2.)).bg(t.text_primary).cursor_ew_resize();
                let wave = div()
                    .id("maker-wave")
                    .relative()
                    .w_full()
                    .h(px(120.))
                    .rounded(px(12.))
                    .bg(t.surface_0)
                    .border_1()
                    .border_color(t.border)
                    .overflow_hidden()
                    .cursor_pointer()
                    .child(div().absolute().top_0().bottom_0().left(relative(a.clamp(0.0, 1.0))).w(relative((b - a).clamp(0.0, 1.0))).bg(t.accent_soft))
                    .child(bars)
                    .child(handle(a))
                    .child(handle(b))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                            if let Some(b) = this.wave_bounds {
                                let at = f32::from(ev.position.x - b.left()) / f32::from(b.size.width);
                                this.grab_wave(at, cx);
                            }
                        }),
                    )
                    .on_drag(WaveDrag, |_, _, _, cx| cx.new(|_| NoGhost))
                    .on_drag_move::<WaveDrag>(cx.listener(|this, ev: &DragMoveEvent<WaveDrag>, _, cx| {
                        if this.board.maker.as_ref().and_then(|m| m.grab) == Some(Grab::Overview) {
                            return;
                        }
                        let at = f32::from(ev.event.position.x - ev.bounds.left()) / f32::from(ev.bounds.size.width);
                        this.drag_wave(at, cx);
                    }))
                    .child({
                        let view = cx.entity().downgrade();
                        canvas(move |bounds: Bounds<Pixels>, _, cx| {
                            let _ = view.update(cx, |this, _| this.wave_bounds = Some(bounds));
                        }, |_, _, _, _| {})
                        .absolute()
                        .inset_0()
                    });
                card = card.child(wave);
                if m.duration > VIEW {
                    // The whole file, small, with the part of it the wave shows.
                    let all = board::peaks(samples, 120);
                    let mut strip = div().absolute().inset_0().flex().items_center().gap(px(1.));
                    for p in all {
                        strip = strip.child(div().flex_1().h(relative((p.min(1.0) * 0.9).max(0.04))).bg(t.text_muted.opacity(0.35)));
                    }
                    let (va, vl) = (from / m.duration, len / m.duration);
                    let (sa, sl) = (m.start / m.duration, (m.end - m.start) / m.duration);
                    card = card.child(
                        div()
                            .id("maker-overview")
                            .relative()
                            .w_full()
                            .h(px(28.))
                            .rounded(px(6.))
                            .bg(t.surface_0)
                            .overflow_hidden()
                            .cursor_pointer()
                            .child(strip)
                            .child(div().absolute().top_0().bottom_0().left(relative(va)).w(relative(vl)).border_1().border_color(t.border_strong).bg(t.hover()))
                            .child(div().absolute().top_0().bottom_0().left(relative(sa)).w(relative(sl.max(0.004))).bg(t.accent.opacity(0.6)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                                    if let Some(b) = this.overview_bounds {
                                        if let Some(m) = this.board.maker.as_mut() {
                                            m.grab = Some(Grab::Overview);
                                        }
                                        let at = f32::from(ev.position.x - b.left()) / f32::from(b.size.width);
                                        this.drag_wave(at, cx);
                                    }
                                }),
                            )
                            .on_drag(WaveDrag, |_, _, _, cx| cx.new(|_| NoGhost))
                            .on_drag_move::<WaveDrag>(cx.listener(|this, ev: &DragMoveEvent<WaveDrag>, _, cx| {
                                if this.board.maker.as_ref().and_then(|m| m.grab) != Some(Grab::Overview) {
                                    return;
                                }
                                let at = f32::from(ev.event.position.x - ev.bounds.left()) / f32::from(ev.bounds.size.width);
                                this.drag_wave(at, cx);
                            }))
                            .child({
                                let view = cx.entity().downgrade();
                                canvas(move |bounds: Bounds<Pixels>, _, cx| {
                                    let _ = view.update(cx, |this, _| this.overview_bounds = Some(bounds));
                                }, |_, _, _, _| {})
                                .absolute()
                                .inset_0()
                            }),
                    );
                }
                let about = if m.duration > MOST {
                    format!("{} to {} · {:.1} s of {} s. Pull the ends, or move the part along.", seconds(m.start), seconds(m.end), m.end - m.start, MOST as u32)
                } else {
                    format!("{:.1} s. Pull the ends to cut it shorter.", m.end - m.start)
                };
                card = card.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(button("maker-hear", "Hear it", Kind::Secondary, cx).on_click(cx.listener(|this, _, _, _| this.hear_part())))
                        .child(div().flex_1().text_size(px(13.)).text_color(t.text_muted).child(about)),
                );
                card = card.child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .child(div().w(px(84.)).child(field_frame(emoji_focused, cx).child(m.emoji.clone())))
                        .child(div().flex_1().child(field_frame(name_focused, cx).child(m.name.clone()))),
                );
                if !groups.is_empty() {
                    card = card.child(self.group_chips("maker", &groups, &m.group.clone(), true, cx));
                }
            }
        }
        let m = self.board.maker.as_ref()?;
        card = card.children(m.trouble.clone().map(|e| div().text_size(px(14.)).text_color(t.danger).child(e)));
        let ready = m.samples.is_some() && !m.sending;
        card = card.child(
            div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .child(button("maker-cancel", "Cancel", Kind::Ghost, cx).on_click(cx.listener(|this, _, _, cx| this.close_maker(cx))))
                .when(m.samples.is_some(), |d| {
                    d.child(
                        button("maker-save", if m.sending { "Adding…" } else { "Add it" }, Kind::Primary, cx)
                            .when(!ready, |b| b.opacity(0.6))
                            .on_click(cx.listener(|this, _, _, cx| this.save_sound(cx))),
                    )
                }),
        );
        Some(scrim(card.into_any_element(), cx.listener(|this, _, _, cx| this.close_maker(cx)), &t))
    }

    /// Chips for which group a sound goes in.
    fn group_chips(&self, key: &'static str, groups: &[BoardGroup], picked: &str, maker: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let mut row = div().flex().flex_wrap().items_center().gap(px(6.)).child(div().text_size(px(13.)).text_color(t.text_muted).mr(px(4.)).child("Group"));
        let mut options: Vec<(String, String)> = vec![(String::new(), "None".into())];
        options.extend(groups.iter().map(|g| (g.id.clone(), format!("{} {}", g.emoji, g.label).trim().to_string())));
        for (id, label) in options {
            let on = id == picked;
            row = row.child(
                div()
                    .id(SharedString::from(format!("{key}-group-{id}")))
                    .px(px(10.))
                    .py(px(5.))
                    .rounded(px(999.))
                    .border_1()
                    .border_color(if on { t.accent } else { t.border })
                    .bg(if on { t.accent_soft } else { t.surface_0 })
                    .text_size(px(13.))
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if maker {
                            if let Some(m) = this.board.maker.as_mut() {
                                m.group = id.clone();
                            }
                        } else if let Some(e) = this.board.edit.as_mut() {
                            e.group = id.clone();
                        }
                        cx.notify();
                    })),
            );
        }
        row.into_any_element()
    }

    // ---- Changing what is on the board ----

    fn edit_fields(label: &str, emoji: &str, cx: &mut Context<Self>) -> (Entity<TextInput>, Entity<TextInput>) {
        let name = cx.new(|cx| {
            let mut i = TextInput::new(cx, "Name it");
            i.max_len = Some(24);
            i
        });
        name.update(cx, |f, cx| f.set_text(label.to_string(), cx));
        let e = cx.new(|cx| {
            let mut i = TextInput::new(cx, "🔊");
            i.max_len = Some(16);
            i
        });
        e.update(cx, |f, cx| f.set_text(emoji.to_string(), cx));
        (name, e)
    }

    pub fn edit_sound(&mut self, sound: &BoardSound, window: &mut Window, cx: &mut Context<Self>) {
        let Some(space) = self.space() else { return };
        let (name, emoji) = Self::edit_fields(&sound.label, &sound.emoji, cx);
        crate::widgets::input::focus(&name, window, cx);
        self.board.edit = Some(BoardEdit { room: space.room.id.clone(), sound: Some(sound.id.clone()), group_id: None, group: sound.group.clone(), name, emoji, sure: false });
        cx.notify();
    }

    pub fn edit_group(&mut self, group: Option<&BoardGroup>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(space) = self.space() else { return };
        let (name, emoji) = Self::edit_fields(group.map(|g| g.label.as_str()).unwrap_or(""), group.map(|g| g.emoji.as_str()).unwrap_or(""), cx);
        crate::widgets::input::focus(&name, window, cx);
        self.board.edit = Some(BoardEdit { room: space.room.id.clone(), sound: None, group_id: group.map(|g| g.id.clone()), group: String::new(), name, emoji, sure: false });
        cx.notify();
    }

    fn save_edit(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.board.edit.take() else { return };
        let Some(space) = nook_core::registry::get(&edit.room) else { return };
        let name = edit.name.read(cx).text().trim().to_string();
        let emoji = edit.emoji.read(cx).text().trim().to_string();
        match (&edit.sound, &edit.group_id) {
            (Some(id), _) => {
                let had = space.chat.lock().log.board_sounds().iter().find(|s| &s.id == id).cloned();
                let Some(had) = had else { return cx.notify() };
                if (name != had.label && !name.is_empty()) || (emoji != had.emoji && !emoji.is_empty()) {
                    space.write(|c| c.edit_board_sound(id, if name.is_empty() { &had.label } else { &name }, if emoji.is_empty() { &had.emoji } else { &emoji }));
                }
                if edit.group != had.group {
                    space.write(|c| c.move_board_sound(id, &edit.group));
                }
            }
            (None, group) => {
                if name.is_empty() {
                    self.board.edit = Some(edit);
                    return;
                }
                let id = group.clone().unwrap_or_else(|| nook_core::bytes::random_hex(8));
                space.write(|c| c.save_board_group(&id, &name, if emoji.is_empty() { "📁" } else { &emoji }));
            }
        }
        cx.notify();
    }

    fn drop_edit(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.board.edit.as_mut() else { return };
        if !edit.sure {
            edit.sure = true;
            return cx.notify();
        }
        let Some(edit) = self.board.edit.take() else { return };
        let Some(space) = nook_core::registry::get(&edit.room) else { return };
        match (&edit.sound, &edit.group_id) {
            (Some(id), _) => space.write(|c| c.drop_board_sound(id)),
            (None, Some(id)) => space.write(|c| c.drop_board_group(id)),
            _ => return,
        };
        cx.notify();
    }

    pub fn render_board_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let e = self.board.edit.as_ref()?;
        let t = theme(cx);
        let space = nook_core::registry::get(&e.room)?;
        let groups = space.chat.lock().log.board_groups();
        let is_sound = e.sound.is_some();
        let title = match (&e.sound, &e.group_id) {
            (Some(_), _) => "Change the sound",
            (None, Some(_)) => "Change the group",
            _ => "New group",
        };
        let name_focused = e.name.read(cx).focus_handle_ref().is_focused(window);
        let emoji_focused = e.emoji.read(cx).focus_handle_ref().is_focused(window);
        let (sure, existing, picked) = (e.sure, e.sound.is_some() || e.group_id.is_some(), e.group.clone());
        let (name, emoji) = (e.name.clone(), e.emoji.clone());
        let mut card = div()
            .id("board-edit")
            .w(px(460.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(24.))
            .rounded(px(20.))
            .bg(t.surface_1)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(div().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(22.)).child(title))
            .child(div().flex().gap(px(10.)).child(div().w(px(84.)).child(field_frame(emoji_focused, cx).child(emoji))).child(div().flex_1().child(field_frame(name_focused, cx).child(name))));
        if is_sound && !groups.is_empty() {
            card = card.child(self.group_chips("edit", &groups, &picked, false, cx));
        }
        if sure {
            card = card.child(div().text_size(px(13.5)).text_color(t.danger).child(if is_sound { "It goes for everybody. Press again to take it off." } else { "It goes for everybody. Its sounds stay, outside any group. Press again to take it off." }));
        }
        card = card.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .when(existing, |d| d.child(button("edit-drop", if sure { "Take it off" } else { "Take off…" }, Kind::Danger, cx).on_click(cx.listener(|this, _, _, cx| this.drop_edit(cx)))))
                .child(div().flex_1())
                .child(button("edit-cancel", "Cancel", Kind::Ghost, cx).on_click(cx.listener(|this, _, _, cx| {
                    this.board.edit = None;
                    cx.notify();
                })))
                .child(button("edit-save", if existing { "Save" } else { "Make it" }, Kind::Primary, cx).on_click(cx.listener(|this, _, _, cx| this.save_edit(cx)))),
        );
        Some(scrim(
            card.into_any_element(),
            cx.listener(|this, _, _, cx| {
                this.board.edit = None;
                cx.notify();
            }),
            &t,
        ))
    }

    /// The panel's head: add a sound, make a group, and keep the board.
    pub fn board_tools(&self, space: &Arc<Space>, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let _ = space;
        let keeping = self.board.keeping;
        div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .px(px(4.))
            .pb(px(8.))
            .child(button("board-add", "Add a sound", Kind::Accent, cx).h(px(32.)).px(px(12.)).text_size(px(13.)).on_click(cx.listener(|this, _, window, cx| this.add_sound(window, cx))))
            .child(button("board-group", "New group", Kind::Secondary, cx).h(px(32.)).px(px(12.)).text_size(px(13.)).on_click(cx.listener(|this, _, window, cx| this.edit_group(None, window, cx))))
            .child(
                button("board-keep", if keeping { "Done" } else { "Change" }, if keeping { Kind::Primary } else { Kind::Ghost }, cx)
                    .h(px(32.))
                    .px(px(12.))
                    .text_size(px(13.))
                    .child(icon(if keeping { "check" } else { "edit" }, 14., if keeping { t.on_brand } else { t.text_secondary }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.board.keeping = !this.board.keeping;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }
}

fn scrim(card: AnyElement, close: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static, t: &crate::theme::Theme) -> AnyElement {
    div().id("board-scrim").absolute().inset_0().occlude().bg(t.scrim).flex().items_center().justify_center().on_click(close).child(card).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_plainly() {
        assert_eq!(seconds(4.31), "4.3 s");
        assert_eq!(seconds(75.0), "1:15.0");
    }
}
