//! The space's settings and each channel's, as the other apps have them: its name and picture,
//! its channels and their rules, its members and levels, who was removed, webhooks, and clearing
//! or deleting it. Each tab shows only to a level that may use it.

use std::sync::Arc;

use gpui::{div, prelude::*, px, AnyElement, ClipboardItem, Context, Entity, FontWeight, SharedString, Window};
use nook_core::log::{ChannelInfo, Level, MEMBER, OWNER, PERMISSIONS};
use nook_core::space::Space;

use crate::app::{Dialog, NookApp};
use crate::settings::{note, switch_row};
use crate::theme::{theme, DISPLAY};
use crate::widgets::input::TextInput;
use crate::widgets::{avatar, bar_face, button, field_frame, icon, Kind};

const LEVEL_COLOURS: [&str; 10] = ["#f25f5c", "#ff8c42", "#f0b232", "#8ac926", "#2ec4b6", "#3a86ff", "#6c63ff", "#c77dff", "#ff70a6", "#a3a3a3"];

pub struct SpaceSettings {
    pub room: String,
    pub tab: &'static str,
    /// The channel open in it, and whether it is a voice channel.
    pub channel: Option<(String, bool)>,
    pub name: Entity<TextInput>,
    pub topic: Entity<TextInput>,
    pub emoji: Entity<TextInput>,
    /// The button pressed once that needs a second press: what it is for.
    pub sure: Option<String>,
    pub level_open: Option<String>,
    /// The member whose level list is open.
    pub member_open: Option<String>,
    pub hook_channel: String,
}

/// The tabs this person's level may see, in order.
fn tabs(space: &Space) -> Vec<(&'static str, &'static str, &'static str)> {
    let chat = space.chat.lock();
    let mut out = vec![];
    if chat.can("space") {
        out.push(("overview", "Overview", "settings"));
        out.push(("quality", "Voice & video quality", "signal"));
    }
    if chat.can("channels") {
        out.push(("channels", "Channels", "hash"));
    }
    if chat.can("levels") || chat.can("remove") {
        out.push(("members", "Members", "people"));
    }
    if chat.can("levels") {
        out.push(("levels", "Levels", "crown"));
    }
    if chat.can("soundboard") {
        out.push(("soundboard", "Soundboard", "music"));
    }
    if chat.can("remove") {
        out.push(("removed", "Removed people", "shield"));
    }
    if chat.can("webhooks") {
        out.push(("webhooks", "Webhooks", "link"));
    }
    if chat.can("space") {
        out.push(("danger", "Clear or delete", "trash"));
    }
    out
}

/// One of a few choices, with a dot in the one that is on.
fn choice_row(id: String, label: &'static str, about: &'static str, on: bool, cx: &gpui::App) -> gpui::Stateful<gpui::Div> {
    let t = theme(cx);
    let edge = if on { t.accent } else { t.text_muted };
    div()
        .id(SharedString::from(id))
        .flex()
        .items_center()
        .gap(px(12.))
        .min_h(px(52.))
        .px(px(14.))
        .py(px(8.))
        .rounded(px(10.))
        .border_1()
        .border_color(if on { t.accent } else { t.border })
        .cursor_pointer()
        .hover(|s| s.bg(t.surface_2))
        .child(
            div()
                .flex_none()
                .size(px(18.))
                .rounded(px(9.))
                .border_2()
                .border_color(edge)
                .flex()
                .items_center()
                .justify_center()
                .when(on, |d| d.child(div().size(px(8.)).rounded(px(4.)).bg(t.accent))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(label))
                .child(div().text_size(px(12.5)).line_height(px(17.)).text_color(t.text_muted).child(about)),
        )
}

pub fn may_open(space: &Space) -> bool {
    !tabs(space).is_empty()
}

/// General and lounge: everybody lands in them, so they stay open to all and cannot go.
fn is_default(name: &str, voice: bool) -> bool {
    if voice {
        name == "lounge"
    } else {
        name == "general"
    }
}

fn input(placeholder: &str, most: usize, cx: &mut Context<NookApp>) -> Entity<TextInput> {
    let placeholder = placeholder.to_string();
    cx.new(|cx| {
        let mut i = TextInput::new(cx, placeholder);
        i.max_len = Some(most);
        i
    })
}

impl NookApp {
    pub fn space_settings_open(&self) -> bool {
        self.space_settings.is_some()
    }

    pub fn open_space_settings(&mut self, tab: Option<&'static str>, channel: Option<(String, bool)>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(space) = self.space() else { return };
        let all = tabs(&space);
        let Some(first) = all.first().map(|t| t.0) else {
            return self.say("Your level cannot change this space.", cx);
        };
        let tab = tab.filter(|t| all.iter().any(|a| a.0 == *t)).unwrap_or(first);
        let name = input("Name", 32, cx);
        let topic = input("A line saying what it is for", 140, cx);
        let emoji = input("#", 16, cx);
        self.dialog = None;
        self.space_menu = false;
        self.space_settings = Some(SpaceSettings { room: space.room.id.clone(), tab, channel: None, name, topic, emoji, sure: None, level_open: None, member_open: None, hook_channel: "general".into() });
        if tab == "overview" {
            self.fill_space_name(cx);
        }
        if let Some((channel, voice)) = channel {
            self.open_channel_settings(channel, voice, window, cx);
        }
        cx.notify();
    }

