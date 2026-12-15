//! The GIF picker: what is popular, a search through the space's server, and the ones you
//! starred. A GIF goes into the chat as its link, which plays where it is.

use gpui::{div, img, prelude::*, px, AnyElement, Context, FontWeight, ImageSource, ObjectFit, SharedString, Window};
use nook_core::gifs::{self, Gif};

use crate::app::NookApp;
use crate::media::Media;
use crate::theme::theme;
use crate::widgets::icon;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GifView {
    All,
    Favourites,
}

/// The picker while it is open.
pub struct GifPicker {
    pub view: GifView,
    /// None while the server is asked.
    pub found: Option<Vec<Gif>>,
    /// Why nothing came, when nothing did.
    pub trouble: Option<String>,
    /// Which search this is: an older answer is thrown away.
    pub asked: u64,
}

impl NookApp {
    pub fn toggle_gifs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.gifs.is_some() {
            self.close_gifs(cx);
            return;
        }
        self.close_emoji(window, cx);
        self.gifs = Some(GifPicker { view: GifView::All, found: None, trouble: None, asked: 0 });
        self.gif_search.update(cx, |f, cx| f.clear(cx));
        let handle = self.gif_search.read(cx).focus_handle_ref().clone();
        window.focus(&handle, cx);
        self.find_gifs(cx);
    }

    pub fn close_gifs(&mut self, cx: &mut Context<Self>) {
        self.gifs = None;
        cx.notify();
    }

    /// Asks the server for what was typed, or what is popular.
    pub fn find_gifs(&mut self, cx: &mut Context<Self>) {
        let Some(picker) = self.gifs.as_mut() else { return };
        picker.asked += 1;
        let asked = picker.asked;
        if picker.view == GifView::Favourites {
            let starred = gifs::favourites();
            picker.trouble = starred.is_empty().then(|| "No favourites yet. Press the star on a GIF to keep it here.".to_string());
            picker.found = Some(starred);
            cx.notify();
            return;
        }
        picker.found = None;
        picker.trouble = None;
        let term = self.gif_search.read(cx).text().trim().to_string();
        let Some(space) = self.space() else { return };
        let server = space.server.clone();
        let asking = cx.background_executor().spawn({
            let term = term.clone();
            async move { nook_core::rt::block_on(async move { gifs::search(&server, &term).await }) }
        });
        cx.spawn(async move |this, cx| {
            // Typing goes on: only the search after a short pause goes to the server.
            let answer = asking.await;
            let _ = this.update(cx, |this, cx| {
                let Some(picker) = this.gifs.as_mut() else { return };
                if picker.asked != asked {
                    return;
                }
                match answer {
                    None => {
                        picker.found = Some(Vec::new());
                        picker.trouble = Some("GIF search is off on this space's server. Whoever runs it turns it on with a key.".into());
                    }
                    Some((found, from)) => {
                        if found.is_empty() {
                            picker.trouble = Some(if term.is_empty() { "Nothing came back. Type what to look for.".into() } else { format!("Nothing for \"{term}\" from {from}. Try other words.") });
                        }
                        picker.found = Some(found);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Sends a GIF to the conversation open, as its link.
    fn send_gif(&mut self, g: Gif, window: &mut Window, cx: &mut Context<Self>) {
        self.gifs = None;
        let Some(space) = self.space() else { return };
        let channel = self.channel_in(&space);
        let text = gifs::link(&g);
        if let Some(to) = channel.strip_prefix('@') {
            if space.write(|c| c.say_direct(to, &text, &[])).is_none() {
                self.say("They can't get direct messages here yet.", cx);
                return;
            }
        } else {
            let may = {
                let chat = space.chat.lock();
                chat.log.may_talk(&chat.me, &channel)
            };
            if !may {
                self.say("You can't write in this channel.", cx);
                return;
            }
            space.write(|c| c.say(&text, &channel, None, false, false, &[]));
        }
        let handle = self.composer.read(cx).focus_handle_ref().clone();
        window.focus(&handle, cx);
        cx.notify();
    }

    pub fn render_gif_panel(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picker = self.gifs.as_ref()?;
        let t = theme(cx);
        let view = picker.view;
        let found = picker.found.clone();
        let trouble = picker.trouble.clone();

        let mut grid = div().flex().flex_wrap().gap(px(6.)).p(px(10.));
        match &found {
            None => {
                for i in 0..8 {
                    grid = grid.child(div().id(SharedString::from(format!("gif-wait-{i}"))).w(px(176.)).h(px(120.)).rounded(px(10.)).bg(t.surface_2));
                }
            }
            Some(list) => {
                for (n, g) in list.iter().enumerate() {
                    grid = grid.child(self.gif_cell(n, g, cx));
                }
            }
        }

        let tab = |id: &'static str, label: &'static str, which: GifView| {
            let on = view == which;
            div()
                .id(id)
                .px(px(12.))
                .h(px(32.))
                .rounded(px(8.))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if on { t.text_primary } else { t.text_muted })
                .when(on, |d| d.bg(t.accent_soft))
                .hover(move |s| s.bg(t.hover()))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = this.gifs.as_mut() {
                        if p.view != which {
                            p.view = which;
                            this.find_gifs(cx);
                        }
                    }
                }))
        };

        Some(
            div()
                .id("gif-panel")
                .absolute()
                .bottom(px(96.))
                .right(px(24.))
                .w(px(392.))
                .h(px(460.))
                .flex()
                .flex_col()
                .rounded(px(16.))
                .bg(t.surface_1)
                .border_1()
                .border_color(t.border)
                .shadow_lg()
                .occlude()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_gifs(cx)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .px(px(10.))
                        .pt(px(10.))
                        .child(tab("gif-all", "All", GifView::All))
                        .child(tab("gif-stars", "Favourites", GifView::Favourites))
                        .child(div().flex_1())
                        .child(
                            div()
                                .id("gif-close")
                                .size(px(30.))
                                .rounded(px(8.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(t.hover()))
                                .tooltip(crate::emoji::gpui_tooltip("Close"))
                                .child(icon("close", 14., t.text_secondary))
                                .on_click(cx.listener(|this, _, _, cx| this.close_gifs(cx))),
                        ),
                )
                .child(div().p(px(10.)).child(crate::widgets::field_frame(true, cx).child(self.gif_search.clone())))
                .child(div().id("gif-grid").flex_1().min_h_0().overflow_y_scroll().child(grid))
                .children(trouble.map(|words| div().px(px(16.)).pb(px(12.)).text_size(px(12.)).text_color(t.text_muted).child(words)))
                .into_any_element(),
        )
    }

    fn gif_cell(&mut self, n: usize, g: &Gif, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let shown: AnyElement = if nook_core::pictures::is_clip(&g.preview) {
            match self.clip_frame(&g.preview).0 {
                Some(frame) => img(ImageSource::Render(frame)).size_full().object_fit(ObjectFit::Cover).into_any_element(),
                None => div().size_full().into_any_element(),
            }
        } else {
            match crate::media::web(&g.preview) {
                Media::Ready(image) => img(image).size_full().object_fit(ObjectFit::Cover).into_any_element(),
                _ => div().size_full().into_any_element(),
            }
        };
        let starred = gifs::is_favourite(g);
        let group = SharedString::from(format!("gif-{n}"));
        let (pick, star) = (g.clone(), g.clone());
        div()
            .id(group.clone())
            .group(group.clone())
            .relative()
            .w(px(176.))
            .h(px(120.))
            .rounded(px(10.))
            .overflow_hidden()
            .bg(t.surface_2)
            .cursor_pointer()
            .child(shown)
            .on_click(cx.listener(move |this, _, window, cx| this.send_gif(pick.clone(), window, cx)))
            .child(
                div()
                    .id(SharedString::from(format!("gif-star-{n}")))
                    .absolute()
                    .top(px(6.))
                    .right(px(6.))
                    .size(px(28.))
                    .rounded(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui::black().opacity(0.55))
                    .opacity(if starred { 1.0 } else { 0.0 })
                    .group_hover(group, |s| s.opacity(1.0))
                    .tooltip(crate::emoji::gpui_tooltip(if starred { "Take out of favourites" } else { "Add to favourites" }))
                    .child(icon("star", 15., if starred { gpui::rgb(0xF5C542).into() } else { gpui::white() }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        gifs::toggle_favourite(&star);
                        // Taken out while looking at the favourites: it goes from the list at once.
                        if this.gifs.as_ref().is_some_and(|p| p.view == GifView::Favourites) {
                            this.find_gifs(cx);
                        }
                        cx.notify();
                    })),
            )
            .into_any_element()
    }
}
