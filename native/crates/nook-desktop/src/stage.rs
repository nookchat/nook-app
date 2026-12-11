//! The stage: screens you watch, and your own while you share it, above the chat.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{div, img, prelude::*, px, relative, AnyElement, Context, FontWeight, ImageSource, ObjectFit, RenderImage, SharedString, Window};
use nook_core::space::Space;
use nook_media::screen::{Picture, StreamStats};

use crate::app::NookApp;
use crate::theme::theme;
use crate::widgets::icon;

/// Each screen's last picture as gpui holds it, so it is only made again when a new one comes.
#[derive(Default)]
pub struct Shown {
    held: HashMap<String, (u64, Arc<RenderImage>)>,
    /// How far each screen is zoomed in: 1 fits it in its tile.
    pub zoom: HashMap<String, f32>,
    /// The one screen given the whole stage, the others hidden.
    pub focus: Option<String>,
    /// The stage over the whole window.
    pub full: bool,
    /// Each stream's sound, 0 to 1, when not as it came.
    pub volume: HashMap<String, f32>,
    /// The numbers of each stream on show: size, pictures a second, kilobits.
    pub stats: bool,
}

const MOST_ZOOM: f32 = 4.0;

/// A stream's speed in words: 850 kb/s, or 2.4 Mb/s.
pub fn kbps_words(kbps: f32) -> String {
    if kbps >= 1000.0 {
        format!("{:.1} Mb/s", kbps / 1000.0)
    } else {
        format!("{:.0} kb/s", kbps)
    }
}

/// The short line on a stream's tag: 1080p · 30 fps · 2.4 Mb/s.
pub fn stats_words(s: &StreamStats) -> String {
    if s.height == 0 {
        return String::new();
    }
    format!("{}p · {:.0} fps · {}", s.width.min(s.height), s.fps, kbps_words(s.kbps))
}

fn to_image(picture: &Picture) -> Option<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(picture.width, picture.height, picture.bgra.as_ref().clone())?;
    Some(Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(buffer)])))
}

impl Shown {
    /// The image for a screen: the one held, or a new one when the picture changed. The old one
    /// leaves the window's store of images, or each frame would stay there.
    pub fn image(&mut self, id: &str, picture: Option<Picture>, window: &mut Window) -> Option<Arc<RenderImage>> {
        let picture = picture?;
        if let Some((seq, image)) = self.held.get(id) {
            if *seq == picture.seq {
                return Some(image.clone());
            }
        }
        let image = to_image(&picture)?;
        if let Some((_, old)) = self.held.insert(id.to_string(), (picture.seq, image.clone())) {
            let _ = window.drop_image(old);
        }
        Some(image)
    }

    /// Lets go of the screens no longer shown.
    pub fn keep_only(&mut self, ids: &[String], window: &mut Window) {
        let gone: Vec<String> = self.held.keys().filter(|k| !ids.contains(k)).cloned().collect();
        for id in gone {
            if let Some((_, old)) = self.held.remove(&id) {
                let _ = window.drop_image(old);
            }
        }
    }
}

impl NookApp {
    /// The screens on show in this space, or None when there are none. In full window the stage
    /// is drawn over everything from the window's root, and not here.
    pub fn render_stage(&mut self, space: &Arc<Space>, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.stage.full {
            return None;
        }
        self.stage_body(space, false, window, cx)
    }

    /// The stage over the whole window, when it is in full window.
    pub fn render_full_stage(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.stage.full {
            return None;
        }
        let shown = self.space().and_then(|space| self.stage_body(&space, true, window, cx));
        if shown.is_none() {
            // Nothing left to show: back to the window as it was.
            self.leave_full_stage(window);
        }
        shown
    }

    pub fn leave_full_stage(&mut self, window: &mut Window) {
        self.stage.full = false;
        if window.is_fullscreen() {
            window.toggle_fullscreen();
        }
    }

    fn stage_zoom_by(&mut self, id: &str, factor: f32, cx: &mut Context<Self>) {
        let zoom = self.stage.zoom.get(id).copied().unwrap_or(1.0);
        let zoom = if factor == 0.0 { 1.0 } else { (zoom * factor).clamp(1.0, MOST_ZOOM) };
        if zoom <= 1.0 {
            self.stage.zoom.remove(id);
        } else {
            self.stage.zoom.insert(id.to_string(), zoom);
        }
        cx.notify();
    }