    pub fn close_space_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.space_settings = None;
        crate::widgets::input::focus(&self.composer, window, cx);
        cx.notify();
    }

    fn settings_space(&self) -> Option<Arc<Space>> {
        self.space_settings.as_ref().and_then(|s| nook_core::registry::get(&s.room))
    }

    fn fill_space_name(&mut self, cx: &mut Context<Self>) {
        let Some(space) = self.settings_space() else { return };
        let name = space.chat.lock().log.space_name();
        if let Some(s) = self.space_settings.as_ref() {
            s.name.update(cx, |f, cx| f.set_text(name, cx));
        }
    }

    fn show_space_tab(&mut self, tab: &'static str, cx: &mut Context<Self>) {
        if let Some(s) = self.space_settings.as_mut() {
            s.tab = tab;
            s.channel = None;
            s.sure = None;
            s.level_open = None;
            s.member_open = None;
            let (name, topic) = (s.name.clone(), s.topic.clone());
            name.update(cx, |f, cx| f.set_text(String::new(), cx));
            topic.update(cx, |f, cx| {
                f.set_text(String::new(), cx);
                f.set_placeholder(if tab == "webhooks" { "Its name, such as GitHub".to_string() } else { "A line saying what it is for".to_string() }, cx);
            });
        }
        if tab == "overview" {
            self.fill_space_name(cx);
        }
        cx.notify();
    }

    pub fn open_channel_settings(&mut self, channel: String, voice: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(space) = self.settings_space().or_else(|| self.space()) else { return };
        if self.space_settings.is_none() {
            self.open_space_settings(Some("channels"), None, window, cx);
        }
        let info = space.chat.lock().log.channel_list(voice).into_iter().find(|c| c.name == channel);
        let Some(info) = info else { return };
        let Some(s) = self.space_settings.as_mut() else { return };
        s.tab = "channels";
        s.channel = Some((channel, voice));
        s.sure = None;
        let (name, topic, emoji) = (s.name.clone(), s.topic.clone(), s.emoji.clone());
        name.update(cx, |f, cx| f.set_text(info.label.clone(), cx));
        topic.update(cx, |f, cx| {
            f.set_text(info.topic.clone(), cx);
            f.set_placeholder("A line saying what it is for".to_string(), cx);
        });
        emoji.update(cx, |f, cx| f.set_text(info.emoji.clone(), cx));
        cx.notify();
    }

    /// A second press does it: the first only asks.
    fn sure(&mut self, what: &str, cx: &mut Context<Self>) -> bool {
        let Some(s) = self.space_settings.as_mut() else { return false };
        if s.sure.as_deref() == Some(what) {
            s.sure = None;
            return true;
        }
        s.sure = Some(what.to_string());
        cx.notify();
        false
    }

    pub fn render_space_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let Some(space) = self.settings_space() else {
            self.space_settings = None;
            return div().into_any_element();
        };
        let all = tabs(&space);
        let Some(s) = self.space_settings.as_ref() else { return div().into_any_element() };
        let (tab, channel) = (s.tab, s.channel.clone());
        let (space_name, space_picture) = {
            let chat = space.chat.lock();
            (chat.log.space_name(), chat.log.space_picture())
        };

        let mut nav = div()
            .id("space-settings-nav")
            .flex_none()
            .w(px(284.))
            .h_full()
            .flex()
            .flex_col()
            .gap(px(2.))
            .overflow_y_scroll()
            .px(px(12.))
            .py(px(24.))
            .bg(t.surface_1)
            .border_r_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(12.))
                    .pb(px(14.))
                    .child(bar_face(&space.room.id, &space_name, &space_picture, 44., false, "space-settings-face".into(), cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(18.)).line_height(px(24.)).child(space_name))
                            .child(div().text_size(px(12.5)).line_height(px(17.)).text_color(t.text_muted).child("Space settings")),
                    ),
            );
        for (id, label, glyph) in all.iter().copied() {
            let on = id == tab;
            nav = nav.child(
                div()
                    .id(SharedString::from(format!("stab-{id}")))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(40.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .text_size(px(15.))
                    .when(on, |d| d.bg(t.text_primary.opacity(0.14)).text_color(t.text_primary).font_weight(FontWeight::SEMIBOLD))
                    .when(!on, |d| d.text_color(t.text_secondary).hover(|s| s.text_color(t.text_primary)))
                    .child(icon(glyph, 17., if on { t.text_primary } else { t.text_secondary }))
                    .child(div().truncate().child(label))
                    .on_click(cx.listener(move |this, _, _, cx| this.show_space_tab(id, cx))),
            );
        }
        let title = match (&channel, tab) {
            (Some((name, voice)), _) => space.chat.lock().log.channel_list(*voice).into_iter().find(|c| &c.name == name).map(|c| if *voice { c.label } else { format!("#{}", c.label) }).unwrap_or_default(),
            _ => all.iter().find(|a| a.0 == tab).map(|a| a.1.to_string()).unwrap_or_default(),
        };
        let page = match (tab, channel) {
            ("channels", Some((name, voice))) => self.channel_page(&space, &name, voice, window, cx),
            ("overview", _) => self.overview_page(&space, window, cx),
            ("channels", None) => self.channels_page(&space, cx),
            ("members", _) => self.members_page(&space, cx),
            ("quality", _) => self.quality_page(&space, cx),
            ("soundboard", _) => self.soundboard_page(&space, cx),
            ("levels", _) => self.levels_page(&space, window, cx),
            ("removed", _) => self.removed_page(&space, cx),
            ("webhooks", _) => self.webhooks_page(&space, window, cx),
            _ => self.danger_page(&space, cx),
        };
        let in_channel = self.space_settings.as_ref().is_some_and(|s| s.channel.is_some());
        div()
            .id("space-settings")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .child(nav)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .h_full()
                    .flex()
                    .flex_col()
                    .pt(px(20.))
                    .pl(px(32.))
                    .pr(px(24.))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(760.))
                            .min_h(px(44.))
                            .mb(px(6.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .when(in_channel, |d| {
                                d.child(
                                    div()
                                        .id("channel-back")
                                        .size(px(36.))
                                        .rounded(px(8.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(t.surface_2))
                                        .child(icon("chevron-left", 20., t.text_secondary))
                                        .on_click(cx.listener(|this, _, _, cx| this.show_space_tab("channels", cx))),
                                )
                            })
                            .child(div().flex_1().truncate().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(24.)).line_height(px(30.)).child(title))
                            .child(
                                div()
                                    .id("space-settings-close")
                                    .size(px(36.))
                                    .rounded(px(8.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(t.surface_2))
                                    .child(icon("close", 20., t.text_secondary))
                                    .on_click(cx.listener(|this, _, window, cx| this.close_space_settings(window, cx))),
                            ),
                    )
                    .child(
                        div()
                            .id("space-settings-page")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(div().w_full().max_w(px(760.)).pt(px(12.)).pb(px(48.)).pr(px(2.)).flex().flex_col().gap(px(16.)).child(page)),
                    ),
            )
            .into_any_element()
    }

    // ---- Overview ----

    fn overview_page(&mut self, space: &Arc<Space>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(s) = self.space_settings.as_ref() else { return div().into_any_element() };
        let name = s.name.clone();
        let focused = name.read(cx).focus_handle_ref().is_focused(window);
        let (title, picture) = {
            let chat = space.chat.lock();
            (chat.log.space_name(), chat.log.space_picture())
        };
        let has_picture = !picture.is_empty();
        self.section("Name and picture", cx)
            .child(note("Everybody in the space sees these, next to the space in their list.", cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .child(bar_face(&space.room.id, &title, &picture, 64., false, "settings-face".into(), cx))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(button("space-picture", if has_picture { "Change picture" } else { "Add a picture" }, Kind::Secondary, cx).on_click(cx.listener(|this, _, _, cx| this.choose_space_picture(cx))))
                            .when(has_picture, |d| {
                                d.child(button("space-picture-off", "Remove picture", Kind::Ghost, cx).on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(space) = this.settings_space() {
                                        space.write(|c| c.set_space_picture(""));
                                    }
                                    cx.notify();
                                })))
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(div().flex_1().child(field_frame(focused, cx).child(name)))
                    .child(button("space-rename", "Rename", Kind::Primary, cx).on_click(cx.listener(|this, _, _, cx| {
                        let Some(space) = this.settings_space() else { return };
                        let Some(s) = this.space_settings.as_ref() else { return };
                        let name = s.name.read(cx).text().trim().to_string();
                        if !name.is_empty() && name != space.chat.lock().log.space_name() {
                            space.write(|c| c.set_space_name(&name));
                            this.say("Renamed.", cx);
                        }
                        cx.notify();
                    }))),
            )
            .into_any_element()
    }

    fn choose_space_picture(&mut self, cx: &mut Context<Self>) {
        let Some(space) = self.settings_space() else { return };
        let asked = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Use this picture".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = asked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let made = std::fs::read(&path).map_err(|_| anyhow::anyhow!("That file could not be read.")).and_then(|bytes| crate::picture::square_thumb(&bytes));
            let _ = this.update(cx, |this, cx| match made {
                Ok(url) => {
                    space.write(|c| c.set_space_picture(&url));
                    this.say("Picture changed.", cx);
                }
                Err(err) => this.say(err.to_string(), cx),
            });
        })
        .detach();
    }

    // ---- Voice and video quality ----

    /// How good voices and shared screens may be here, for everybody. It takes hold at once, in
    /// calls going on too.
    fn quality_page(&mut self, space: &Arc<Space>, cx: &mut Context<Self>) -> AnyElement {
        let now = space.chat.lock().log.quality();
        let voice = [
            (0, "Best", "128 kbps. As good as Nook goes."),
            (96, "High", "96 kbps. Hard to tell from the best."),
            (64, "Good", "64 kbps. Clear voices, for half the data."),
            (32, "Light", "32 kbps. For slow connections. Plain, but easy to follow."),
        ];
        let screen = [
            (0, "Best", "Up to 1080p. Small text stays sharp."),
            (720, "720p", "Good for games and films, with a lighter upload."),
            (480, "480p", "For slow connections. Small text is hard to read."),
        ];
        let mut voices = self.section("Voices", cx).child(note("The most anybody's voice may use in this space.", cx));
        for (value, label, about) in voice {
            voices = voices.child(choice_row(format!("voice-q-{value}"), label, about, now.voice_kbps == value, cx).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(space) = this.settings_space() {
                    let held = space.chat.lock().log.quality().voice_kbps;
                    if held != value {
                        space.write(|c| c.set_voice_quality(value));
                    }
                }
                cx.notify();
            })));
        }
        let mut screens = self.section("Shared screens", cx).child(note("The most a shared screen or window may be in this space. Cameras are always sent small, so this does not change them.", cx));
        for (value, label, about) in screen {
            screens = screens.child(choice_row(format!("screen-q-{value}"), label, about, now.screen_rows == value, cx).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(space) = this.settings_space() {
                    let held = space.chat.lock().log.quality().screen_rows;
                    if held != value {
                        space.write(|c| c.set_screen_quality(value));
                    }
                }
                cx.notify();
            })));
        }
        div().w_full().flex().flex_col().gap(px(16.)).child(voices).child(screens).into_any_element()
    }

    // ---- Channels ----

    fn channels_page(&mut self, space: &Arc<Space>, cx: &mut Context<Self>) -> AnyElement {
        let mut page = div().w_full().flex().flex_col().gap(px(16.));
        for voice in [false, true] {
            let list = space.chat.lock().log.channel_list(voice);
            let mut section = self
                .section(if voice { "Voice channels" } else { "Text channels" }, cx)
                .child(note("Use the arrows to put them in order, as everybody sees them. Open one to change its name, topic, who gets in, or to delete it.", cx));
            let count = list.len();
            for (at, c) in list.iter().enumerate() {
                section = section.child(self.channel_row(c, voice, at, count, &list, cx));
            }
            section = section.child(
                div().flex().child(
                    button(SharedString::from(format!("new-channel-{voice}")), if voice { "New voice channel" } else { "New text channel" }, Kind::Secondary, cx)
                        .on_click(cx.listener(move |this, _, window, cx| this.open_dialog(Dialog::NewChannel { voice }, window, cx))),
                ),
            );
            page = page.child(section);
        }
        page.into_any_element()
    }

    fn channel_row(&self, c: &ChannelInfo, voice: bool, at: usize, count: usize, list: &[ChannelInfo], cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let mark = if !c.emoji.is_empty() { c.emoji.clone() } else if voice { "🔊".into() } else { "#".into() };
        let names: Vec<String> = list.iter().map(|c| c.name.clone()).collect();
        let arrow = |id: String, glyph: &'static str, to: Option<usize>, cx: &mut Context<Self>| {
            let names = names.clone();
            div()
                .id(SharedString::from(id))
                .size(px(30.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .justify_center()
                .when(to.is_none(), |d| d.opacity(0.3))
                .when(to.is_some(), |d| d.cursor_pointer().hover(move |s| s.bg(t.hover())))
                .child(icon(glyph, 15., t.text_secondary))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let Some(to) = to else { return };
                    let mut order = names.clone();
                    let moved = order.remove(at);
                    order.insert(to, moved);
                    if let Some(space) = this.settings_space() {
                        space.write(|c| c.order_channels(&order, voice));
                    }
                    cx.notify();
                }))
        };
        let name = c.name.clone();
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .py(px(4.))
            .child(div().w(px(24.)).text_color(t.text_muted).child(mark))
            .child(div().flex_1().min_w_0().truncate().child(c.label.clone()))
            .when(!c.levels.is_empty(), |d| d.child(icon("lock", 14., t.text_muted)))
            .when(c.nsfw, |d| d.child(div().px(px(6.)).rounded(px(4.)).border_1().border_color(t.warn()).text_color(t.warn()).text_size(px(11.)).child("NSFW")))
            .child(arrow(format!("up-{voice}-{}", c.name), "arrow-up", at.checked_sub(1), cx))
            .child(arrow(format!("down-{voice}-{}", c.name), "arrow-down", (at + 1 < count).then_some(at + 1), cx))
            .child(
                button(SharedString::from(format!("edit-{voice}-{}", c.name)), "Edit", Kind::Ghost, cx)
                    .h(px(30.))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_channel_settings(name.clone(), voice, window, cx))),
            )
            .into_any_element()
    }

    fn channel_page(&mut self, space: &Arc<Space>, name: &str, voice: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let Some(info) = space.chat.lock().log.channel_list(voice).into_iter().find(|c| c.name == name) else {
            return note("That channel is gone.", cx).into_any_element();
        };
        let Some(s) = self.space_settings.as_ref() else { return div().into_any_element() };
        let (label, topic, emoji) = (s.name.clone(), s.topic.clone(), s.emoji.clone());
        let sure = s.sure.clone();
        let (lf, tf, ef) = (label.read(cx).focus_handle_ref().is_focused(window), topic.read(cx).focus_handle_ref().is_focused(window), emoji.read(cx).focus_handle_ref().is_focused(window));
        let mut page = div().w_full().flex().flex_col().gap(px(16.));
        let mut names = self
            .section("Name and emoji", cx)
            .child(note(&format!("Everybody in the space sees these in the list of channels. Its name in links stays {}.", info.name), cx))
            .child(div().flex().gap(px(8.)).child(div().w(px(84.)).child(field_frame(ef, cx).child(emoji))).child(div().flex_1().child(field_frame(lf, cx).child(label))));
        if !voice {
            names = names.child(div().pt(px(6.)).text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child("Topic")).child(field_frame(tf, cx).child(topic));
        }
        let channel = info.name.clone();
        names = names.child(div().flex().child(button("channel-save", "Save changes", Kind::Primary, cx).on_click(cx.listener(move |this, _, _, cx| this.save_channel(&channel, voice, cx)))));
        page = page.child(names);

        // Who gets in, and its rules.
        let levels = space.chat.lock().log.authority().list();
        let kept: Vec<String> = info.levels.clone();
        let default = is_default(&info.name, voice);
        let mut access = self.section("Who can see it", cx).child(note(
            if default { "Everybody lands here, so it stays open to all." } else { "Nobody picked is everybody. Pick levels to keep it to them; the owner always gets in." },
            cx,
        ));
        if !default {
            let mut chips = div().flex().flex_wrap().gap(px(6.));
            for level in levels.iter().filter(|l| l.id != OWNER) {
                let on = kept.contains(&level.id);
                let (id, channel, kept) = (level.id.clone(), info.name.clone(), kept.clone());
                chips = chips.child(
                    div()
                        .id(SharedString::from(format!("keep-{}", level.id)))
                        .px(px(10.))
                        .py(px(5.))
                        .rounded(px(999.))
                        .border_1()
                        .border_color(if on { t.accent } else { t.border })
                        .bg(if on { t.accent_soft } else { t.surface_0 })
                        .text_size(px(13.))
                        .cursor_pointer()
                        .child(level.name.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let mut next = kept.clone();
                            if let Some(at) = next.iter().position(|l| *l == id) {
                                next.remove(at);
                            } else {
                                next.push(id.clone());
                            }
                            if let Some(space) = this.settings_space() {
                                space.write(|c| c.set_channel_levels(&channel, &next, voice));
                            }
                            cx.notify();
                        })),
                );
            }
            access = access.child(chips);
        }
        let channel = info.name.clone();
        if voice {
            let on = info.no_talking;
            access = access.child(switch_row("rule-quiet", "No talking", "Mics stay off, but for the owner and whoever has Channels", on, cx).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(space) = this.settings_space() {
                    space.write(|c| c.set_no_talking(&channel, !on));
                }
                cx.notify();
            })));
        } else {
            let (nsfw, media) = (info.nsfw, info.media_only);
            let c2 = channel.clone();
            access = access
                .child(switch_row("rule-nsfw", "Not safe for work", "Pictures and videos are blurred until somebody clicks one", nsfw, cx).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(space) = this.settings_space() {
                        space.write(|c| c.set_nsfw(&channel, !nsfw));
                    }
                    cx.notify();
                })))
                .child(switch_row("rule-media", "Pictures and files only", "A message here needs a picture, a video or a file", media, cx).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(space) = this.settings_space() {
                        space.write(|c| c.set_media_only(&c2, !media));
                    }
                    cx.notify();
                })));
        }
        page = page.child(access);

        if !default {
            let channel = info.name.clone();
            let asking = sure.as_deref() == Some("drop-channel");
            page = page.child(
                self.section("For everybody", cx)
                    .child(note(if voice { "Delete the voice channel. Anybody in it now is taken out." } else { "Delete the channel. Everything said in it goes with it, on every device. It cannot be undone." }, cx))
                    .when(asking, |d| d.child(div().text_size(px(13.5)).text_color(t.danger).child("Press again to delete it.")))
                    .child(div().flex().child(button("channel-drop", if asking { "Delete it" } else { "Delete…" }, Kind::Danger, cx).on_click(cx.listener(move |this, _, _, cx| {
                        if !this.sure("drop-channel", cx) {
                            return;
                        }
                        if let Some(space) = this.settings_space() {
                            space.write(|c| c.drop_channel(&channel, voice));
                        }
                        this.show_space_tab("channels", cx);
                    })))),
            );
        }
        page.into_any_element()
    }

    fn save_channel(&mut self, name: &str, voice: bool, cx: &mut Context<Self>) {
        let Some(space) = self.settings_space() else { return };
        let Some(s) = self.space_settings.as_ref() else { return };
        let Some(info) = space.chat.lock().log.channel_list(voice).into_iter().find(|c| c.name == name) else { return };
        let label = s.name.read(cx).text().trim().to_string();
        let topic = s.topic.read(cx).text().trim().to_string();
        let emoji = s.emoji.read(cx).text().trim().to_string();
        let mut changed = false;
        if !label.is_empty() && label != info.label {
            space.write(|c| c.label_channel(name, &label, voice));
            changed = true;
        }
        if emoji != info.emoji {
            space.write(|c| c.set_channel_emoji(name, &emoji, voice));
            changed = true;
        }
        if !voice && topic != info.topic {
            space.write(|c| c.set_topic(name, &topic, voice));
            changed = true;
        }
        self.say(if changed { "Saved." } else { "Nothing changed." }, cx);
    }

    // ---- Members ----

    fn members_page(&mut self, space: &Arc<Space>, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let (me, members, names, avatars, auth) = {
            let chat = space.chat.lock();
            (chat.me.clone(), chat.members(), chat.log.names(), chat.log.avatars(), chat.log.authority())
        };
        let open = self.space_settings.as_ref().and_then(|s| s.member_open.clone());
        let sure = self.space_settings.as_ref().and_then(|s| s.sure.clone());
        let levels = auth.list();
        let mut section = self.section("Members", cx).child(note("Everybody in the space, and their level. Press a level to put somebody on another.", cx));
        let mut rows: Vec<(String, String)> = members.iter().filter(|k| !auth.is_kicked(k)).map(|k| (k.clone(), names.get(k).cloned().unwrap_or_else(|| k.chars().take(8).collect()))).collect();
        rows.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
        for (key, name) in rows {
            let level = auth.level_of(&key).clone();
            let choices: Vec<Level> = if auth.may_place(&me, &key) { levels.iter().filter(|l| l.id != OWNER && auth.may_give(&me, l)).cloned().collect() } else { vec![] };
            let may_remove = auth.may_remove(&me, &key);
            let picture = avatars.get(&key).cloned().unwrap_or_default();
            let you = key == me;
            let colour = if level.colour.is_empty() { t.text_primary } else { t.level_colour(&level.colour).unwrap_or(t.text_primary) };
            let (k1, k2, k3) = (key.clone(), key.clone(), key.clone());
            let asking_remove = sure.as_deref() == Some(&format!("kick-{key}"));
            let asking_ban = sure.as_deref() == Some(&format!("ban-{key}"));
            let mut row = div()
                .flex()
                .items_center()
                .gap(px(10.))
                .py(px(4.))
                .child(avatar(&key, &name, &picture, 28., cx))
                .child(div().flex_1().min_w_0().truncate().text_color(colour).child(if you { format!("{name} (you)") } else { name.clone() }));
            if may_remove {
                row = row
                    .child(button(SharedString::from(format!("kick-{key}")), if asking_remove { "Sure?" } else { "Remove" }, Kind::Ghost, cx).h(px(30.)).text_color(t.danger).on_click(cx.listener(move |this, _, _, cx| {
                        if this.sure(&format!("kick-{k1}"), cx) {
                            if let Some(space) = this.settings_space() {
                                space.write(|c| c.set_role(&k1, "kicked", false));
                            }
                            cx.notify();
                        }
                    })))
                    .child(button(SharedString::from(format!("ban-{key}")), if asking_ban { "Sure?" } else { "Ban" }, Kind::Ghost, cx).h(px(30.)).text_color(t.danger).on_click(cx.listener(move |this, _, _, cx| {
                        if this.sure(&format!("ban-{k2}"), cx) {
                            if let Some(space) = this.settings_space() {
                                space.write(|c| c.set_role(&k2, "kicked", true));
                            }
                            cx.notify();
                        }
                    })));
            }
            let pickable = choices.len() > 1;
            row = row.child(
                div()
                    .id(SharedString::from(format!("level-{key}")))
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(t.border)
                    .text_size(px(13.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(level.name.clone())
                    .when(pickable, |d| {
                        d.cursor_pointer().child(icon("chevron-down", 13., t.text_muted)).on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(s) = this.space_settings.as_mut() {
                                s.member_open = if s.member_open.as_deref() == Some(k3.as_str()) { None } else { Some(k3.clone()) };
                            }
                            cx.notify();
                        }))
                    }),
            );
            section = section.child(row);
            if pickable && open.as_deref() == Some(key.as_str()) {
                let mut menu = div().flex().flex_wrap().justify_end().gap(px(6.)).pb(px(6.));
                for c in choices {
                    let on = c.id == level.id;
                    let (who, id) = (key.clone(), c.id.clone());
                    menu = menu.child(
                        div()
                            .id(SharedString::from(format!("give-{key}-{}", c.id)))
                            .px(px(10.))
                            .py(px(5.))
                            .rounded(px(999.))
                            .border_1()
                            .border_color(if on { t.accent } else { t.border })
                            .bg(if on { t.accent_soft } else { t.surface_0 })
                            .text_size(px(13.))
                            .cursor_pointer()
                            .child(c.name.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(space) = this.settings_space() {
                                    space.write(|c| c.set_role(&who, &id, false));
                                }
                                if let Some(s) = this.space_settings.as_mut() {
                                    s.member_open = None;
                                }
                                cx.notify();
                            })),
                    );
                }
                section = section.child(menu);
            }
        }
        section.into_any_element()
    }

    // ---- Levels ----

    fn levels_page(&mut self, space: &Arc<Space>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let (me, auth) = {
            let chat = space.chat.lock();
            (chat.me.clone(), chat.log.authority())
        };
        let levels = auth.list();
        let mine = auth.level_of(&me).clone();
        let Some(s) = self.space_settings.as_ref() else { return div().into_any_element() };
        let open = s.level_open.clone();
        let name_input = s.name.clone();
        let focused = name_input.read(cx).focus_handle_ref().is_focused(window);
        let mut section = self.section("Levels", cx).child(note("The colour of a level is the colour of its people's names. You can change the levels below yours.", cx));
        for level in levels.iter() {
            let editable = auth.may_edit(&me, level);
            let colour = t.level_colour(&level.colour).unwrap_or(t.text_secondary);
            let is_open = open.as_deref() == Some(level.id.as_str());
            let id = level.id.clone();
            let head = div()
                .id(SharedString::from(format!("lvl-{}", level.id)))
                .flex()
                .items_center()
                .gap(px(10.))
                .py(px(6.))
                .child(div().size(px(12.)).rounded(px(6.)).bg(colour))
                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).text_color(colour).child(level.name.clone()))
                .child(div().text_size(px(12.)).text_color(t.text_muted).child(if level.id == OWNER { "Everything".to_string() } else { format!("{} of {}", level.can.len(), PERMISSIONS.len()) }))
                .when(editable, |d| {
                    let name = level.name.clone();
                    d.cursor_pointer().child(icon(if is_open { "chevron-down" } else { "chevron-right" }, 14., t.text_muted)).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.space_settings.as_mut() {
                            s.level_open = if s.level_open.as_deref() == Some(id.as_str()) { None } else { Some(id.clone()) };
                            s.sure = None;
                            let input = s.name.clone();
                            input.update(cx, |f, cx| f.set_text(name.clone(), cx));
                        }
                        cx.notify();
                    }))
                });
            section = section.child(head);
            if is_open && editable {
                section = section.child(self.level_editor(level, &mine, &name_input, focused, cx));
            }
        }
        if mine.has("levels") {
            section = section.child(div().flex().child(button("level-new", "New level", Kind::Secondary, cx).on_click(cx.listener(move |this, _, _, cx| {
                let Some(space) = this.settings_space() else { return };
                let (me, auth) = {
                    let chat = space.chat.lock();
                    (chat.me.clone(), chat.log.authority())
                };
                let levels = auth.list();
                let mine = auth.level_of(&me).clone();
                let lowest = levels.iter().filter(|l| l.id != MEMBER && l.rank < mine.rank).last().map(|l| l.rank).unwrap_or(mine.rank);
                let used: Vec<&str> = levels.iter().map(|l| l.colour.as_str()).collect();
                let level = Level {
                    id: nook_core::bytes::random_hex(4),
                    name: "New level".into(),
                    colour: LEVEL_COLOURS.iter().find(|c| !used.contains(c)).unwrap_or(&LEVEL_COLOURS[0]).to_string(),
                    rank: lowest / 2.0,
                    can: vec![],
                };
                space.write(|c| c.set_level(&level));
                if let Some(s) = this.space_settings.as_mut() {
                    s.level_open = Some(level.id.clone());
                    let input = s.name.clone();
                    input.update(cx, |f, cx| f.set_text(level.name.clone(), cx));
                }
                cx.notify();
            }))));
        }
        section.into_any_element()
    }

    fn level_editor(&self, level: &Level, mine: &Level, name_input: &Entity<TextInput>, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let sure = self.space_settings.as_ref().and_then(|s| s.sure.clone());
        let mut box_ = div().flex().flex_col().gap(px(10.)).p(px(14.)).mb(px(6.)).rounded(px(12.)).bg(t.surface_0).border_1().border_color(t.border);
        let save_name = level.clone();
        box_ = box_.child(
            div()
                .flex()
                .gap(px(8.))
                .child(div().flex_1().child(field_frame(focused, cx).child(name_input.clone())))
                .child(button("level-rename", "Rename", Kind::Secondary, cx).on_click(cx.listener(move |this, _, _, cx| {
                    let Some(space) = this.settings_space() else { return };
                    let Some(s) = this.space_settings.as_ref() else { return };
                    let name: String = s.name.read(cx).text().trim().chars().take(24).collect();
                    if !name.is_empty() {
                        space.write(|c| c.set_level(&Level { name, ..save_name.clone() }));
                    }
                    cx.notify();
                }))),
        );
        // Its colour.
        let mut swatches = div().flex().flex_wrap().gap(px(6.));
        for colour in std::iter::once("").chain(LEVEL_COLOURS.iter().copied()) {
            let on = level.colour == colour;
            let next = Level { colour: colour.to_string(), ..level.clone() };
            swatches = swatches.child(
                div()
                    .id(SharedString::from(format!("swatch-{}-{colour}", level.id)))
                    .size(px(24.))
                    .rounded(px(12.))
                    .border_2()
                    .border_color(if on { t.text_primary } else { t.border })
                    .bg(t.level_colour(colour).unwrap_or(t.surface_2))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(space) = this.settings_space() {
                            space.write(|c| c.set_level(&next));
                        }
                        cx.notify();
                    })),
            );
        }
        box_ = box_.child(swatches);
        // What it may do: only what this person may do themselves, and never the owner's.
        if level.id != OWNER {
            for p in PERMISSIONS {
                let on = level.has(p.id);
                let allowed = mine.has(p.id);
                let mut next = level.clone();
                if on {
                    next.can.retain(|c| c != p.id);
                } else {
                    next.can.push(p.id.to_string());
                }
                let row = switch_row(p.id, p.label, p.about, on, cx).id(SharedString::from(format!("perm-{}-{}", level.id, p.id)));
                box_ = box_.child(if allowed {
                    row.on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(space) = this.settings_space() {
                            space.write(|c| c.set_level(&next));
                        }
                        cx.notify();
                    }))
                    .into_any_element()
                } else {
                    row.opacity(0.45).into_any_element()
                });
            }
        }
        if level.id != OWNER && level.id != MEMBER {
            let id = level.id.clone();
            let asking = sure.as_deref() == Some("drop-level");
            box_ = box_.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(button("level-drop", if asking { "Delete it" } else { "Delete level…" }, Kind::Danger, cx).on_click(cx.listener(move |this, _, _, cx| {
                        if this.sure("drop-level", cx) {
                            if let Some(space) = this.settings_space() {
                                space.write(|c| c.drop_level(&id));
                            }
                            if let Some(s) = this.space_settings.as_mut() {
                                s.level_open = None;
                            }
                            cx.notify();
                        }
                    })))
                    .when(asking, |d| d.child(div().text_size(px(13.)).text_color(t.danger).child("Its people go back to Member."))),
            );
        }
        box_.into_any_element()
    }

    // ---- Removed people ----

    fn removed_page(&mut self, space: &Arc<Space>, cx: &mut Context<Self>) -> AnyElement {
        let (auth, names, closed) = {
            let chat = space.chat.lock();
            (chat.log.authority(), chat.log.names(), chat.is_closed())
        };
        let _ = closed;
        let mut gone: Vec<(String, String, bool)> = auth.kicked_at.keys().filter(|k| auth.is_kicked(k)).map(|k| (k.clone(), names.get(k).cloned().unwrap_or_else(|| k.chars().take(8).collect()), auth.is_banned(k))).collect();
        gone.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
        let mut section = self
            .section("Removed people", cx)
            .child(note("Remove: everything they write after it is ignored, and the space gets a new key. Ban: the same, and the old invite links stop letting new people in.", cx));
        if gone.is_empty() {
            section = section.child(note("Nobody is removed from this space.", cx));
        }
        for (key, name, banned) in gone {
            let t = theme(cx);
            section = section.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .py(px(4.))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .when(banned, |d| d.child(div().text_size(px(12.)).text_color(t.text_muted).child("Banned")))
                    .child(button(SharedString::from(format!("back-{key}")), if banned { "Unban" } else { "Let back in" }, Kind::Secondary, cx).h(px(30.)).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(space) = this.settings_space() {
                            space.write(|c| c.set_role(&key, MEMBER, false));
                        }
                        cx.notify();
                    }))),
            );
        }
        section.into_any_element()
    }

    // ---- Webhooks ----

    fn webhooks_page(&mut self, space: &Arc<Space>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let (hooks, channels) = {
            let chat = space.chat.lock();
            (chat.hooks(), chat.log.channel_list(false))
        };
        let Some(s) = self.space_settings.as_ref() else { return div().into_any_element() };
        let name = s.topic.clone();
        let picked = s.hook_channel.clone();
        let sure = s.sure.clone();
        let focused = name.read(cx).focus_handle_ref().is_focused(window);
        let mut chips = div().flex().flex_wrap().gap(px(6.));
        for c in &channels {
            let on = c.name == picked;
            let id = c.name.clone();
            chips = chips.child(
                div()
                    .id(SharedString::from(format!("hook-ch-{}", c.name)))
                    .px(px(10.))
                    .py(px(5.))
                    .rounded(px(999.))
                    .border_1()
                    .border_color(if on { t.accent } else { t.border })
                    .bg(if on { t.accent_soft } else { t.surface_0 })
                    .text_size(px(13.))
                    .cursor_pointer()
                    .child(format!("#{}", c.label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.space_settings.as_mut() {
                            s.hook_channel = id.clone();
                        }
                        cx.notify();
                    })),
            );
        }
        let mut section = self
            .section("Webhooks", cx)
            .child(note("A webhook lets another app post into a channel. It works like a Discord webhook: paste its link where the app asks for a Discord webhook URL. Keep the links secret: anybody with one can post in its channel.", cx))
            .child(div().flex().gap(px(8.)).child(div().flex_1().child(field_frame(focused, cx).child(name))).child(button("hook-new", "Make a webhook", Kind::Primary, cx).on_click(cx.listener(|this, _, _, cx| {
                let Some(space) = this.settings_space() else { return };
                let Some(s) = this.space_settings.as_ref() else { return };
                let name = s.topic.read(cx).text().trim().to_string();
                let channel = s.hook_channel.clone();
                let input = s.topic.clone();
                space.write(|c| c.add_hook(if name.is_empty() { "Webhook" } else { &name }, &channel));
                input.update(cx, |f, cx| f.set_text(String::new(), cx));
                this.say("Webhook made. Copy its link below.", cx);
            }))))
            .child(chips);
        if hooks.is_empty() {
            section = section.child(note("No webhooks yet.", cx));
        }
        for hook in hooks {
            let link = nook_core::room_chat::hook_url(&space.server, &space.room.id, &space.room.write, &hook).unwrap_or_default();
            let id = hook.id.clone();
            let asking = sure.as_deref() == Some(&format!("hook-{}", hook.id));
            section = section.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .py(px(4.))
                    .child(icon("link", 15., t.text_muted))
                    .child(div().flex_1().min_w_0().flex().flex_col().child(div().truncate().child(hook.name.clone())).child(div().text_size(px(12.)).text_color(t.text_muted).child(format!("Posts in #{}", hook.channel))))
                    .child(button(SharedString::from(format!("hook-copy-{}", hook.id)), "Copy link", Kind::Secondary, cx).h(px(30.)).on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
                        this.say("Webhook link copied.", cx);
                    })))
                    .child(button(SharedString::from(format!("hook-drop-{}", hook.id)), if asking { "Sure?" } else { "Delete" }, Kind::Ghost, cx).h(px(30.)).text_color(t.danger).on_click(cx.listener(move |this, _, _, cx| {
                        if this.sure(&format!("hook-{id}"), cx) {
                            if let Some(space) = this.settings_space() {
                                space.write(|c| c.drop_hook(&id));
                            }
                            cx.notify();
                        }
                    }))),
            );
        }
        section.into_any_element()
    }

    // ---- Clear or delete ----

    fn danger_page(&mut self, _space: &Arc<Space>, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let sure = self.space_settings.as_ref().and_then(|s| s.sure.clone());
        let row = |id: &'static str, title: &'static str, about: &'static str, asking: bool, cx: &mut Context<Self>| {
            div()
                .id(SharedString::from(format!("{id}-row")))
                .flex()
                .items_center()
                .gap(px(16.))
                .py(px(6.))
                .child(div().flex_1().flex().flex_col().gap(px(2.)).child(div().font_weight(FontWeight::SEMIBOLD).child(title)).child(div().text_size(px(13.)).text_color(if asking { t.danger } else { t.text_muted }).child(if asking { "Press again: this cannot be undone." } else { about })))
                .child(button(id, if asking { "Yes, do it" } else { title }, Kind::Danger, cx))
        };
        self.section("For everybody", cx)
            .child(row("space-reset", "Clear history", "Messages, polls and pins go for everybody. Names, channels and levels stay.", sure.as_deref() == Some("reset"), cx).on_click(cx.listener(|this, _, _, cx| {
                if this.sure("reset", cx) {
                    if let Some(space) = this.settings_space() {
                        space.write(|c| c.reset());
                    }
                    this.say("The history is cleared.", cx);
                }
            })))
            .child(row("space-close", "Delete the space", "It goes for everybody, on every device. This cannot be undone.", sure.as_deref() == Some("close"), cx).on_click(cx.listener(|this, _, window, cx| {
                if this.sure("close", cx) {
                    if let Some(space) = this.settings_space() {
                        space.write(|c| c.close_space());
                    }
                    this.space_settings = None;
                    this.leave_space(window, cx);
                }
            })))
            .into_any_element()
    }
}
