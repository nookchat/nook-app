//! Your recordings, and a clip from one of them, as the other desktop app has it: the clapper in
//! the composer lists Steam's recordings, NVIDIA's, your Videos folder and any folder you add. Pick
//! one, pull the two ends to the part you want, and Add to message puts the clip in the message
//! box, as a file you dropped would be.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{canvas, div, img, px, relative, Bounds, Context, DragMoveEvent, FontWeight, MouseButton, Pixels, SharedString, Window};
use nook_media::recordings::{Kind, Recording};
use nook_media::video::{Options, Player, Source};

use crate::app::NookApp;
use crate::theme::theme;
use crate::widgets::icon;

const FOLDERS_KEY: &str = "nook.recordings.folders.v1";
/// The server's limit for one file, as the web app assumes it.
const MOST_BYTES: u64 = 100 * 1024 * 1024;
/// A part longer than this starts as its last this many seconds: what just happened.
const FIRST_PART: f64 = 30.0;
/// Always this much of a clip, so the two ends never cross.
const LEAST_PART: f64 = 1.0;
/// A long Steam background recording shows its last this many seconds to cut from.
const STEAM_WINDOW: f64 = 180.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum End {
    Start,
    End,
}

#[derive(Clone)]
struct TrimDrag;

struct NoGhost;
impl Render for NoGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub struct Trim {
    rec: Recording,
    /// The part of the recording the line shows, in its seconds.
    from: f64,
    to: f64,
    start: f64,
    end: f64,
    player: Option<Player>,
    /// For a Steam recording, the file joined to watch it, and the player's time of `from`.
    joined: Option<PathBuf>,
    base: Option<f64>,
    error: Option<String>,
    grab: Option<End>,
    bounds: Option<Bounds<Pixels>>,
    /// Making the clip: how far along, in thousandths, and the stop.
    making: Option<(Arc<AtomicU32>, Arc<AtomicBool>)>,
}

impl Drop for Trim {
    fn drop(&mut self) {
        if let Some(p) = &self.player {
            p.stop();
        }
        if let Some(j) = &self.joined {
            nook_media::recordings::forget_joined(j);
        }
    }
}

#[derive(Default)]
pub struct Clips {
    pub open: bool,
    list: Option<Vec<Recording>>,
    trim: Option<Trim>,
}

fn added_folders() -> Vec<PathBuf> {
    nook_core::store::store().get_json(FOLDERS_KEY).and_then(|v| v.as_array().cloned()).unwrap_or_default().iter().filter_map(|p| p.as_str().map(PathBuf::from)).collect()
}

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn when(at: i64) -> String {
    chrono::DateTime::from_timestamp_millis(at).map(|d| d.with_timezone(&chrono::Local).format("%-d %b %Y, %H:%M").to_string()).unwrap_or_default()
}

impl NookApp {
    pub fn open_clips(&mut self, cx: &mut Context<Self>) {
        self.recording_clips = Clips { open: true, ..Default::default() };
        self.load_recordings(cx);
        cx.notify();
    }

    pub fn close_clips(&mut self, cx: &mut Context<Self>) {
        self.recording_clips = Clips::default();
        cx.notify();
    }

