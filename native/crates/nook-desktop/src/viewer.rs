//! Pictures and videos open here, over the window, not in a browser: zoom in and out, the next
//! and the last of a message's pictures, save, and videos with their sound, a seek bar and the
//! volume. Clips linked in a message (GIFs from GIF sites are MP4s) play in the chat by
//! themselves, looping and silent, as the web app plays them.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{div, img, prelude::*, px, relative, AnyElement, Context, FontWeight, ImageSource, ObjectFit, RenderImage, Window};
use nook_core::clean::Attachment;
use nook_media::video::{Options, Player, Source};
use once_cell::sync::{Lazy, OnceCell};

use crate::app::NookApp;
use crate::media::Media;
use crate::theme::theme;
use crate::widgets::icon;

const MOST_ZOOM: f32 = 6.0;
/// A clip not drawn for this long stops, and lets go of what it holds.
const CLIP_IDLE: Duration = Duration::from_secs(2);
/// Bytes a linked clip may be.
const MOST_CLIP_BYTES: usize = 40 * 1024 * 1024;

#[derive(Clone, Debug)]
pub enum ViewItem {
    File { server: String, room: String, file: Attachment },
    Web { url: String },
}

impl ViewItem {
    fn is_video(&self) -> bool {
        match self {
            ViewItem::File { file, .. } => file.is_video(),
            ViewItem::Web { url } => nook_core::pictures::is_clip(url),
        }
    }

    /// A GIF from a GIF site comes as a short silent video: it plays round and round, with nothing
    /// to press.
    fn is_gif(&self) -> bool {
        matches!(self, ViewItem::Web { url } if nook_core::pictures::is_gif_clip(url))
    }

    fn name(&self) -> String {
        match self {
            ViewItem::File { file, .. } => file.name.clone(),
            ViewItem::Web { url } => url::Url::parse(url).ok().and_then(|u| u.path_segments().and_then(|mut s| s.next_back().map(|s| s.to_string()))).filter(|s| !s.is_empty()).unwrap_or_else(|| url.clone()),
        }
    }
}

pub struct Viewer {
    pub items: Vec<ViewItem>,
    pub index: usize,
    pub zoom: f32,
    pub player: Option<Player>,
    pub error: Option<String>,
    /// Bumped each time another item shows, so a late video is not put on the wrong one.
    generation: u64,
    /// The video on its way, called off when something else shows or the viewer closes.
    coming: Option<tokio::task::AbortHandle>,
}

/// Counts over every viewer opened, not only within one: a video that was still coming when its
/// viewer closed must not start in the next.
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl Viewer {
    fn stop(&mut self) {
        if let Some(p) = self.player.take() {
            p.stop();
        }
        if let Some(c) = self.coming.take() {
            c.abort();
        }
    }
}

/// Each playing video's newest picture as gpui holds it.
#[derive(Default)]
pub struct Frames {
    held: HashMap<String, (u64, Arc<RenderImage>)>,
    /// Images to let go of at the next frame, when the window is at hand.
    retired: Vec<Arc<RenderImage>>,
}

impl Frames {
    /// The newest picture as gpui draws it. One taken out of the player is not copied on the way.
    pub(crate) fn image(&mut self, id: &str, picture: Option<nook_media::screen::Picture>) -> Option<Arc<RenderImage>> {
        let Some(picture) = picture else { return self.held.get(id).map(|h| h.1.clone()) };
        if let Some((seq, image)) = self.held.get(id) {
            if *seq == picture.seq {
                return Some(image.clone());
            }
        }
        let buffer = image::RgbaImage::from_raw(picture.width, picture.height, Arc::try_unwrap(picture.bgra).unwrap_or_else(|shared| shared.as_ref().clone()))?;
        let image = Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(buffer)]));
        if let Some((_, old)) = self.held.insert(id.to_string(), (picture.seq, image.clone())) {
            self.retired.push(old);
        }
        Some(image)
    }

    fn forget(&mut self, id: &str) {
        if let Some((_, old)) = self.held.remove(id) {
            self.retired.push(old);
        }
    }

    pub fn sweep(&mut self, window: &mut Window) {
        for old in self.retired.drain(..) {
            let _ = window.drop_image(old);
        }
    }
}

