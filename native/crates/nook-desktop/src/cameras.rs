//! Cameras in a voice channel, as the web app shows them: a strip of tiles above the chat, one for
//! each camera on in your channel, yours first.

use std::sync::Arc;

use gpui::{div, img, prelude::*, px, AnyElement, Context, ImageSource, ObjectFit, SharedString, Window};
use nook_core::space::Space;

use crate::app::NookApp;
use crate::theme::theme;

#[derive(Default)]
pub struct Cameras {
    pub shown: crate::stage::Shown,
    pub starting: bool,
}

impl NookApp {
    pub fn toggle_camera(&mut self, space: Arc<Space>, cx: &mut Context<Self>) {
        if self.cameras.starting {
            return;
        }
        let Some(voice) = nook_media::voice::voice_of(&space.room.id) else { return };
        let on = !nook_media::camera::on();
        self.cameras.starting = on;
        cx.notify();
        let work = cx.background_executor().spawn(async move { voice.set_camera(on) });
        cx.spawn(async move |this, cx| {
            let done = work.await;
            let _ = this.update(cx, |this, cx| {
                this.cameras.starting = false;
                if let Err(err) = done {
                    this.say(err, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn render_cameras(&mut self, space: &Arc<Space>, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let voice = nook_media::voice::voice_of(&space.room.id)?;
        nook_core::space::VoiceLink::channel(&*voice)?;
        let t = theme(cx);
        let mut tiles: Vec<(String, String, Option<nook_media::screen::Picture>)> = Vec::new();
        if nook_media::camera::on() {
            tiles.push((space.self_id.clone(), "You".into(), nook_media::camera::preview()));
        }
        let peers = space.peers();
        for id in voice.filming() {
            let name = peers.iter().find(|p| p.id == id).map(|p| p.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Someone".into());
            let picture = voice.camera_of(&id);
            tiles.push((id, name, picture));
        }
        let ids: Vec<String> = tiles.iter().map(|(id, _, _)| id.clone()).collect();
        self.cameras.shown.keep_only(&ids, window);
        if tiles.is_empty() {
            return None;
        }
        let mut strip = div().id("cameras").flex_none().flex().gap(px(8.)).mx(px(12.)).mt(px(10.)).overflow_x_scroll();
        for (id, name, picture) in tiles {
            let image = self.cameras.shown.image(&id, picture, window);
            let shown: AnyElement = match image {
                Some(image) => img(ImageSource::Render(image)).size_full().object_fit(ObjectFit::Cover).into_any_element(),
                None => div().size_full().flex().items_center().justify_center().text_size(px(13.)).text_color(gpui::white().opacity(0.7)).child("Connecting…").into_any_element(),
            };
            strip = strip.child(
                div()
                    .id(SharedString::from(format!("camera-{id}")))
                    .relative()
                    .flex_none()
                    .w(px(256.))
                    .h(px(144.))
                    .rounded(px(12.))
                    .overflow_hidden()
                    .bg(gpui::black())
                    .border_1()
                    .border_color(t.border)
                    .child(shown)
                    .child(
                        div()
                            .absolute()
                            .left(px(8.))
                            .bottom(px(8.))
                            .max_w(px(220.))
                            .truncate()
                            .px(px(8.))
                            .py(px(2.))
                            .rounded(px(6.))
                            .bg(gpui::black().opacity(0.6))
                            .text_size(px(12.))
                            .text_color(gpui::white())
                            .child(name),
                    ),
            );
        }
        Some(strip.into_any_element())
    }
}