    fn load_recordings(&mut self, cx: &mut Context<Self>) {
        let folders = added_folders();
        let work = cx.background_executor().spawn(async move { nook_media::recordings::list(&folders) });
        cx.spawn(async move |this, cx| {
            let list = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.recording_clips.open {
                    this.recording_clips.list = Some(list);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn add_recording_folder(&mut self, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Look here".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = asked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let mut list = added_folders();
            if !list.contains(&path) {
                list.push(path);
            }
            nook_core::store::store().set_json(FOLDERS_KEY, &serde_json::json!(list.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>()));
            let _ = this.update(cx, |this, cx| {
                this.recording_clips.list = None;
                this.load_recordings(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_recording(&mut self, rec: Recording, cx: &mut Context<Self>) {
        let length = rec.duration.unwrap_or(0.0);
        let steam = matches!(rec.kind, Kind::Steam { .. });
        let from = if steam && length > STEAM_WINDOW { length - STEAM_WINDOW } else { 0.0 };
        let mut trim = Trim { rec: rec.clone(), from, to: length, start: 0.0, end: 0.0, player: None, joined: None, base: None, error: None, grab: None, bounds: None, making: None };
        trim.start = if length - from > FIRST_PART { length - FIRST_PART } else { from };
        trim.end = length;
        self.recording_clips.trim = Some(trim);
        cx.notify();
        // The picture to cut by: the file itself, or a Steam recording's pieces joined.
        let work = cx.background_executor().spawn(async move {
            match &rec.kind {
                Kind::File(p) => Ok((p.clone(), None)),
                Kind::Steam { dir, piece } => nook_media::recordings::join_steam(dir, *piece, from, length, false).map(|(v, _, _)| (v.clone(), Some(v))),
            }
        });
        cx.spawn(async move |this, cx| {
            let got = work.await;
            let _ = this.update(cx, |this, cx| {
                let Some(trim) = this.recording_clips.trim.as_mut() else {
                    if let Ok((_, Some(j))) = got {
                        nook_media::recordings::forget_joined(&j);
                    }
                    return;
                };
                match got {
                    Ok((path, joined)) => {
                        let sound = joined.is_none();
                        trim.joined = joined;
                        trim.player = Some(Player::open(Source::Url(path.to_string_lossy().into_owned()), Options { sound, looping: false, autoplay: false, most_width: 960 }, crate::viewer::waker()));
                    }
                    Err(err) => trim.error = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The player's time for a time in the recording.
    fn trim_tick(&mut self) {
        let Some(trim) = self.recording_clips.trim.as_mut() else { return };
        let Some(p) = &trim.player else { return };
        if trim.base.is_none() && p.started() {
            // A joined Steam part keeps the recording's own clock: its first picture is `from`.
            trim.base = Some(if trim.joined.is_some() { p.position() - trim.from } else { 0.0 });
        }
        // A plain file opened knows how long it is only then.
        if trim.to <= 0.0 && p.duration() > 0.0 {
            trim.to = p.duration();
            trim.end = trim.to;
            trim.start = (trim.to - FIRST_PART).max(0.0);
            p.seek(trim.start);
        }
        // Playing the part stops at its end.
        if p.playing() {
            if let Some(base) = trim.base {
                if p.position() - base >= trim.end {
                    p.pause();
                }
            }
        }
    }

    fn seek_trim(&mut self, at: f64) {
        let Some(trim) = self.recording_clips.trim.as_ref() else { return };
        if let (Some(p), Some(base)) = (&trim.player, trim.base) {
            p.seek(at + base);
        }
    }

    fn move_end(&mut self, which: End, at: f64, cx: &mut Context<Self>) {
        let Some(trim) = self.recording_clips.trim.as_mut() else { return };
        let at = at.clamp(trim.from, trim.to);
        match which {
            End::Start => trim.start = at.min(trim.end - LEAST_PART).max(trim.from),
            End::End => trim.end = at.max(trim.start + LEAST_PART).min(trim.to),
        }
        let shown = if which == End::Start { trim.start } else { trim.end };
        if let Some(p) = &trim.player {
            p.pause();
        }
        self.seek_trim(shown);
        cx.notify();
    }

    fn grab_line(&mut self, part: f64, cx: &mut Context<Self>) {
        let Some(trim) = self.recording_clips.trim.as_mut() else { return };
        let at = trim.from + part.clamp(0.0, 1.0) * (trim.to - trim.from);
        let which = if (at - trim.start).abs() <= (at - trim.end).abs() { End::Start } else { End::End };
        trim.grab = Some(which);
        self.move_end(which, at, cx);
    }

    fn drag_line(&mut self, part: f64, cx: &mut Context<Self>) {
        let Some(trim) = self.recording_clips.trim.as_ref() else { return };
        let Some(which) = trim.grab else { return };
        let at = trim.from + part.clamp(0.0, 1.0) * (trim.to - trim.from);
        self.move_end(which, at, cx);
    }

    fn play_part(&mut self, cx: &mut Context<Self>) {
        let Some(trim) = self.recording_clips.trim.as_ref() else { return };
        let Some(p) = trim.player.clone() else { return };
        if p.playing() {
            p.pause();
        } else {
            let at = trim.base.map(|b| p.position() - b).unwrap_or(trim.start);
            if at < trim.start || at >= trim.end - 0.2 {
                self.seek_trim(trim.start);
            }
            p.play();
        }
        cx.notify();
    }

    fn make_clip(&mut self, cx: &mut Context<Self>) {
        let Some(trim) = self.recording_clips.trim.as_mut() else { return };
        if trim.making.is_some() {
            return;
        }
        if let Some(p) = &trim.player {
            p.pause();
        }
        let part = Arc::new(AtomicU32::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        trim.making = Some((part.clone(), stop.clone()));
        let (rec, start, end) = (trim.rec.clone(), trim.start, trim.end);
        let name = nook_media::clip::clip_name(&rec);
        let work = cx.background_executor().spawn(async move { nook_media::clip::make(&rec, start, end, MOST_BYTES, &|f| part.store((f * 1000.0) as u32, Ordering::Relaxed), &stop) });
        // The bar moves while it works.
        let ticker = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        });
        cx.spawn(async move |this, cx| {
            let made = work.await;
            drop(ticker);
            let _ = this.update(cx, |this, cx| {
                if let Some(trim) = this.recording_clips.trim.as_mut() {
                    trim.making = None;
                }
                match made {
                    Ok(bytes) => {
                        let id = this.outbox_seq;
                        this.outbox_seq += 1;
                        this.outbox.push(crate::outbox::prepare(id, name, bytes));
                        this.close_clips(cx);
                        this.say("The clip is in the message box.", cx);
                    }
                    Err(err) if err == "Stopped." => {}
                    Err(err) => this.say(err, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn render_clips(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.recording_clips.open {
            return None;
        }
        self.trim_tick();
        let t = theme(cx);
        let close = div()
            .id("clips-close")
            .size(px(36.))
            .rounded(px(10.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(t.hover()))
            .tooltip(crate::emoji::gpui_tooltip("Close"))
            .child(icon("close", 18., t.text_secondary))
            .on_click(cx.listener(|this, _, _, cx| this.close_clips(cx)));
        let body = if self.recording_clips.trim.is_some() { self.render_trim(window, cx) } else { self.render_recording_list(cx) };
        let title = self.recording_clips.trim.as_ref().map(|t| t.rec.title.clone()).unwrap_or_else(|| "Your recordings".into());
        let back = self.recording_clips.trim.is_some().then(|| {
            div()
                .id("clips-back")
                .size(px(36.))
                .rounded(px(10.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(t.hover()))
                .tooltip(crate::emoji::gpui_tooltip("Back to your recordings"))
                .child(icon("chevron-left", 18., t.text_secondary))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.recording_clips.trim = None;
                    cx.notify();
                }))
        });
        Some(
            div()
                .id("clips-scrim")
                .absolute()
                .inset_0()
                .bg(t.scrim)
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("clips")
                        .w(px(860.))
                        .max_w(relative(0.94))
                        .h(relative(0.86))
                        .flex()
                        .flex_col()
                        .rounded(px(18.))
                        .bg(t.surface_1)
                        .border_1()
                        .border_color(t.border)
                        .shadow_lg()
                        .overflow_hidden()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .px(px(16.))
                                .h(px(60.))
                                .flex_none()
                                .border_b_1()
                                .border_color(t.border)
                                .children(back)
                                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::BOLD).text_size(px(18.)).child(title))
                                .child(close),
                        )
                        .child(body),
                )
                .into_any_element(),
        )
    }

    fn render_recording_list(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let add = div()
            .id("clips-add-folder")
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(36.))
            .px(px(14.))
            .rounded(px(10.))
            .border_1()
            .border_color(t.border_strong)
            .cursor_pointer()
            .hover(move |s| s.bg(t.hover()))
            .child(icon("plus", 15., t.text_secondary))
            .child(div().text_size(px(14.)).child("Add a folder"))
            .on_click(cx.listener(|this, _, _, cx| this.add_recording_folder(cx)));
        let mut list = div().id("clips-list").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(4.)).p(px(12.));
        match &self.recording_clips.list {
            None => list = list.child(div().p(px(24.)).text_color(t.text_muted).child("Looking for your recordings…")),
            Some(found) if found.is_empty() => {
                list = list.child(div().p(px(24.)).text_color(t.text_muted).child("No recordings yet. Steam's and NVIDIA's are found by themselves; Add a folder for others."));
            }
            Some(found) => {
                for (i, rec) in found.iter().enumerate() {
                    let picked = rec.clone();
                    let facts = [rec.source.clone(), when(rec.at), rec.duration.map(clock).unwrap_or_default(), crate::outbox::size_label(rec.size as usize)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
                    let thumb = match &rec.thumb {
                        Some(p) => img(p.clone()).w(px(112.)).h(px(63.)).rounded(px(8.)).flex_none().into_any_element(),
                        None => div().w(px(112.)).h(px(63.)).rounded(px(8.)).flex_none().bg(t.surface_2).flex().items_center().justify_center().child(icon("clapper", 22., t.text_muted)).into_any_element(),
                    };
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("rec-{i}")))
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .p(px(8.))
                            .rounded(px(12.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.hover()))
                            .child(thumb)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(rec.title.clone()))
                                    .child(div().truncate().text_size(px(13.)).text_color(t.text_muted).child(facts)),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| this.pick_recording(picked.clone(), cx))),
                    );
                }
            }
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(20.))
                    .py(px(12.))
                    .child(div().flex_1().text_size(px(13.)).text_color(t.text_muted).child("Pick a recording, then the part of it to send."))
                    .child(add),
            )
            .child(list)
            .into_any_element()
    }

    fn render_trim(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let Some(trim) = self.recording_clips.trim.as_ref() else { return div().into_any_element() };
        let picture = trim.player.as_ref().and_then(|p| p.take_picture());
        let frame = self.frames.image("clip", picture);
        let trim = self.recording_clips.trim.as_ref().unwrap();
        let playing = trim.player.as_ref().is_some_and(|p| p.playing());
        let span = (trim.to - trim.from).max(0.001);
        let at = trim.player.as_ref().zip(trim.base).map(|(p, b)| p.position() - b);
        let shown: gpui::AnyElement = match (&frame, &trim.error) {
            (_, Some(err)) => div().text_color(t.text_muted).child(err.clone()).into_any_element(),
            (Some(f), _) => img(gpui::ImageSource::Render(f.clone())).size_full().object_fit(gpui::ObjectFit::Contain).into_any_element(),
            _ => div().text_color(t.text_muted).child("Opening the recording…").into_any_element(),
        };
        let (a, b) = (((trim.start - trim.from) / span) as f32, ((trim.end - trim.from) / span) as f32);
        let handle = |part: f32| div().absolute().top(px(-4.)).bottom(px(-4.)).w(px(6.)).ml(px(-3.)).left(relative(part)).rounded(px(3.)).bg(t.accent);
        let line = div()
            .id("trim-line")
            .relative()
            .w_full()
            .h(px(40.))
            .rounded(px(8.))
            .bg(t.surface_0)
            .cursor_pointer()
            .child(div().absolute().top_0().bottom_0().left(relative(a)).w(relative((b - a).max(0.002))).bg(t.accent.opacity(0.28)))
            .children(at.filter(|x| *x >= trim.from && *x <= trim.to).map(|x| div().absolute().top_0().bottom_0().w(px(2.)).left(relative(((x - trim.from) / span) as f32)).bg(t.text_primary)))
            .child(handle(a))
            .child(handle(b))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                    if let Some(bounds) = this.recording_clips.trim.as_ref().and_then(|t| t.bounds) {
                        let part = f32::from(ev.position.x - bounds.left()) / f32::from(bounds.size.width);
                        this.grab_line(part as f64, cx);
                    }
                }),
            )
            .on_drag(TrimDrag, |_, _, _, cx| cx.new(|_| NoGhost))
            .on_drag_move::<TrimDrag>(cx.listener(|this, ev: &DragMoveEvent<TrimDrag>, _, cx| {
                let part = f32::from(ev.event.position.x - ev.bounds.left()) / f32::from(ev.bounds.size.width);
                this.drag_line(part as f64, cx);
            }))
            .child({
                let view = cx.entity().downgrade();
                canvas(
                    move |bounds: Bounds<Pixels>, _, cx| {
                        let _ = view.update(cx, |this, _| {
                            if let Some(t) = this.recording_clips.trim.as_mut() {
                                t.bounds = Some(bounds);
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
            });
        let length = trim.end - trim.start;
        let fits = length <= nook_media::clip::longest_clip(MOST_BYTES) as f64;
        let steam_long = trim.from > 0.0;
        let about = format!(
            "{} to {} · {:.1} s{}",
            clock(trim.start),
            clock(trim.end),
            length,
            if steam_long { " · the last three minutes of the recording" } else { "" }
        );
        let making = trim.making.as_ref().map(|(p, _)| p.load(Ordering::Relaxed) as f32 / 1000.0);
        let button = |id: &'static str, words: &'static str, primary: bool| {
            div()
                .id(id)
                .h(px(40.))
                .px(px(18.))
                .rounded(px(12.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .font_weight(FontWeight::SEMIBOLD)
                .when(primary, |d| d.bg(t.accent).text_color(t.on_accent))
                .when(!primary, |d| d.border_1().border_color(t.border_strong))
                .hover(|s| s.opacity(0.88))
                .child(words)
        };
        let foot = match making {
            Some(part) => div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(div().flex_1().h(px(8.)).rounded(px(4.)).bg(t.surface_2).child(div().h_full().rounded(px(4.)).bg(t.accent).w(relative(part.clamp(0.02, 1.0)))))
                .child(div().w(px(150.)).text_size(px(13.)).text_color(t.text_muted).child(format!("Making the clip · {}%", (part * 100.0) as u32)))
                .child(button("clip-stop", "Stop", false).on_click(cx.listener(|this, _, _, cx| {
                    if let Some((_, stop)) = this.recording_clips.trim.as_ref().and_then(|t| t.making.as_ref()) {
                        stop.store(true, Ordering::Relaxed);
                    }
                    cx.notify();
                }))),
            None => div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .id("clip-play")
                        .size(px(40.))
                        .rounded_full()
                        .bg(t.surface_2)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.hover()))
                        .tooltip(crate::emoji::gpui_tooltip(if playing { "Pause" } else { "Play" }))
                        .child(icon(if playing { "pause" } else { "play" }, 17., t.text_primary))
                        .on_click(cx.listener(|this, _, _, cx| this.play_part(cx))),
                )
                .child(div().flex_1().text_size(px(13.)).text_color(if fits { t.text_muted } else { t.danger }).child(if fits { about } else { format!("That part is too long for the server. Pick {} seconds or less.", nook_media::clip::longest_clip(MOST_BYTES)) }))
                .child(button("clip-add", "Add to message", true).when(!fits, |d| d.opacity(0.5)).on_click(cx.listener(move |this, _, _, cx| {
                    if fits {
                        this.make_clip(cx);
                    }
                }))),
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(16.))
            .child(div().flex_1().min_h_0().rounded(px(12.)).bg(gpui::black()).overflow_hidden().flex().items_center().justify_center().child(shown))
            .child(line)
            .child(div().text_size(px(12.)).text_color(t.text_muted).child(if matches!(trim.rec.kind, Kind::Steam { .. }) {
                "Pull the two ends to the part you want. Steam's recordings play here without their sound; the clip has it."
            } else {
                "Pull the two ends to the part you want."
            }))
            .child(foot)
            .into_any_element()
    }
}