/// A clip in the chat: coming, or playing.
pub enum Clip {
    Loading,
    Playing(Player),
    Failed,
}

pub struct ClipState {
    pub clip: Clip,
    pub drawn: Instant,
}

static CLIPS_READY: Lazy<parking_lot::Mutex<Vec<(String, Option<Arc<Vec<u8>>>)>>> = Lazy::new(|| parking_lot::Mutex::new(Vec::new()));
static WAKE: OnceCell<async_channel::Sender<()>> = OnceCell::new();

/// A new frame of a video, for the window to draw: at most one waits.
pub fn frames() -> async_channel::Receiver<()> {
    let (tx, rx) = async_channel::bounded(1);
    let _ = WAKE.set(tx);
    rx
}

fn wake() {
    if let Some(tx) = WAKE.get() {
        let _ = tx.try_send(());
    }
}

pub(crate) fn waker() -> Option<Arc<dyn Fn() + Send + Sync>> {
    Some(Arc::new(wake))
}

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

impl NookApp {
    pub fn open_viewer(&mut self, items: Vec<ViewItem>, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if items.is_empty() {
            return;
        }
        if let Some(mut old) = self.viewer.take() {
            old.stop();
        }
        self.viewer = Some(Viewer { items, index: 0, zoom: 1.0, player: None, error: None, generation: 0, coming: None });
        // No bigger than the screen can show: each picture is sent to the graphics card whole.
        let scale = window.scale_factor();
        let across = window.display(cx).map(|d| f32::from(d.bounds().size.width) * scale).unwrap_or(2560.0);
        self.viewer_width = (across as u32).clamp(1280, 3840);
        self.show_item(index, cx);
        window.focus(&self.viewer_focus, cx);
        cx.notify();
    }

