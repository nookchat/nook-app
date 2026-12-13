//! The tour somebody new takes before they pick a name, as the web app gives it: what Nook is,
//! what it does, how it keeps what they write, and how to start. Skip goes straight to the name.

use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, Hsla, SharedString, Window};

use crate::app::NookApp;
use crate::theme::{theme, Theme, DISPLAY};
use crate::widgets::{button, ghost, icon, Kind};

struct Slide {
    title: &'static str,
    text: &'static str,
}

const SLIDES: [Slide; 4] = [
    Slide { title: "Private spaces for your group", text: "Chat in channels, talk in voice, and share your screen, in a space that only its members can read." },
    Slide { title: "Talk and share your screen", text: "Write in a channel, hop into voice, turn on your camera, or share your screen so everybody watches together." },
    Slide {
        title: "Encrypted on your device",
        text: "Your device encrypts what you write before it leaves. Spaces live on Nook servers that anybody can run, and a server cannot read them.",
    },
    Slide { title: "Getting started", text: "Three small steps, and you are talking." },
];

fn tone(which: u8) -> Hsla {
    match which {
        0 => gpui::hsla(18. / 360., 0.85, 0.62, 1.0),
        1 => gpui::hsla(205. / 360., 0.6, 0.55, 1.0),
        _ => gpui::hsla(150. / 360., 0.45, 0.5, 1.0),
    }
}

fn face(letter: &'static str, which: u8, talking: bool, size: f32, t: &Theme) -> impl IntoElement {
    div()
        .size(px(size))
        .flex_none()
        .rounded(px(size / 2.))
        .bg(tone(which))
        .border_2()
        .border_color(if talking { t.good() } else { gpui::transparent_black() })
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size * 0.42))
        .font_weight(FontWeight::BOLD)
        .text_color(gpui::white())
        .child(letter)
}

/// A space, drawn small: its channels, somebody talking in voice, and a conversation.
fn space_scene(t: &Theme, little_ghost: AnyElement) -> AnyElement {
    let channel = |glyph: &'static str, name: &'static str, on: bool| {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(6.))
            .text_size(px(12.))
            .when(on, |d| d.bg(t.accent).text_color(t.on_accent))
            .when(!on, |d| d.text_color(t.text_secondary))
            .child(icon(glyph, 12., if on { t.on_accent } else { t.text_muted }))
            .child(name)
    };
    let row = |letter: &'static str, which: u8, name: &'static str, words: &'static str| {
        div()
            .flex()
            .gap(px(8.))
            .child(face(letter, which, false, 26., t))
            .child(div().flex().flex_col().text_size(px(12.)).child(div().font_weight(FontWeight::BOLD).child(name)).child(div().text_color(t.text_secondary).child(words)))
    };
    div()
        .w(px(400.))
        .h(px(214.))
        .line_height(px(17.))
        .flex()
        .rounded(px(14.))
        .border_1()
        .border_color(t.border)
        .bg(t.surface_1)
        .overflow_hidden()
        .child(
            div()
                .w(px(130.))
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(3.))
                .p(px(10.))
                // Overflow does not cut to the corners: the pane rounds its own.
                .rounded_l(px(13.))
                .bg(t.surface_2)
                .child(div().pb(px(4.)).text_size(px(13.)).font_weight(FontWeight::BOLD).child("Game night"))
                .child(channel("hash", "general", true))
                .child(channel("hash", "clips", false))
                .child(channel("volume", "lounge", false))
                .child(div().flex().gap(px(4.)).pl(px(22.)).child(face("M", 0, true, 20., t)).child(face("L", 1, false, 20., t)))
                .child(div().mt_auto().child(little_ghost)),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(10.))
                .p(px(12.))
                .child(div().flex().items_center().gap(px(4.)).text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(t.text_secondary).child(icon("hash", 12., t.text_muted)).child("general"))
                .child(row("M", 0, "Maya", "anyone up for a game tonight?"))
                .child(row("L", 1, "Leo", "in! I’ll share my screen"))
                .child(row("S", 2, "Sam", "see you in the lounge")),
        )
        .into_any_element()
}

