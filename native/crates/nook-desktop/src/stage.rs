//! The stage: screens you watch, and your own while you share it, above the chat.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{div, img, prelude::*, px, relative, AnyElement, Context, FontWeight, ImageSource, ObjectFit, RenderImage, SharedString, Window};
use nook_core::space::Space;
use nook_media::screen::Picture;

use crate::app::NookApp;
use crate::theme::theme;
use crate::widgets::icon;

/// Each screen's last picture as gpui holds it, so it is only made again when a new one comes.
#[derive(Default)]
pub struct Shown {
    held: HashMap<String, (u64, Arc<RenderImage>)>,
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
    /// The screens on show in this space, or None when there are none.
    pub fn render_stage(&mut self, space: &Arc<Space>, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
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
        if tiles.is_empty() {
            return None;
        }
        let mut stage = div().flex_none().h(relative(0.48)).min_h(px(200.)).mx(px(12.)).mt(px(10.)).mb(px(8.)).flex().gap(px(8.));
        for (id, name, mine) in tiles {
            let image = self.stage.image(&id, screens.picture(&id), window);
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
            let close_id = id.clone();
            let screens_for_close = screens.clone();
            stage = stage.child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .rounded(px(12.))
                    .overflow_hidden()
                    .bg(gpui::black())
                    .border_1()
                    .border_color(t.border)
                    .child(picture)
                    .child(
                        div()
                            .absolute()
                            .top(px(10.))
                            .left(px(10.))
                            .px(px(10.))
                            .py(px(4.))
                            .rounded(px(999.))
                            .bg(gpui::black().opacity(0.6))
                            .text_color(gpui::white())
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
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
                    ),
            );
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