    fn set_stream_volume(&mut self, id: &str, volume: f32, cx: &mut Context<Self>) {
        let volume = volume.clamp(0.0, 1.0);
        if (volume - 1.0).abs() < 0.001 {
            self.stage.volume.remove(id);
        } else {
            self.stage.volume.insert(id.to_string(), volume);
        }
        if let Some(engine) = nook_media::audio::running() {
            engine.set_volume(&format!("screen:{id}"), volume);
        }
        cx.notify();
    }

    fn stage_body(&mut self, space: &Arc<Space>, full: bool, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = theme(cx);
        let voice = nook_media::voice::voice_of(&space.room.id)?;
        let screens = voice.screens.clone();
        let mut tiles: Vec<(String, String, bool)> = screens
            .watching()
            .into_iter()
            .map(|id| {
                let name = space.peers().into_iter().find(|p| p.id == id).map(|p| p.name).filter(|n| !n.is_empty()).unwrap_or_else(|| "A shared screen".into());
                (id, name, false)
            })
            .collect();
        if screens.sharing() {
            let watching = screens.watcher_count();
            tiles.insert(0, (space.self_id.clone(), if watching > 0 { format!("Your screen · {watching} watching") } else { "Your screen".into() }, true));
        }
        let ids: Vec<String> = tiles.iter().map(|(id, _, _)| id.clone()).collect();
        self.stage.keep_only(&ids, window);
        self.stage.zoom.retain(|k, _| ids.contains(k));
        if self.stage.focus.as_ref().is_some_and(|f| !ids.contains(f)) {
            self.stage.focus = None;
        }
        if tiles.is_empty() {
            return None;
        }
        // The sound of a stream starts again as it came: keep each one where it was put.
        if let Some(engine) = nook_media::audio::running() {
            for (id, volume) in &self.stage.volume {
                engine.set_volume(&format!("screen:{id}"), *volume);
            }
        }
        let many = tiles.len() > 1;
        if let Some(focus) = self.stage.focus.clone() {
            tiles.retain(|(id, _, _)| *id == focus);
        }
        let mut stage = if full {
            div().id("stage-full").absolute().inset_0().p(px(10.)).flex().gap(px(8.)).bg(gpui::black()).occlude()
        } else {
            div().id("stage").flex_none().h(relative(0.48)).min_h(px(200.)).mx(px(12.)).mt(px(10.)).mb(px(8.)).flex().gap(px(8.))
        };
        for (id, name, mine) in tiles {
            let image = self.stage.image(&id, screens.picture(&id), window);
            let zoom = self.stage.zoom.get(&id).copied().unwrap_or(1.0);
            let picture: AnyElement = match image {
                Some(image) => img(ImageSource::Render(image)).size_full().object_fit(ObjectFit::Contain).into_any_element(),
                None => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(14.))
                    .text_color(gpui::white().opacity(0.7))
                    .child(if mine { "Starting…" } else { "Connecting…" })
                    .into_any_element(),
            };
            // What the stream is doing, for its tag and for the numbers.
            let (stats, detail) = if mine {
                let (out, (cw, ch)) = screens.own_stats();
                let watching = screens.watcher_count();
                let mut lines = Vec::new();
                if watching > 0 && out.height > 0 {
                    lines.push(format!("Sending {}x{} · {:.0} fps · {}", out.width, out.height, out.fps, kbps_words(out.kbps)));
                } else {
                    lines.push("Nobody is watching yet, so nothing is sent.".to_string());
                }
                if cw > 0 {
                    lines.push(format!("Captured at {cw}x{ch}"));
                }
                (if watching > 0 { out } else { StreamStats::default() }, lines)
            } else {
                let s = screens.stats(&id).unwrap_or_default();
                let lines = if s.height > 0 { vec![format!("{}x{} · {:.0} fps · {}", s.width, s.height, s.fps, kbps_words(s.kbps))] } else { vec!["Waiting for the first picture".to_string()] };
                (s, lines)
            };
            let short = stats_words(&stats);
            let tag = if short.is_empty() { name.clone() } else { format!("{name} · {short}") };

            let key = id.clone();
            let scroll_key = id.clone();
            let shown = div()
                .id(SharedString::from(format!("stage-pic-{id}")))
                .size_full()
                .overflow_scroll()
                .on_scroll(cx.listener(move |this, ev: &gpui::ScrollEvent, _, cx| {
                    if ev.modifiers.control {
                        let dy = ev.delta.pixel_delta(px(20.)).y;
                        this.stage_zoom_by(&scroll_key, if dy > px(0.) { 1.15 } else { 0.87 }, cx);
                        cx.stop_propagation();
                    }
                }))
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    // Two clicks on the picture: in or out of full window.
                    if ev.click_count() == 2 {
                        if this.stage.full {
                            this.leave_full_stage(window);
                        } else {
                            this.stage.full = true;
                        }
                        cx.notify();
                    }
                }))
                .child(div().w(relative(zoom)).h(relative(zoom)).child(picture));

            let tool = |name: String, glyph: &'static str, on: bool| {
                div()
                    .id(SharedString::from(name))
                    .size(px(30.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(on, |d| d.bg(gpui::white().opacity(0.2)))
                    .hover(|s| s.bg(gpui::white().opacity(0.15)))
                    .child(icon(glyph, 16., gpui::white()))
            };
            let divider = || div().w(px(1.)).h(px(18.)).mx(px(4.)).bg(gpui::white().opacity(0.25));
            let group = SharedString::from(format!("tile-{id}"));

            let mut controls = div()
                .absolute()
                .bottom(px(10.))
                .left(px(0.))
                .right(px(0.))
                .flex()
                .justify_center()
                .opacity(if full { 1.0 } else { 0.0 })
                .group_hover(group.clone(), |s| s.opacity(1.0));
            let mut bar = div().flex().items_center().gap(px(2.)).px(px(6.)).py(px(4.)).rounded(px(10.)).bg(gpui::black().opacity(0.7)).text_color(gpui::white()).text_size(px(12.));
            if !mine {
                let volume = self.stage.volume.get(&id).copied().unwrap_or(1.0);
                let k = id.clone();
                bar = bar.child(tool(format!("stage-mute-{id}"), if volume <= 0.0 { "mute" } else if volume < 0.5 { "volume-low" } else { "volume" }, false).on_click(cx.listener(move |this, _, _, cx| {
                    let now = this.stage.volume.get(&k).copied().unwrap_or(1.0);
                    this.set_stream_volume(&k, if now > 0.0 { 0.0 } else { 1.0 }, cx);
                })));
                let mut slots = div().flex().items_center().h(px(30.)).mr(px(4.));
                for i in 0..10u32 {
                    let k = id.clone();
                    let level = (i + 1) as f32 / 10.0;
                    slots = slots.child(
                        div()
                            .id(SharedString::from(format!("stage-vol-{id}-{i}")))
                            .w(px(7.))
                            .h(px(30.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .child(div().w_full().h(px(4.)).bg(if level <= volume + 0.001 { gpui::white() } else { gpui::white().opacity(0.25) }))
                            .on_click(cx.listener(move |this, _, _, cx| this.set_stream_volume(&k, level, cx))),
                    );
                }
                bar = bar.child(slots).child(divider());
            }
            let (k1, k2, k3) = (id.clone(), id.clone(), id.clone());
            bar = bar
                .child(tool(format!("stage-zoom-out-{id}"), "zoom-out", false).on_click(cx.listener(move |this, _, _, cx| this.stage_zoom_by(&k1, 0.8, cx))))
                .child(
                    div()
                        .id(SharedString::from(format!("stage-fit-{id}")))
                        .min_w(px(44.))
                        .h(px(30.))
                        .px(px(4.))
                        .rounded(px(7.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(gpui::white().opacity(0.15)))
                        .child(if zoom <= 1.0 { "Fit".to_string() } else { format!("{:.0}%", zoom * 100.0) })
                        .on_click(cx.listener(move |this, _, _, cx| this.stage_zoom_by(&k2, 0.0, cx))),
                )
                .child(tool(format!("stage-zoom-in-{id}"), "zoom-in", false).on_click(cx.listener(move |this, _, _, cx| this.stage_zoom_by(&k3, 1.25, cx))))
                .child(divider())
                .child(tool(format!("stage-stats-{id}"), "signal", self.stage.stats).on_click(cx.listener(|this, _, _, cx| {
                    this.stage.stats = !this.stage.stats;
                    cx.notify();
                })));
            if many {
                let k = id.clone();
                let focused = self.stage.focus.as_deref() == Some(id.as_str());
                bar = bar.child(tool(format!("stage-focus-{id}"), if focused { "collapse" } else { "expand" }, focused).on_click(cx.listener(move |this, _, _, cx| {
                    this.stage.focus = if this.stage.focus.as_deref() == Some(k.as_str()) { None } else { Some(k.clone()) };
                    cx.notify();
                })));
            }
            bar = bar
                .child(tool(format!("stage-window-{id}"), "window", full).on_click(cx.listener(|this, _, window, cx| {
                    if this.stage.full {
                        this.leave_full_stage(window);
                    } else {
                        this.stage.full = true;
                    }
                    cx.notify();
                })))
                .child(tool(format!("stage-fullscreen-{id}"), "monitor", window.is_fullscreen()).on_click(cx.listener(|this, _, window, cx| {
                    if window.is_fullscreen() {
                        this.leave_full_stage(window);
                    } else {
                        this.stage.full = true;
                        window.toggle_fullscreen();
                    }
                    cx.notify();
                })));
            controls = controls.child(bar);

            let close_id = key.clone();
            let screens_for_close = screens.clone();
            let mut tile = div()
                .id(SharedString::from(format!("stage-tile-{id}")))
                .group(group)
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .rounded(px(12.))
                .overflow_hidden()
                .bg(gpui::black())
                .border_1()
                .border_color(t.border)
                .child(shown)
                .child(
                    div()
                        .absolute()
                        .top(px(10.))
                        .left(px(10.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .px(px(10.))
                                .py(px(4.))
                                .rounded(px(999.))
                                .bg(gpui::black().opacity(0.6))
                                .text_color(gpui::white())
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tag),
                        )
                        .when(self.stage.stats, |d| {
                            d.child(
                                div()
                                    .px(px(10.))
                                    .py(px(6.))
                                    .rounded(px(8.))
                                    .bg(gpui::black().opacity(0.6))
                                    .text_color(gpui::white().opacity(0.85))
                                    .text_size(px(12.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .children(detail.into_iter().map(|line| div().child(line))),
                            )
                        }),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("stage-close-{id}")))
                        .absolute()
                        .top(px(8.))
                        .right(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(10.))
                        .h(px(30.))
                        .rounded(px(8.))
                        .bg(if mine { t.danger } else { gpui::black().opacity(0.6) })
                        .text_color(gpui::white())
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.85))
                        .child(icon(if mine { "stop" } else { "close" }, 14., gpui::white()))
                        .child(if mine { "Stop sharing" } else { "Stop watching" })
                        .on_click(cx.listener(move |_, _, _, cx| {
                            if mine {
                                screens_for_close.stop_sharing();
                            } else {
                                screens_for_close.stop_watching(&close_id);
                            }
                            cx.notify();
                        })),
                );
            tile = tile.child(controls);
            stage = stage.child(tile);
        }
        Some(stage.into_any_element())
    }

    /// Shares a screen or window here: Windows asks which.
    pub fn toggle_share(&mut self, space: Arc<Space>, cx: &mut Context<Self>) {
        let Some(voice) = nook_media::voice::voice_of(&space.room.id) else { return };
        if voice.screens.sharing() {
            voice.screens.stop_sharing();
            cx.notify();
            return;
        }
        let channel = nook_core::space::VoiceLink::channel(&*voice);
        let screens = voice.screens.clone();
        let picking = cx.background_executor().spawn(async move { screens.share(channel) });
        cx.spawn(async move |this, cx| {
            let result = picking.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(err) = result {
                    this.say(err, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_in_words() {
        assert_eq!(kbps_words(850.0), "850 kb/s");
        assert_eq!(kbps_words(2400.0), "2.4 Mb/s");
        let s = StreamStats { width: 1920, height: 1080, fps: 29.6, kbps: 2400.0 };
        assert_eq!(stats_words(&s), "1080p · 30 fps · 2.4 Mb/s");
        assert_eq!(stats_words(&StreamStats::default()), "");
    }
}