/// What a space has, a tile each.
fn feature_scene(t: &Theme) -> AnyElement {
    let tiles: [(&'static str, &'static str); 6] = [("hash", "Channels"), ("mic", "Voice"), ("monitor", "Screen share"), ("video", "Camera"), ("phone", "Calls"), ("whiteboard", "Boards")];
    let mut grid = div().w(px(400.)).flex().flex_wrap().gap(px(10.)).justify_center();
    for (glyph, label) in tiles {
        grid = grid.child(
            div()
                .w(px(120.))
                .h(px(90.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .rounded(px(14.))
                .border_1()
                .border_color(t.border)
                .bg(t.surface_1)
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(div().size(px(38.)).rounded(px(12.)).bg(t.accent_soft).flex().items_center().justify_center().child(icon(glyph, 20., t.accent_text)))
                .child(label),
        );
    }
    grid.into_any_element()
}

/// A message sealed on your device, kept by a server that cannot read it, and opened by a friend.
fn seal_scene(t: &Theme) -> AnyElement {
    let end = |glyph: &'static str, who: &'static str, words: &'static str, sealed: bool| {
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .w(px(96.))
            .child(div().size(px(44.)).rounded(px(14.)).bg(t.surface_2).flex().items_center().justify_center().child(icon(glyph, 20., t.text_secondary)))
            .child(
                div()
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(10.))
                    .text_size(px(12.))
                    .when(sealed, |d| d.bg(t.surface_2).text_color(t.text_muted))
                    .when(!sealed, |d| d.bg(t.accent).text_color(t.on_accent))
                    .child(words),
            )
            .child(div().text_size(px(11.)).text_color(t.text_muted).child(who))
    };
    let wire = || {
        div()
            .flex_1()
            .h(px(44.))
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .child(div().absolute().left_0().right_0().top(px(21.)).h(px(2.)).bg(t.border))
            .child(div().size(px(22.)).rounded(px(11.)).bg(t.surface_1).border_1().border_color(t.border).flex().items_center().justify_center().child(icon("lock", 12., t.good())))
    };
    div()
        .w(px(420.))
        .flex()
        .items_start()
        .child(end("device", "You", "hi Maya", false))
        .child(wire())
        .child(end("server", "A Nook server", "••••••", true))
        .child(wire())
        .child(end("device", "Maya", "hi Maya", false))
        .into_any_element()
}

/// The three steps to a first conversation.
fn start_scene(t: &Theme) -> AnyElement {
    let step = |glyph: &'static str, title: &'static str, about: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .p(px(12.))
            .rounded(px(12.))
            .border_1()
            .border_color(t.border)
            .bg(t.surface_1)
            .child(div().size(px(36.)).flex_none().rounded(px(10.)).bg(t.accent_soft).flex().items_center().justify_center().child(icon(glyph, 18., t.accent_text)))
            .child(div().flex().flex_col().text_size(px(13.)).child(div().font_weight(FontWeight::BOLD).child(title)).child(div().text_color(t.text_secondary).child(about)))
    };
    div()
        .w(px(380.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(step("user", "Pick a name", "And a picture, if you like."))
        .child(step("enter", "Join or make a space", "Open a friend’s invite, or add a server."))
        .child(step("user-plus", "Invite your group", "Send an invite link or its QR code."))
        .into_any_element()
}

impl NookApp {
    pub fn tour_go(&mut self, to: usize, cx: &mut Context<Self>) {
        self.tour_at = Some(to.min(SLIDES.len() - 1));
        cx.notify();
    }

    /// The tour is over: on to the name.
    pub fn tour_done(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tour_at = None;
        crate::widgets::input::focus(&self.welcome_name, window, cx);
        cx.notify();
    }

    pub fn render_tour(&mut self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let slide = &SLIDES[at];
        let last = at == SLIDES.len() - 1;
        let scene = match at {
            0 => space_scene(&t, ghost(36., cx).into_any_element()),
            1 => feature_scene(&t),
            2 => seal_scene(&t),
            _ => start_scene(&t),
        };
        let mut dots = div().flex().gap(px(8.));
        for i in 0..SLIDES.len() {
            let on = i == at;
            dots = dots.child(
                div()
                    .id(SharedString::from(format!("tour-dot-{i}")))
                    .w(px(if on { 22. } else { 8. }))
                    .h(px(8.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .bg(if on { t.accent } else { t.border_strong })
                    .on_click(cx.listener(move |this, _, _, cx| this.tour_go(i, cx))),
            );
        }
        let back = if at == 0 {
            button("tour-account", "I have an account", Kind::Ghost, cx).on_click(cx.listener(|this, _, window, cx| {
                this.tour_at = None;
                this.has_account = true;
                this.error = None;
                crate::widgets::input::focus(&this.link_input, window, cx);
                cx.notify();
            }))
        } else {
            button("tour-back", "Back", Kind::Ghost, cx).on_click(cx.listener(move |this, _, _, cx| this.tour_go(at - 1, cx)))
        };
        let next = button("tour-next", if last { "Let’s go" } else { "Next" }, Kind::Accent, cx).on_click(cx.listener(move |this, _, window, cx| {
            if last {
                this.tour_done(window, cx);
            } else {
                this.tour_go(at + 1, cx);
            }
        }));
        div()
            .id("tour")
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(24.))
            .p(px(32.))
            .bg(t.surface_0)
            .when(!last, |d| {
                d.child(div().absolute().top(px(16.)).right(px(20.)).child(button("tour-skip", "Skip", Kind::Ghost, cx).on_click(cx.listener(|this, _, window, cx| this.tour_done(window, cx)))))
            })
            .child(div().h(px(220.)).flex().items_center().justify_center().child(scene))
            .child(div().max_w(px(520.)).text_center().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(30.)).line_height(px(36.)).child(slide.title))
            .child(div().max_w(px(480.)).text_center().text_size(px(15.)).line_height(px(22.)).text_color(t.text_secondary).child(slide.text))
            .child(div().w(px(480.)).flex().items_center().justify_between().child(back).child(dots).child(next))
            .into_any_element()
    }
}