    pub fn close_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut v) = self.viewer.take() {
            v.stop();
        }
        self.frames.forget("viewer");
        crate::widgets::input::focus(&self.composer, window, cx);
        cx.notify();
    }

    fn show_item(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(v) = self.viewer.as_mut() else { return };
        v.stop();
        self.frames.forget("viewer");
        v.index = index.min(v.items.len() - 1);
        v.zoom = 1.0;
        v.error = None;
        v.generation = GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let item = v.items[v.index].clone();
        if !item.is_video() {
            return cx.notify();
        }
        let generation = v.generation;
        let most_width = self.viewer_width;
        let gif = item.is_gif();
        let work = nook_core::rt::spawn(async move {
            let watch = crate::transfers::watch(format!("view:{generation}"));
            match &item {
                ViewItem::File { server, room, file } => nook_core::files::open_file_with(server, room, &file.id, &file.key, file.size, file.chunk, watch.told()).await,
                ViewItem::Web { url } => nook_core::files::fetch_bytes_with(url, MOST_CLIP_BYTES, watch.told()).await,
            }
        });
        v.coming = Some(work.abort_handle());
        cx.spawn(async move |this, cx| {
            let got = work.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                let Some(v) = this.viewer.as_mut().filter(|v| v.generation == generation) else { return };
                v.coming = None;
                match got {
                    Ok(bytes) => {
                        let player = Player::open(Source::Bytes(Arc::new(bytes)), Options { sound: !gif, looping: gif, autoplay: true, most_width }, waker());
                        player.set_volume(this_volume());
                        v.player = Some(player);
                    }
                    Err(e) => v.error = Some(format!("Could not open the video: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn step_viewer(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(v) = self.viewer.as_ref() else { return };
        let n = v.items.len() as isize;
        if n < 2 {
            return;
        }
        let next = ((v.index as isize + by) % n + n) % n;
        self.show_item(next as usize, cx);
    }

    fn zoom_by(&mut self, factor: f32, cx: &mut Context<Self>) {
        if let Some(v) = self.viewer.as_mut() {
            v.zoom = (v.zoom * factor).clamp(1.0, MOST_ZOOM);
            cx.notify();
        }
    }

    pub fn viewer_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            "escape" => self.close_viewer(window, cx),
            "left" => self.step_viewer(-1, cx),
            "right" => self.step_viewer(1, cx),
            "space" => {
                if let Some(p) = self.viewer.as_ref().and_then(|v| v.player.clone()) {
                    p.toggle();
                    cx.notify();
                }
            }
            "+" | "=" => self.zoom_by(1.25, cx),
            "-" => self.zoom_by(0.8, cx),
            "0" => self.zoom_by(0.0, cx),
            _ => {}
        }
    }

    fn save_viewed(&mut self, cx: &mut Context<Self>) {
        let Some(item) = self.viewer.as_ref().map(|v| v.items[v.index].clone()) else { return };
        let name = item.name();
        match item {
            // No card in sight here to say how it goes: the folder opens with it instead.
            ViewItem::File { server, room, file } => {
                self.say(format!("Saving {}…", file.name), cx);
                self.download(&server, &room, &file, true, cx);
            }
            ViewItem::Web { url } => {
                let coming = nook_core::rt::spawn(async move { nook_core::files::fetch_bytes(&url, MOST_CLIP_BYTES).await });
                self.save_download(name, coming, cx);
            }
        }
    }

    pub fn render_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = theme(cx);
        let (item, index, count, zoom, player, error, generation) = {
            let v = self.viewer.as_ref()?;
            (v.items[v.index].clone(), v.index, v.items.len(), v.zoom, v.player.clone(), v.error.clone(), v.generation)
        };
        // While it comes, and when it did not: how far it is, or a way to try again.
        let coming = |words: &str, key: &str| {
            let along = crate::transfers::along(key);
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(12.))
                .text_color(gpui::white().opacity(0.8))
                .child(words.to_string())
                .children(along.map(|a| crate::widgets::progress(a.part(), gpui::white(), gpui::white().opacity(0.2)).w(px(280.))))
                .children(along.map(|a| div().text_size(px(13.)).child(a.words())))
        };
        let try_again = |why: String, cx: &mut Context<Self>| {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(14.))
                .text_color(gpui::white().opacity(0.8))
                .child(why)
                .child(crate::widgets::button("v-again", "Try again", crate::widgets::Kind::Secondary, cx).on_click(cx.listener(|this, _, _, cx| {
                    let Some((item, index)) = this.viewer.as_ref().map(|v| (v.items[v.index].clone(), v.index)) else { return };
                    match &item {
                        ViewItem::File { file, .. } => crate::media::again(&crate::media::file_key(file)),
                        ViewItem::Web { url } => crate::media::again(&crate::media::web_key(url)),
                    }
                    cx.stop_propagation();
                    this.show_item(index, cx);
                })))
        };
        let _ = window;
        let white = gpui::white();
        let tool = |id: &'static str, glyph: &'static str| {
            div()
                .id(id)
                .size(px(36.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .hover(|s| s.bg(gpui::white().opacity(0.12)))
                .child(icon(glyph, 18., gpui::white()))
        };
        let name = item.name();
        let bar = div()
            .flex_none()
            .h(px(56.))
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().flex_1().min_w_0().truncate().text_color(white).font_weight(FontWeight::SEMIBOLD).child(name))
            .when(count > 1, |d| d.child(div().px(px(8.)).text_size(px(13.)).text_color(white.opacity(0.7)).child(format!("{} of {count}", index + 1))))
            .child(tool("v-zoom-out", "zoom-out").tooltip(crate::emoji::gpui_tooltip("Zoom out")).on_click(cx.listener(|this, _, _, cx| this.zoom_by(0.8, cx))))
            .child(
                div()
                    .id("v-zoom-fit")
                    .w(px(56.))
                    .h(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|s| s.bg(gpui::white().opacity(0.12)))
                    .text_size(px(13.))
                    .text_color(white)
                    .child(if zoom <= 1.0 { "Fit".to_string() } else { format!("{}%", (zoom * 100.0).round()) })
                    .on_click(cx.listener(|this, _, _, cx| this.zoom_by(0.0, cx))),
            )
            .child(tool("v-zoom-in", "zoom-in").tooltip(crate::emoji::gpui_tooltip("Zoom in")).on_click(cx.listener(|this, _, _, cx| this.zoom_by(1.25, cx))))
            .child(div().w(px(1.)).h(px(22.)).mx(px(6.)).bg(white.opacity(0.2)))
            .child(tool("v-save", "download").tooltip(crate::emoji::gpui_tooltip("Save")).on_click(cx.listener(|this, _, _, cx| this.save_viewed(cx))))
            .child(tool("v-close", "close").tooltip(crate::emoji::gpui_tooltip("Close (Esc)")).on_click(cx.listener(|this, _, window, cx| this.close_viewer(window, cx))));

        // The room the picture has: the window, less the bars above and below.
        let viewport = window.viewport_size();
        let room_w = (f32::from(viewport.width) - 64.0).max(100.0);
        let room_h = (f32::from(viewport.height) - 64.0 - if item.is_video() && !item.is_gif() { 72.0 } else { 0.0 } - 32.0).max(100.0);
        // Its own size, made smaller only when it does not fit, never stretched; then the zoom.
        // A click on it stays on it: it pauses a video, and another plays it again.
        let pauses = player.clone().filter(|_| !item.is_gif());
        let view = cx.entity().downgrade();
        let sized = move |natural: Option<(u32, u32)>, element: gpui::Img| -> AnyElement {
            match natural {
                Some((w, h)) if w > 0 && h > 0 => {
                    let fit = (room_w / w as f32).min(room_h / h as f32).min(1.0);
                    let scale = fit * zoom;
                    div()
                        .id("viewer-shown")
                        .flex_none()
                        .when(pauses.is_some(), |d| d.cursor_pointer())
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            if let Some(p) = &pauses {
                                p.toggle();
                                let _ = view.update(cx, |_, cx| cx.notify());
                            }
                        })
                        .child(element.w(px(w as f32 * scale)).h(px(h as f32 * scale)).flex_none())
                        .into_any_element()
                }
                _ => element.size_full().object_fit(ObjectFit::Contain).into_any_element(),
            }
        };
        let shown: AnyElement = if item.is_video() {
            let picture = player.as_ref().and_then(|p| p.take_picture());
            match self.frames.image("viewer", picture) {
                Some(frame) => {
                    let size = frame.size(0);
                    sized(Some((size.width.0 as u32, size.height.0 as u32)), img(ImageSource::Render(frame)))
                }
                None => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(match error.clone().or_else(|| player.as_ref().and_then(|p| p.failed())) {
                        Some(why) => try_again(why, cx),
                        None => coming("Opening the video…", &format!("view:{generation}")),
                    })
                    .into_any_element(),
            }
        } else {
            let media = match &item {
                ViewItem::File { server, room, file } => crate::media::file(server, room, file),
                ViewItem::Web { url } => crate::media::web(url),
            };
            match media {
                Media::Ready(image) => {
                    let natural = crate::chat::image_size(&image);
                    sized(natural, img(image))
                }
                Media::Failed => div().size_full().flex().items_center().justify_center().child(try_again("Could not open the picture.".into(), cx)).into_any_element(),
                Media::Unreadable => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(14.))
                            .text_color(gpui::white().opacity(0.8))
                            .child("Nook can't show this kind of picture. Save it to open it in another app.")
                            .child(crate::widgets::button("v-save-it", "Save", crate::widgets::Kind::Secondary, cx).on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.save_viewed(cx);
                            }))),
                    )
                    .into_any_element(),
                Media::Loading => {
                    let key = match &item {
                        ViewItem::File { file, .. } => crate::media::file_key(file),
                        ViewItem::Web { url } => crate::media::web_key(url),
                    };
                    div().size_full().flex().items_center().justify_center().child(coming("Opening the picture…", &key)).into_any_element()
                }
            }
        };
        let stage = div()
            .id("viewer-stage")
            .flex_1()
            .min_h_0()
            .relative()
            .overflow_scroll()
            .on_scroll(cx.listener(|this, ev: &gpui::ScrollEvent, _, cx| {
                if ev.modifiers.control {
                    let dy = ev.delta.pixel_delta(px(20.)).y;
                    this.zoom_by(if dy > px(0.) { 1.15 } else { 0.87 }, cx);
                    cx.stop_propagation();
                }
            }))
            // A click beside the picture or video puts it away.
            .on_click(cx.listener(|this, _, window, cx| this.close_viewer(window, cx)))
            .child(div().min_w_full().min_h_full().p(px(16.)).flex().items_center().justify_center().child(shown))
            .when(count > 1, |d| {
                let arrow = |id: &'static str, glyph: &'static str| {
                    div()
                        .id(id)
                        .absolute()
                        .top(relative(0.5))
                        .mt(px(-24.))
                        .size(px(48.))
                        .rounded(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(gpui::black().opacity(0.5))
                        .cursor_pointer()
                        .hover(|s| s.bg(gpui::black().opacity(0.75)))
                        .child(icon(glyph, 22., gpui::white()))
                };
                d.child(arrow("v-last", "chevron-left").left(px(16.)).on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.step_viewer(-1, cx);
                })))
                .child(arrow("v-next", "chevron-right").right(px(16.)).on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.step_viewer(1, cx);
                })))
            });

        let mut overlay = div()
            .id("viewer")
            .track_focus(&self.viewer_focus)
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                this.viewer_key(&ev.keystroke.key, window, cx);
                cx.stop_propagation();
            }))
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .bg(gpui::black())
            .occlude()
            .child(bar)
            .child(stage);
        if let Some(p) = player.filter(|_| !item.is_gif()) {
            overlay = overlay.child(self.video_controls(&p, cx));
        }
        let _ = t;
        Some(overlay.into_any_element())
    }

    /// Play and pause, where it is, a bar to go anywhere in it, and how loud.
    fn video_controls(&mut self, p: &Player, cx: &mut Context<Self>) -> impl IntoElement {
        let white = gpui::white();
        let (at, long) = (p.position(), p.duration());
        let done = if long > 0.0 { (at / long).clamp(0.0, 1.0) as f32 } else { 0.0 };
        const SLOTS: usize = 120;
        let mut seek = div().flex_1().h(px(28.)).flex().items_center().cursor_pointer();
        for i in 0..SLOTS as u32 {
            let player = p.clone();
            let lit = (i as f32 + 0.5) / SLOTS as f32 <= done;
            let i = i as usize;
            seek = seek.child(
                div()
                    .id(("seek", i as u32))
                    .flex_1()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .child(div().w_full().h(px(5.)).bg(if lit { white } else { white.opacity(0.25) }))
                    .on_mouse_down(gpui::MouseButton::Left, move |_, _, _| player.seek(long * i as f64 / SLOTS as f64)),
            );
        }
        let volume = p.volume();
        let mut loud = div().w(px(100.)).h(px(28.)).flex().items_center().cursor_pointer();
        for i in 0..20u32 {
            let player = p.clone();
            let lit = (i as f32 + 0.5) / 20.0 <= volume;
            loud = loud.child(
                div()
                    .id(("vol", i))
                    .flex_1()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .child(div().w_full().h(px(5.)).bg(if lit { white } else { white.opacity(0.25) }))
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |_, _, _, cx| {
                        let v = (i as f32 + 1.0) / 20.0;
                        player.set_volume(v);
                        set_this_volume(v);
                        cx.notify();
                    })),
            );
        }
        let playing = p.playing();
        let toggle = p.clone();
        let mute = p.clone();
        div()
            .flex_none()
            .h(px(60.))
            .px(px(20.))
            .flex()
            .items_center()
            .gap(px(14.))
            .text_color(white)
            .child(
                div()
                    .id("v-play")
                    .size(px(40.))
                    .rounded(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(white.opacity(0.15))
                    .cursor_pointer()
                    .hover(|s| s.bg(gpui::white().opacity(0.25)))
                    .child(icon(if playing { "pause" } else { "play" }, 18., white))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        toggle.toggle();
                        cx.notify();
                    })),
            )
            .child(div().text_size(px(13.)).w(px(96.)).child(format!("{} / {}", clock(at), clock(long))))
            .child(seek)
            .child(
                div()
                    .id("v-mute")
                    .cursor_pointer()
                    .child(icon(if volume <= 0.0 { "mute" } else if volume < 0.5 { "volume-low" } else { "volume" }, 18., white))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let v = if mute.volume() > 0.0 { 0.0 } else { 1.0 };
                        mute.set_volume(v);
                        set_this_volume(v);
                        cx.notify();
                    })),
            )
            .child(loud)
    }

    /// A clip linked in a message, playing in its tile: silent and looping. None until it plays.
    pub fn clip_frame(&mut self, url: &str) -> (Option<Arc<RenderImage>>, bool) {
        let now = Instant::now();
        // Clips that came since the last frame start playing.
        for (key, bytes) in CLIPS_READY.lock().drain(..) {
            let clip = match bytes {
                Some(bytes) => Clip::Playing(Player::open(Source::Bytes(bytes), Options { sound: false, looping: true, autoplay: true, most_width: 480 }, waker())),
                None => Clip::Failed,
            };
            if let Some(state) = self.clips.get_mut(&key) {
                state.clip = clip;
            } else if let Clip::Playing(p) = clip {
                p.stop();
            }
        }
        let state = self.clips.entry(url.to_string()).or_insert_with(|| {
            let (key, address) = (url.to_string(), url.to_string());
            nook_core::rt::spawn(async move {
                let got = nook_core::files::fetch_bytes(&address, MOST_CLIP_BYTES).await.ok().map(Arc::new);
                CLIPS_READY.lock().push((key, got));
                wake();
            });
            ClipState { clip: Clip::Loading, drawn: now }
        });
        state.drawn = now;
        match &state.clip {
            Clip::Playing(p) => {
                let picture = p.take_picture();
                let failed = p.failed().is_some();
                (self.frames.image(&format!("clip:{url}"), picture), failed)
            }
            Clip::Failed => (None, true),
            Clip::Loading => (None, false),
        }
    }

    /// Clips scrolled away stop; the window lets go of old frames.
    pub fn sweep_videos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let idle: Vec<String> = self.clips.iter().filter(|(_, s)| now.duration_since(s.drawn) > CLIP_IDLE).map(|(k, _)| k.clone()).collect();
        for key in idle {
            if let Some(state) = self.clips.remove(&key) {
                if let Clip::Playing(p) = state.clip {
                    p.stop();
                }
            }
            self.frames.forget(&format!("clip:{key}"));
        }
        self.frames.sweep(window);
        crate::media::sweep(window, cx);
    }
}

/// How loud videos play, kept while the app runs.
static VOLUME: Lazy<parking_lot::Mutex<f32>> = Lazy::new(|| parking_lot::Mutex::new(1.0));

fn this_volume() -> f32 {
    *VOLUME.lock()
}

fn set_this_volume(v: f32) {
    *VOLUME.lock() = v;
}

/// The pictures and videos of one message, in order, for the viewer to step through.
pub fn items_of(server: &str, room: &str, files: &[Attachment], links: &[String]) -> Vec<ViewItem> {
    let mut out: Vec<ViewItem> = links.iter().map(|url| ViewItem::Web { url: url.clone() }).collect();
    out.extend(files.iter().filter(|f| f.is_image() || f.is_video()).map(|f| ViewItem::File { server: server.to_string(), room: room.to_string(), file: f.clone() }));
    out
}
