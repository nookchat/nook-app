//! The screens around the chat: welcome, home, the channel rail, the people list
//! and the dialogs.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{div, prelude::*, px, relative, AnyElement, ClipboardItem, Context, FontWeight, SharedString, Window};
use nook_core::me;
use nook_core::registry;
use nook_core::room::room_link;
use nook_core::space::Space;

use crate::app::{Dialog, NookApp, Page};
use crate::theme::{self, theme, Mode, DISPLAY};
use crate::widgets::{avatar, bar_face, button, field_frame, ghost, icon, icon_button, label, pill, presence_dot, Kind};

impl NookApp {
    pub fn render_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let (Some(found), true, false) = (self.found.clone(), self.offer_found, self.has_account) {
            return self.render_found(found, cx);
        }
        if let (Some(at), false) = (self.tour_at, self.has_account) {
            return self.render_tour(at, cx);
        }
        let t = theme(cx);
        let needs_server = nook_core::book::known_servers().is_empty();
        let typed = self.welcome_name.read(cx).text().trim().to_string();
        let name_focused = self.welcome_name.read(cx).focus_handle_ref().is_focused(window);
        let server_focused = self.welcome_server.read(cx).focus_handle_ref().is_focused(window);
        let link_focused = self.link_input.read(cx).focus_handle_ref().is_focused(window);
        let mut card = div()
            .w(px(460.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .p(px(32.))
            .rounded(px(20.))
            .bg(t.surface_1)
            .border_1()
            .border_color(t.border)
            .shadow_lg();
        if !self.has_account {
            card = card
                // The face people will see, as the name is typed.
                .child(div().h(px(72.)).flex().justify_center().child(if typed.is_empty() { ghost(72., cx).into_any_element() } else { avatar(&me::identity().pubkey, &typed, "", 72., cx) }))
                .child(div().text_center().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(32.)).line_height(px(36.)).child("Welcome to Nook"))
                .child(div().text_center().text_color(t.text_secondary).child("Spaces for your people. What should they call you?"))
                .child(label("Your name", cx))
                .child(field_frame(name_focused, cx).child(self.welcome_name.clone()))
                .when(needs_server, |d| {
                    d.child(label("Server", cx))
                        .child(field_frame(server_focused, cx).child(self.welcome_server.clone()))
                        .child(div().text_size(px(13.)).text_color(t.text_muted).child("Spaces meet on a Nook server. Paste the address of one you trust or run."))
                })
                .children(self.error.clone().map(|e| div().text_size(px(14.)).text_color(t.danger).child(e)))
                .child(button("welcome-go", "Get started", Kind::Primary, cx).w_full().on_click(cx.listener(|this, _, window, cx| this.finish_welcome_click(window, cx))))
                .child(button("welcome-account", "I have an account", Kind::Ghost, cx).w_full().on_click(cx.listener(|this, _, window, cx| {
                    this.has_account = true;
                    this.error = None;
                    crate::widgets::input::focus(&this.link_input, window, cx);
                    cx.notify();
                })));
        } else {
            card = card
                .child(div().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(28.)).line_height(px(34.)).child("Bring your account"))
                .child(div().text_color(t.text_secondary).text_size(px(14.)).child("You stay the same person, in the same spaces, with the same name."));
            if let Some(found) = &self.found {
                card = card
                    .child(label("On this computer", cx))
                    .child(div().text_size(px(13.)).text_color(t.text_muted).child("The old Nook app is signed in here."))
                    .child(button("bring-over", format!("Continue as {}", found.name), Kind::Accent, cx).w_full().on_click(cx.listener(|this, _, window, cx| this.bring_over(window, cx))))
                    .child(div().h(px(1.)).bg(t.border));
            }
            card = card
                .child(label("From another device", cx))
                .child(div().text_size(px(13.)).text_color(t.text_muted).child("On a device where you're signed in, open Settings, then Link a device, and paste its link here."))
                .child(field_frame(link_focused, cx).child(self.link_input.clone()))
                .child(button("take-link", "Link", Kind::Primary, cx).w_full().on_click(cx.listener(|this, _, window, cx| this.take_link(window, cx))));
            match self.waiting.clone() {
                Some(w) => {
                    card = card.child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(8.))
                            .p(px(16.))
                            .rounded(px(14.))
                            .bg(t.surface_2)
                            .child(div().text_size(px(13.)).text_color(t.text_secondary).child("Or type this code on the other device:"))
                            .child(div().font_family(theme::mono()).font_weight(FontWeight::BOLD).text_size(px(28.)).line_height(px(36.)).text_color(t.accent_text).child(w.code.clone()))
                            .child(div().text_size(px(12.)).text_color(t.text_muted).child(format!("Server: {}  ·  waiting…", nook_core::server::server_tag(&w.server))))
                            .child(button("stop-wait", "Stop", Kind::Ghost, cx).on_click(cx.listener(|this, _, _, cx| this.stop_waiting(cx)))),
                    );
                }
                None => {
                    card = card.child(button("show-code", "Show a code to type on the other device", Kind::Secondary, cx).w_full().on_click(cx.listener(|this, _, window, cx| this.show_code(window, cx))));
                }
            }
            card = card
                .children(self.error.clone().map(|e| div().text_size(px(14.)).text_color(t.danger).child(e)))
                .child(button("welcome-back", "Back", Kind::Ghost, cx).w_full().on_click(cx.listener(|this, _, window, cx| {
                    this.stop_waiting(cx);
                    this.has_account = false;
                    this.error = None;
                    crate::widgets::input::focus(&this.welcome_name, window, cx);
                })));
        }
        div().id("welcome").size_full().flex().items_center().justify_center().overflow_y_scroll().bg(t.surface_0).child(card).into_any_element()
    }

    pub fn finish_welcome_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.welcome_name.update(cx, |_, cx| cx.emit(crate::widgets::input::InputEvent::Submit));
        let _ = window;
    }

    /// Keep unread activity from other spaces visible without a second sidebar.
    fn spaces_link(&self, current: Option<&str>, cx: &Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let selected = current.is_none() && self.home_dm.is_none();
        let mut unread = 0;
        let mut loud = 0;
        for space in registry::all() {
            if current == Some(space.room.id.as_str()) {
                continue;
            }
            let (count, mentions, direct) = space.unread(|_| false);
            unread += count;
            loud += mentions + direct;
        }
        div()
            .id("all-spaces")
            .flex_none().flex().items_center().gap(px(10.))
            .mx(px(10.)).mt(px(10.)).px(px(12.)).h(px(42.)).rounded(px(12.))
            .bg(if selected { t.accent_soft } else { t.surface_1 })
            .cursor_pointer().hover(move |s| s.bg(t.surface_2))
            .child(ghost(24., cx))
            .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).text_size(px(14.)).child("All spaces"))
            .when(loud > 0, |d| d.child(pill(loud.to_string(), true, cx)))
            .when(loud == 0 && unread > 0, |d| d.child(pill(unread.to_string(), false, cx)))
            .child(icon("chevron-right", 15., t.text_secondary))
            .on_click(cx.listener(|this, _, window, cx| {
                this.home_dm = None;
                this.side = None;
                this.go(Page::Home, window, cx);
            }))
    }


    /// Home, as the other apps lay it out: your direct messages down the left, and on the right
    /// the conversation picked, or the page to make, join and open spaces.
    pub fn render_home(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let spaces = registry::all();
        // A conversation whose space has gone shows the page instead.
        if let Some((room, _)) = &self.home_dm {
            if registry::get(room).is_none() {
                self.home_dm = None;
            }
        }
        let main: AnyElement = match self.home_dm.clone().and_then(|(room, key)| registry::get(&room).map(|s| (s, key))) {
            Some((space, key)) => {
                let channel = format!("@{key}");
                self.refresh_messages(&space, &channel);
                div().relative().flex().flex_col().flex_1().min_w_0().h_full().child(self.render_chat(&space, &channel, window, cx)).children(self.render_emoji_panel(cx)).children(self.render_gif_panel(cx)).into_any_element()
            }
            None => self.render_home_page(spaces.clone(), window, cx).into_any_element(),
        };
        div().flex().flex_1().h_full().min_w_0().child(self.render_home_rail(spaces, window, cx)).child(div().flex().flex_1().min_w_0().h_full().bg(t.surface_0).child(main))
    }

    fn render_home_rail(&mut self, spaces: Vec<Arc<Space>>, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let mut rows: Vec<(f64, AnyElement)> = Vec::new();
        let open = self.home_dm.clone();
        for space in &spaces {
            let room = space.room.id.clone();
            let (directs, avatars, space_name) = {
                let chat = space.chat.lock();
                (chat.directs(), chat.log.avatars(), chat.log.space_name())
            };
            let space_name = if space_name.is_empty() { "Unnamed space".to_string() } else { space_name };
            for d in directs {
                let key = d.key.clone();
                let picked = open.as_ref().is_some_and(|(r, k)| *r == room && *k == key);
                let go = (room.clone(), key.clone());
                let row = self
                    .rail_row(SharedString::from(format!("home-dm-{room}-{key}")), picked, d.unread > 0, cx)
                    .min_h(px(48.))
                    .child(avatar(&key, &d.name, avatars.get(&key).map(String::as_str).unwrap_or(""), 28., cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .line_height(px(17.))
                            .child(div().truncate().child(d.name.clone()))
                            .child(div().truncate().text_size(px(12.)).text_color(if picked { t.text_secondary } else { t.text_muted }).child(space_name.clone())),
                    )
                    .when(d.unread > 0, |r| r.child(pill(d.unread.to_string(), true, cx)))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_home_dm(go.0.clone(), go.1.clone(), window, cx)));
                rows.push((d.last, row.into_any_element()));
            }
        }
        rows.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        let empty = rows.is_empty();
        let mut list = div().id("home-directs").track_scroll(&self.scroll("home-directs")).flex().flex_col().gap(px(1.)).flex_1().overflow_y_scroll().pt(px(6.)).pb(px(12.)).px(px(8.)).child(self.rail_heading("Direct messages", None, cx));
        if empty {
            list = list.child(div().px(px(10.)).py(px(8.)).text_size(px(13.)).text_color(t.text_muted).child(if registry::listed() { "No messages yet." } else { "Loading…" }));
        }
        list = list.children(rows.into_iter().map(|r| r.1));
        let any = spaces.first().cloned();
        div()
            .relative()
            .w(px(264.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(t.pane())
            .child(self.spaces_link(None, cx))
            .child(list)
            .children(self.render_voice_panel(window, cx))
            .child(self.render_me_panel(any.as_ref(), cx))
    }

    /// Opens a conversation with somebody on Home, as its own page.
    pub fn open_home_dm(&mut self, room: String, key: String, window: &mut Window, cx: &mut Context<Self>) {
        self.home_dm = Some((room, key));
        self.side = None;
        let handle = self.composer.read(cx).focus_handle_ref().clone();
        window.focus(&handle, cx);
        cx.notify();
    }

    /// The page on Home with no conversation open: the name, make or join, and your spaces.
    fn render_home_page(&mut self, mut spaces: Vec<Arc<Space>>, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let card = || div().flex().flex_col().gap(px(8.)).pt(px(16.)).px(px(20.)).pb(px(20.)).rounded(px(16.)).bg(t.surface_1).border_1().border_color(t.border);
        let eyebrow = |words: &'static str| div().text_size(px(13.)).line_height(px(16.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_primary).child(words);
        let faint = |words: &'static str| div().text_size(px(12.)).line_height(px(17.)).text_color(t.text_muted).child(words);
        let join_focused = self.home_join.read(cx).focus_handle_ref().is_focused(window);

        let compact = window.viewport_size().width < px(900.);
        let action = || card().when(!compact, |d| d.flex_1().flex_basis(relative(0.))).when(compact, |d| d.flex_none());
        let make = action()
            .min_w_0()
            .child(eyebrow("New space"))
            .child(faint("Start from a template for friends, gaming, study and more, or from scratch."))
            .child(
                div()
                    .id("home-new-space")
                    .mt(px(4.))
                    .h(px(44.))
                    .rounded(px(12.))
                    .bg(t.accent)
                    .text_color(t.on_accent)
                    .font_weight(FontWeight::SEMIBOLD)
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.9))
                    .child(icon("plus", 16., t.on_accent))
                    .child("New space")
                    .on_click(cx.listener(|this, _, window, cx| this.open_dialog(Dialog::Make, window, cx))),
            );
        let join = action().min_w_0().child(eyebrow("Join")).child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().child(field_frame(join_focused, cx).child(self.home_join.clone())))
                .child(
                    div()
                        .id("home-join")
                        .flex_none()
                        .h(px(40.))
                        .px(px(14.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(t.border)
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .cursor_pointer()
                        .font_weight(FontWeight::SEMIBOLD)
                        .hover(move |s| s.bg(t.hover()))
                        .child("Join")
                        .child(icon("enter", 15., t.text_secondary))
                        .on_click(cx.listener(|this, _, window, cx| this.join_from_home(window, cx))),
                ),
        );

        spaces.sort_by(|a, b| {
            let (x, y) = (a.note().map(|n| n.last_seen).unwrap_or(0.0), b.note().map(|n| n.last_seen).unwrap_or(0.0));
            y.partial_cmp(&x).unwrap_or(std::cmp::Ordering::Equal)
        });
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0);
        let mut list = div().flex().flex_col().gap(px(4.)).mx(px(-10.));
        for space in &spaces {
            let (count, mentions, direct) = space.unread(|_| false);
            let loud = mentions + direct;
            let room = space.room.id.clone();
            let (name, picture) = {
                let chat = space.chat.lock();
                (chat.log.space_name(), chat.log.space_picture())
            };
            let name = if name.is_empty() { space.note().map(|n| n.title).filter(|t| !t.is_empty()).unwrap_or_else(|| "Unnamed space".into()) } else { name };
            let seen = space.note().map(|n| n.last_seen).unwrap_or(0.0);
            let group = SharedString::from(format!("home-space-{room}"));
            let go = room.clone();
            list = list.child(
                div()
                    .id(group.clone())
                    .group(group.clone())
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .min_h(px(60.))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(12.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.surface_2))
                    .child(div().size(px(42.)).rounded(px(12.)).overflow_hidden().flex_none().child(bar_face(&room, &name, &picture, 42., true, group, cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(div().truncate().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(name))
                            .child(div().truncate().text_size(px(12.)).text_color(t.text_muted).child(when_label(seen, now))),
                    )
                    .when(loud > 0, |d| d.child(pill(loud.to_string(), true, cx)))
                    .when(loud == 0 && count > 0, |d| d.child(pill(count.to_string(), false, cx)))
                    .child(icon("chevron-right", 16., t.text_muted))
                    .on_click(cx.listener(move |this, _, window, cx| this.go(Page::Space(go.clone()), window, cx))),
            );
        }
        if spaces.is_empty() {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .py(px(32.))
                    .child(ghost(96., cx))
                    .child(div().font_weight(FontWeight::BOLD).text_size(px(16.)).child(if registry::listed() { "No spaces yet" } else { "Loading your spaces" }))
                    .when(registry::listed(), |d| d.child(faint("Make one for your friends, or paste an invite."))),
            );
        }

        div().id("home").track_scroll(&self.scroll("home")).flex_1().h_full().overflow_y_scroll().child(
            div()
                .w_full()
                .max_w(px(860.))
                .mx_auto()
                .px(px(28.))
                .pt(px(28.))
                .pb(px(40.))
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(div().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(30.)).child("Your spaces")),
                )
                .child(card().flex_none().child(list))
                .child(div().flex_none().flex().gap(px(16.)).when(compact, |d| d.flex_col()).child(make).child(join)),
        )
    }

    /// Joins the space whose invite was pasted on Home.
    pub fn join_from_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.home_join.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.home_join.update(cx, |f, cx| f.set_text("", cx));
        self.field_a.update(cx, |f, cx| f.set_text(&text, cx));
        self.dialog = Some(Dialog::Join);
        self.submit_dialog(window, cx);
    }

    pub fn render_space(&mut self, space: Arc<Space>, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let channel = self.channel_in(&space);
        self.refresh_messages(&space, &channel);
        let panel = match self.side.clone() {
            Some(side) => Some(self.render_side(&space, side, window, cx)),
            None if self.show_members && !channel.starts_with('@') && self.note_in(&space).is_none() && self.board_in(&space).is_none() => {
                Some(self.render_members(&space, cx).into_any_element())
            }
            None => None,
        };
        let compact = window.viewport_size().width < px(1060.);
        div()
            .relative()
            .flex()
            .flex_1()
            .h_full()
            .min_w_0()
            .child(self.render_rail(&space, &channel, window, cx))
            .child({
                let stage = self.render_stage(&space, window, cx);
                let cameras = self.render_cameras(&space, window, cx);
                let main = if self.board_in(&space).is_some() {
                    self.render_board(&space, window, cx)
                } else if self.note_in(&space).is_some() {
                    self.render_note(&space, window, cx)
                } else {
                    self.render_chat(&space, &channel, window, cx).into_any_element()
                };
                div().relative().flex().flex_col().flex_1().min_w_0().h_full().children(cameras).children(stage).child(main).children(self.render_emoji_panel(cx)).children(self.render_gif_panel(cx))
            })
            .when_some(panel, |d, panel| {
                if compact {
                    // Keep the channel toolbar accessible above the drawer.
                    d.child(div().absolute().top(px(60.)).bottom_0().right_0().occlude().shadow_lg().child(panel))
                } else {
                    d.child(panel)
                }
            })
    }

    fn render_rail(&mut self, space: &Arc<Space>, channel: &str, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let marks = space.note().and_then(|n| n.read).unwrap_or_default();
        let (name, text, voice, directs, unread, may_make, avatars, me_key, notes, auth) = {
            let chat = space.chat.lock();
            let me_key = chat.me.clone();
            let text: Vec<_> = chat.log.channel_list(false).into_iter().filter(|c| chat.log.may_enter(&me_key, &c.name, false)).collect();
            let voice: Vec<_> = chat.log.channel_list(true).into_iter().filter(|c| chat.log.may_enter(&me_key, &c.name, true)).collect();
            (chat.log.space_name(), text, voice, chat.directs(), chat.unread(&marks), chat.can("channels"), chat.log.avatars(), me_key, chat.log.notes(), chat.log.authority())
        };
        let name = if name.is_empty() { "Unnamed space".to_string() } else { name };
        let (status, _) = space.status();
        let syncing = space.syncing();

        // Who stands in each voice channel, by what their sessions say: key, name, session.
        let voice_here = nook_media::voice::voice_of(&space.room.id);
        let my_channel = voice_here.as_ref().and_then(|v| nook_core::space::VoiceLink::channel(&**v));
        let mut in_voice: HashMap<String, Vec<(String, String, String)>> = HashMap::new();
        for peer in space.peers() {
            if peer.key.is_empty() {
                continue;
            }
            if let Some(vc) = space.voice_of(&peer.id) {
                let list = in_voice.entry(vc).or_default();
                if !list.iter().any(|(k, _, _)| *k == peer.key) {
                    list.push((peer.key.clone(), peer.name.clone(), peer.id.clone()));
                }
            }
        }
        if let Some(mine) = &my_channel {
            let list = in_voice.entry(mine.clone()).or_default();
            list.retain(|(k, _, _)| *k != me_key);
            list.push((me_key.clone(), me::display_name(), space.self_id.clone()));
        }

        let mut rail = div().id("channels").track_scroll(&self.scroll("channels")).flex().flex_col().gap(px(1.)).flex_1().overflow_y_scroll().pt(px(6.)).pb(px(12.)).px(px(8.));
        rail = rail.child(self.rail_heading("Channels", may_make.then_some(false), cx));
        for c in text {
            let picked = c.name == channel && self.note_in(space).is_none();
            let u = unread.get(&c.name);
            let news = u.is_some_and(|u| u.count > 0) && !picked;
            let go = c.name.clone();
            let fg = if picked { t.accent_text } else if news { t.text_primary } else { t.text_secondary };
            rail = rail.child(
                self.rail_row(SharedString::from(format!("ch-{}", c.name)), picked, news, cx)
                    .child(channel_mark(if c.media_only { "image" } else { "hash" }, &c.emoji, !c.levels.is_empty(), fg, picked, &t))
                    .child(div().flex_1().min_w_0().truncate().child(if c.label.is_empty() { c.name.clone() } else { c.label.clone() }))
                    .when(c.nsfw, |d| {
                        d.child(div().flex_none().px(px(5.)).border_1().border_color(t.warn().opacity(0.45)).rounded(px(4.)).text_color(if picked { t.accent_text } else { t.warn() }).text_size(px(10.)).line_height(px(15.)).font_weight(FontWeight::BOLD).child("NSFW"))
                    })
                    .children(u.filter(|u| u.mentions > 0).map(|u| pill(u.mentions.to_string(), true, cx)))
                    .when(may_make, |d| {
                        let open = c.name.clone();
                        d.on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, _, window, cx| this.open_channel_settings(open.clone(), false, window, cx)))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| this.pick_channel(go.clone(), window, cx))),
            );
        }
        if !voice.is_empty() || may_make {
            rail = rail.child(self.rail_heading("Voice", may_make.then_some(true), cx));
        }
        for c in voice {
            let people = in_voice.remove(&c.name).unwrap_or_default();
            let here = my_channel.as_deref() == Some(c.name.as_str());
            let join_space = space.clone();
            let join_channel = c.name.clone();
            rail = rail.child(
                self.rail_row(SharedString::from(format!("vc-{}", c.name)), false, false, cx)
                    .when(here, |d| d.bg(t.accent_soft).text_color(t.text_primary).font_weight(FontWeight::SEMIBOLD))
                    .child(channel_mark("volume", &c.emoji, !c.levels.is_empty(), if here { t.text_primary } else { t.text_secondary }, false, &t))
                    .child(div().flex_1().min_w_0().truncate().child(if c.label.is_empty() { c.name.clone() } else { c.label.clone() }))
                    .when(c.no_talking, |d| d.child(icon("mic-off", 13., t.text_muted)))
                    .when(!people.is_empty(), |d| d.child(pill(people.len().to_string(), false, cx)))
                    .on_click(cx.listener(move |this, _, _, cx| this.join_voice(join_space.clone(), join_channel.clone(), cx))),
            );
            for (i, (key, said_name, session)) in people.iter().enumerate() {
                let mine = *key == me_key;
                let shown = if said_name.is_empty() { space.chat.lock().log.names().get(key).cloned().unwrap_or_else(|| "Someone".into()) } else { said_name.clone() };
                let label = if mine { format!("{shown} (you)") } else { shown.clone() };
                let level = auth.level_of(key);
                let colour = t.level_colour(&level.colour).unwrap_or(t.text_secondary);
                let said = space.said_by(key).unwrap_or_default();
                let deaf = said.get("deafened").and_then(|v| v.as_bool()).unwrap_or(false);
                let muted = deaf || said.get("muted").and_then(|v| v.as_bool()).unwrap_or(false);
                let (deaf, muted) = if mine && here { voice_here.as_ref().map(|v| (v.deafened(), v.muted() || v.deafened())).unwrap_or((deaf, muted)) } else { (deaf, muted) };
                let music = said.get("listening").is_some_and(|v| v.is_object());
                let game = said.get("playing").and_then(|v| v.as_str()).is_some_and(|p| !p.is_empty());
                let talking = !muted && voice_here.as_ref().is_some_and(|v| v.talking(session));
                let face = avatar(key, &shown, avatars.get(key).map(String::as_str).unwrap_or(""), 20., cx);
                let who = key.clone();
                rail = rail.child(
                    div()
                        .id(SharedString::from(format!("in-voice-{session}")))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| this.open_dialog(Dialog::Profile(who.clone()), window, cx)))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .min_h(px(30.))
                        .pl(px(28.))
                        .pr(px(8.))
                        .py(px(4.))
                        .when(i == 0, |d| d.mt(px(4.)))
                        .rounded(px(10.))
                        .text_size(px(13.5))
                        .text_color(t.text_secondary)
                        .hover(move |s| s.bg(t.hover()))
                        .child(div().flex_none().size(px(24.)).rounded_full().flex().items_center().justify_center().border_2().border_color(if talking { t.good() } else { gpui::transparent_black() }).child(face))
                        .child(div().flex_1().min_w_0().truncate().text_color(colour).child(label))
                        .when(game, |d| d.child(icon("game", 14., t.text_muted)))
                        .when(music, |d| d.child(icon("music", 13., t.text_muted)))
                        .when(muted, |d| d.child(icon("mic-off", 14., t.danger)))
                        .when(deaf, |d| d.child(icon("headphones-off", 14., t.danger))),
                );
            }
        }
        let screens = voice_here.as_ref().map(|v| v.screens.clone());
        let sharing = screens.as_ref().is_some_and(|s| s.sharing());
        let share_space = space.clone();
        rail = rail.child(self.rail_heading("Screen sharing", None, cx)).child(
            self.rail_row("share-screen".into(), false, false, cx)
                .when(sharing, |d| d.text_color(t.danger))
                .child(icon(if sharing { "stop" } else { "monitor" }, 16., if sharing { t.danger } else { t.text_secondary.opacity(0.75) }))
                .child(div().flex_1().truncate().child(if sharing { "Stop sharing" } else { "Share your screen" }))
                .on_click(cx.listener(move |this, _, window, cx| this.toggle_share(share_space.clone(), window, cx))),
        );
        if let Some(screens) = &screens {
            let peers = space.peers();
            for (session, where_) in screens.sharers() {
                let peer = peers.iter().find(|p| p.id == session);
                let key = peer.map(|p| p.key.clone()).unwrap_or_default();
                let shown = peer.map(|p| p.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Someone".into());
                let on = screens.is_watching(&session);
                let watch = screens.clone();
                let who = session.clone();
                rail = rail.child(
                    self.rail_row(SharedString::from(format!("share-{session}")), false, false, cx)
                        .when(on, |d| d.bg(t.accent_soft).text_color(t.text_primary))
                        .child(avatar(&key, &shown, avatars.get(&key).map(String::as_str).unwrap_or(""), 20., cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .line_height(px(17.))
                                .child(div().truncate().child(shown.clone()))
                                .when(!where_.is_empty(), |d| d.child(div().truncate().text_size(px(11.5)).text_color(t.text_muted).child(format!("in {where_}")))),
                        )
                        .child(div().flex_none().px(px(6.)).rounded(px(4.)).bg(t.danger).text_color(gpui::white()).text_size(px(10.)).line_height(px(16.)).font_weight(FontWeight::BOLD).child("LIVE"))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            if watch.is_watching(&who) {
                                watch.stop_watching(&who);
                            } else {
                                watch.watch(&who);
                            }
                            cx.notify();
                        })),
                );
            }
        }
        rail = rail.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .pt(px(20.))
                .pb(px(4.))
                .pl(px(8.))
                .pr(px(6.))
                .min_h(px(40.))
                .child(div().font_family(DISPLAY).text_size(px(13.)).font_weight(FontWeight::BOLD).text_color(t.text_secondary).child("Notes"))
                .child(
                    div()
                        .id("add-note")
                        .size(px(28.))
                        .my(px(-6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .rounded(px(6.))
                        .hover(move |s| s.bg(t.hover()))
                        .child(icon("plus", 18., t.text_secondary))
                        .on_click(cx.listener(|this, _, window, cx| this.open_dialog(Dialog::NewNote, window, cx))),
                ),
        );
        let open_note = self.note_in(space);
        for note in notes.iter() {
            let title = if note.title.is_empty() { "Untitled".to_string() } else { note.title.clone() };
            let picked = open_note.as_deref() == Some(note.id.as_str());
            let (go_space, go_id) = (space.clone(), note.id.clone());
            rail = rail.child(
                self.rail_row(SharedString::from(format!("note-{}", note.id)), picked, false, cx)
                    .child(icon("file", 16., if picked { t.accent_text } else { t.text_secondary.opacity(0.75) }))
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_note_page(&go_space, go_id.clone(), window, cx))),
            );
        }
        // Whiteboards, kept as notes are.
        let boards = space.chat.lock().log.whiteboards();
        rail = rail.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .pt(px(20.))
                .pb(px(4.))
                .pl(px(8.))
                .pr(px(6.))
                .min_h(px(40.))
                .child(div().font_family(DISPLAY).text_size(px(13.)).font_weight(FontWeight::BOLD).text_color(t.text_secondary).child("Whiteboards"))
                .child(
                    div()
                        .id("add-board")
                        .size(px(28.))
                        .my(px(-6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .rounded(px(6.))
                        .hover(move |s| s.bg(t.hover()))
                        .child(icon("plus", 18., t.text_secondary))
                        .on_click(cx.listener(|this, _, window, cx| this.open_dialog(Dialog::NewBoard, window, cx))),
                ),
        );
        let open_board = self.board_in(space);
        for board in boards.iter() {
            let title = if board.title.is_empty() { "Untitled".to_string() } else { board.title.clone() };
            let picked = open_board.as_deref() == Some(board.id.as_str());
            let (go_space, go_id) = (space.clone(), board.id.clone());
            rail = rail.child(
                self.rail_row(SharedString::from(format!("board-{}", board.id)), picked, false, cx)
                    .child(icon("whiteboard", 16., if picked { t.accent_text } else { t.text_secondary.opacity(0.75) }))
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_board_page(&go_space, go_id.clone(), cx))),
            );
        }
        if !directs.is_empty() {
            rail = rail.child(self.rail_heading("Direct messages", None, cx));
            for d in directs {
                let id = format!("@{}", d.key);
                let picked = id == channel;
                rail = rail.child(
                    self.rail_row(SharedString::from(format!("dm-{}", d.key)), picked, d.unread > 0, cx)
                        .child(avatar(&d.key, &d.name, avatars.get(&d.key).map(String::as_str).unwrap_or(""), 20., cx))
                        .child(div().flex_1().min_w_0().truncate().child(d.name.clone()))
                        .when(d.unread > 0, |r| r.child(pill(d.unread.to_string(), true, cx)))
                        .on_click(cx.listener(move |this, _, window, cx| this.pick_channel(id.clone(), window, cx))),
                );
            }
        }

        div()
            .relative()
            .w(px(264.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(t.pane())
            .child(self.spaces_link(Some(&space.room.id), cx))
            .child(
                div().flex_none().min_h(px(56.)).flex().items_center().pl(px(16.)).pr(px(14.)).child(
                    div()
                        .id("space-title")
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .min_h(px(40.))
                        .mx(px(-8.))
                        .px(px(8.))
                        .rounded(px(10.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.hover()))
                        .child(div().flex_1().min_w_0().truncate().font_family(DISPLAY).font_weight(FontWeight::EXTRA_BOLD).text_size(px(19.)).child(name))
                        .child(icon("chevron-down", 16., t.text_muted))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.space_menu = !this.space_menu;
                            cx.notify();
                        })),
                ),
            )
            .when(syncing || status != nook_core::connection::Status::Open, |d| {
                d.child(div().px(px(16.)).pb(px(4.)).text_size(px(12.)).text_color(t.warn()).child(if syncing { "Catching up…".to_string() } else { format!("{status:?}…") }))
            })
            .child(rail)
            .children(self.render_voice_panel(window, cx))
            .child(self.render_me_panel(Some(space), cx))
            .when(self.space_menu, |d| d.child(self.render_space_menu(may_make, cx)))
    }

    /// You, at the bottom of the rail: your face, name and status, and Settings.
    fn render_me_panel(&mut self, space: Option<&Arc<Space>>, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let (me_key, avatars) = match space {
            Some(space) => {
                let chat = space.chat.lock();
                (chat.me.clone(), chat.log.avatars())
            }
            None => (String::from("you"), Arc::new(HashMap::new())),
        };
        let me_name = me::display_name();
        let my_picture = my_avatar(&avatars, &me_key);
        let mine = crate::status::mine();
        let my_status = mine.text.clone();
        let my_look = crate::status::look(&mine.mode);
        let panel_bg = t.surface_1;
        div()
                    .m(px(8.))
                    .min_h(px(52.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .pl(px(10.))
                    .pr(px(8.))
                    .py(px(8.))
                    .rounded(px(16.))
                    .bg(panel_bg)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .id("me-status")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| this.toggle_status_menu(ev.position(), cx)))
                            .child(
                                div()
                                    .relative()
                                    .mr(px(10.))
                                    .child(avatar(&me_key, &me_name, &my_picture, 32., cx))
                                    .child(div().absolute().right(px(-5.)).bottom(px(-5.)).child(presence_dot(my_look, 12., panel_bg, cx))),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .line_height(px(18.))
                                    .child(div().truncate().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(me_name))
                                    .when(!my_status.is_empty(), |d| d.child(div().truncate().text_size(px(12.)).text_color(t.text_muted).child(my_status))),
                            ),
                    )
                    .child(icon_button("settings", "cog", 19., cx).tooltip(crate::emoji::gpui_tooltip("Your settings")).on_click(cx.listener(|this, _, window, cx| this.open_dialog(Dialog::Settings, window, cx))))
    }

    /// While in voice: where, how the calls are going, and the buttons for it.
    fn render_voice_panel(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = theme(cx);
        let (room, channel) = nook_media::voice::in_voice()?;
        let voice = nook_media::voice::voice_of(&room)?;
        let space = registry::get(&room)?;
        let space_name = { let name = space.chat.lock().log.space_name(); if name.is_empty() { "Unnamed space".to_string() } else { name } };
        let others = nook_core::space::VoiceLink::members_of(&*voice, &channel).into_iter().filter(|id| *id != space.self_id).count();
        let connected = voice.connected();
        let (state, colour) = if others > 0 && connected == 0 { ("Connecting…", t.warn()) } else { ("Connected", t.good()) };
        let muted = voice.muted();
        let deaf = voice.deafened();
        let tool = |id: &'static str, icon_name: &'static str, framed: bool, lit: bool| {
            div()
                .id(id)
                .flex_1()
                .h(px(40.))
                .rounded(px(10.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(framed, |d| d.border_1().border_color(t.border))
                .when(lit, |d| d.bg(t.danger.opacity(0.16)))
                .hover(move |s| s.bg(t.hover()))
                .child(icon(icon_name, 18., if lit { t.danger } else { t.text_secondary }))
        };
        Some(
            div()
                .mx(px(8.))
                .mt(px(8.))
                .p(px(10.))
                .rounded(px(16.))
                .border_1().border_color(colour.opacity(0.35))
                .bg(t.surface_1)
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(icon("signal", 18., colour))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .line_height(px(18.))
                                .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(colour).child(state))
                                .child(div().truncate().text_size(px(12.)).text_color(t.text_muted).child(crate::calls::call_words(&space, &channel).unwrap_or_else(|| format!("{channel} / {space_name}")))),
                        )
                        .child(
                            div()
                                .id("hang-up")
                                .size(px(40.))
                                .rounded(px(10.))
                                .bg(t.danger)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.85))
                                .child(icon("phone-off", 20., t.surface_0))
                                .on_click(cx.listener(|this, _, _, cx| this.leave_voice(cx))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(tool("v-mute", if muted { "mic-off" } else { "mic" }, true, muted).on_click(cx.listener(|this, _, _, cx| this.toggle_mute(cx))))
                        .child(tool("v-deaf", if deaf { "headphones-off" } else { "headphones" }, true, deaf).on_click(cx.listener(|this, _, _, cx| this.toggle_deafen(cx))))
                        .child({
                            let filming = nook_media::camera::on() || self.cameras.starting;
                            let camera_space = space.clone();
                            tool("v-camera", if filming { "video" } else { "video-off" }, false, filming).on_click(cx.listener(move |this, _, _, cx| this.toggle_camera(camera_space.clone(), cx)))
                        })
                        .child({
                            let open = self.sound_menu;
                            let menu = self.render_sound_menu(&space, window, cx);
                            tool("v-music", "music", false, false).relative().when(open, |d| d.bg(t.accent_soft)).children(menu).on_click(cx.listener(|this, _, _, cx| this.toggle_sound_menu(cx)))
                        })
                        .child({
                            let sharing = voice.screens.sharing();
                            let share_space = space.clone();
                            tool("v-screen", if sharing { "stop" } else { "monitor" }, false, sharing).on_click(cx.listener(move |this, _, window, cx| this.toggle_share(share_space.clone(), window, cx)))
                        }),
                )
                .into_any_element(),
        )
    }

    fn render_space_menu(&mut self, _may_make: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let may_keep_space = self.space().is_some_and(|s| crate::space_settings::may_open(&s));
        let t = theme(cx);
        let item = |id: &'static str, icon_name: &'static str, label: &'static str, danger: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(36.))
                .px(px(10.))
                .rounded(px(7.))
                .cursor_pointer()
                .text_size(px(14.))
                .text_color(if danger { t.danger } else { t.text_primary })
                .hover(move |s| s.bg(t.hover()))
                .child(icon(icon_name, 16., if danger { t.danger } else { t.text_secondary }))
                .child(label)
        };
        div()
            .id("space-menu")
            .absolute()
            .top(px(104.))
            .left(px(8.))
            .right(px(8.))
            .p(px(6.))
            .rounded(px(14.))
            .bg(t.surface_1)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(1.))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.space_menu = false;
                cx.notify();
            }))
            .child(item("menu-invite", "user-plus", "Invite people", false).on_click(cx.listener(|this, _, window, cx| {
                this.space_menu = false;
                this.open_dialog(Dialog::Invite, window, cx);
            })))
            .when(may_keep_space, |d| {
                d.child(item("menu-space-settings", "settings", "Space settings", false).on_click(cx.listener(|this, _, window, cx| {
                    this.space_menu = false;
                    this.open_space_settings(None, None, window, cx);
                })))
            })
            .child(item("menu-leave", "leave", "Leave the space", true).on_click(cx.listener(|this, _, window, cx| {
                this.space_menu = false;
                this.open_dialog(Dialog::LeaveSpace, window, cx);
            })))
    }

    fn rail_heading(&self, text: &str, add: Option<bool>, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(4.))
            .pt(px(14.))
            .pb(px(4.))
            .pl(px(8.))
            .pr(px(6.))
            .min_h(px(40.))
            .child(div().font_family(DISPLAY).text_size(px(13.)).font_weight(FontWeight::BOLD).text_color(t.text_secondary).child(text.to_string()))
            .children(add.map(|voice| {
                div()
                    .id(SharedString::from(format!("add-{voice}")))
                    .size(px(28.))
                    .my(px(-6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .rounded(px(6.))
                    .hover(move |s| s.bg(t.hover()))
                    .child(icon("plus", 18., t.text_secondary))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_dialog(Dialog::NewChannel { voice }, window, cx)))
            }))
    }

    fn rail_row(&self, id: SharedString, picked: bool, news: bool, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = theme(cx);
        div()
            .id(id)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(7.))
            .min_h(px(38.))
            .px(px(10.))
            .py(px(4.))
            .rounded(px(10.))
            .cursor_pointer()
            .text_size(px(15.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(t.text_secondary)
            .when(picked, |d| d.bg(t.accent_soft).text_color(t.text_primary).font_weight(FontWeight::SEMIBOLD))
            .when(news && !picked, |d| d.text_color(t.text_primary).font_weight(FontWeight::SEMIBOLD).child(div().absolute().left(px(-8.)).top(px(15.)).w(px(4.)).h(px(8.)).rounded_r(px(4.)).bg(t.text_primary)))
            .when(!picked, |d| d.hover(move |s| s.bg(t.hover())))
    }

    fn render_members(&mut self, space: &Arc<Space>, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let mut online = space.online();
        let me_key = space.chat.lock().me.clone();
        online.insert(me_key.clone());
        let (members, names, avatars, roles, auth, bots) = {
            let chat = space.chat.lock();
            (chat.members(), chat.log.names(), chat.log.avatars(), (), chat.log.authority(), chat.log.bots())
        };
        let founder = space.chat.lock().founder().to_string();
        let name_of = |k: &str| names.get(k).cloned().unwrap_or_else(|| format!("Someone {}", &k[..6.min(k.len())]));
        // As the web client groups them: each level online, highest first, then Online, Offline, Bots.
        let mut groups: Vec<(String, f64, Vec<String>)> = Vec::new();
        for key in members.iter() {
            let mine = *key == me_key;
            if auth.is_kicked(key) && !mine {
                continue;
            }
            let here = online.contains(key);
            let level = auth.level_of(key);
            let plain = level.id == nook_core::log::MEMBER;
            let bot = bots.contains_key(key.as_str()) && !mine;
            let (id, rank) = if bot {
                (":bots".to_string(), -3.0)
            } else if !here {
                (":offline".into(), -2.0)
            } else if plain {
                (":online".into(), -1.0)
            } else {
                (level.id.clone(), level.rank)
            };
            match groups.iter_mut().find(|g| g.0 == id) {
                Some(g) => g.2.push(key.clone()),
                None => groups.push((id, rank, vec![key.clone()])),
            }
        }
        let title_of = |id: &str| -> String {
            match id {
                ":bots" => "Bots".into(),
                ":offline" => "Offline".into(),
                ":online" => "Online".into(),
                other => auth.level(other).map(|l| l.name.clone()).unwrap_or_default(),
            }
        };
        groups.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then_with(|| title_of(&a.0).cmp(&title_of(&b.0))));
        let mut list = div().id("members").track_scroll(&self.scroll("members")).flex().flex_col().gap(px(1.)).flex_1().overflow_y_scroll().pt(px(6.)).pb(px(12.)).px(px(8.));
        for (id, _, mut keys) in groups {
            keys.sort_by(|a, b| (*b == me_key).cmp(&(*a == me_key)).then_with(|| auth.level_of(b).rank.partial_cmp(&auth.level_of(a).rank).unwrap_or(std::cmp::Ordering::Equal)).then_with(|| name_of(a).to_lowercase().cmp(&name_of(b).to_lowercase())));
            list = list.child(
                div().pt(px(20.)).pb(px(4.)).pl(px(8.)).min_h(px(40.)).font_family(DISPLAY).text_size(px(13.)).font_weight(FontWeight::BOLD).text_color(t.text_secondary).child(format!("{} · {}", title_of(&id), keys.len())),
            );
            for key in keys {
                let mine = key == me_key;
                let here = online.contains(&key);
                let bot = bots.contains_key(key.as_str()) && !mine;
                let name = name_of(&key);
                let label = if mine { format!("{name} (you)") } else { name.clone() };
                let level = auth.level_of(&key);
                let colour = t.level_colour(&level.colour).unwrap_or_else(|| t.name_colour(&key));
                let said = if here { space.said_by(&key).unwrap_or_default() } else { Default::default() };
                let doing = person_doing(&said, &t);
                let look = presence_look(&said, here);
                let who = key.clone();
                let pane = t.pane();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("m-{key}")))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(10.))
                        .min_h(px(44.))
                        .pl(px(8.))
                        .pr(px(6.))
                        .py(px(5.))
                        .rounded(px(10.))
                        .text_size(px(14.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.hover()))
                        .when(!here && !bot, |d| d.opacity(0.45))
                        .child(
                            div()
                                .relative()
                                .flex_none()
                                .child(avatar(&key, &name, avatars.get(key.as_str()).map(String::as_str).unwrap_or(""), 32., cx))
                                .when(bot, |d| d.child(div().absolute().right(px(-5.)).bottom(px(-5.)).size(px(21.)).rounded(px(11.)).bg(pane).flex().items_center().justify_center().child(div().size(px(17.)).rounded(px(9.)).bg(t.brand).flex().items_center().justify_center().child(icon("bot", 11., t.on_brand)))))
                                .when(here && !bot, |d| d.child(div().absolute().right(px(-5.)).bottom(px(-5.)).child(presence_dot(look, 12., pane, cx)))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .line_height(px(18.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .min_w_0()
                                        .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).text_color(colour).child(label))
                                        .when(key == founder, |d| d.child(icon("crown", 12., t.warn()))),
                                )
                                .children(doing),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| this.open_dialog(Dialog::Profile(who.clone()), window, cx))),
                );
            }
        }
        div().w(px(248.)).h_full().flex_none().flex().flex_col().bg(t.pane())
            .border_l_1().border_color(t.border)
            .child(
                div().flex().items_center().justify_between().h(px(60.)).flex_none().px(px(14.))
                    .child(div().font_family(DISPLAY).font_weight(FontWeight::BOLD).child("People"))
                    .child(icon_button("close-people", "close", 16., cx).on_click(cx.listener(|this, _, _, cx| {
                        this.show_members = false;
                        cx.notify();
                    }))),
            )
            .child(list)
    }

    /// The window's own title bar, as the desktop app draws it: Nook's mark, the title in the
    /// middle with the space's face before it, and square window buttons at the right.
    pub fn render_title_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let (face, words): (Option<AnyElement>, String) = match self.space() {
            _ if self.welcomed && self.settings_open() => (None, "Settings".into()),
            Some(space) if self.welcomed => {
                let channel = self.channel_in(&space);
                let (name, picture, words) = {
                    let chat = space.chat.lock();
                    let words = match channel.strip_prefix('@') {
                        Some(key) => chat.log.names().get(key).cloned().unwrap_or_else(|| key.chars().take(8).collect()),
                        None => format!("#{channel}"),
                    };
                    (chat.log.space_name(), chat.log.space_picture(), words)
                };
                let (_, mentions, _) = space.unread(|_| false);
                let words = if mentions > 0 { format!("({mentions}) {words}") } else { words };
                (Some(crate::widgets::space_face(&space.room.id, &name, &picture, 18., cx)), words)
            }
            _ if self.welcomed && !self.came_over => (None, "Home".into()),
            _ => (None, String::new()),
        };
        let maximized = window.is_maximized();
        // The glyph lights with the button it is in.
        // Plain buttons, not Windows' own: its caption buttons lose the click to the drag strip.
        let glyph_button = |id: &'static str, glyph: &'static str, close: bool| {
            let group = SharedString::from(format!("winctl-{id}"));
            let normal = t.text_secondary;
            let lit: gpui::Hsla = if close { gpui::white() } else { t.text_primary };
            let hover_bg: gpui::Hsla = if close { gpui::rgb(0xe81123).into() } else { t.text_primary.opacity(0.06) };
            div()
                .id(id)
                .group(group.clone())
                .w(px(46.))
                .h_full()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                // In front of the strip that drags the window, or Windows takes the click for a drag.
                .occlude()
                .hover(move |s| s.bg(hover_bg))
                .child(gpui::svg().path(SharedString::from(format!("icons/{glyph}.svg"))).size(px(10.)).text_color(normal).group_hover(group, move |s| s.text_color(lit)))
        };
        // An X11 desktop that cannot leave the frame to the app puts its own buttons on it.
        let framed = cfg!(target_os = "linux") && matches!(window.window_decorations(), gpui::Decorations::Server);
        div()
            .id("title-bar")
            .relative()
            .flex_none()
            .h(px(32.))
            .w_full()
            .flex()
            .items_center()
            .bg(t.surface_bar)
            .text_color(t.text_muted)
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .child({
                let drag = div().id("title-drag").absolute().inset_0().window_control_area(gpui::WindowControlArea::Drag);
                // A Mac zooms the window on a double click of its title bar, as the person set it to.
                #[cfg(target_os = "macos")]
                let drag = drag.on_click(|e, window, _| {
                    if e.click_count() == 2 {
                        window.titlebar_double_click();
                    }
                });
                // Linux has no strip of its own to drag by: the first move with the button down takes
                // the window along.
                #[cfg(target_os = "linux")]
                let drag = drag
                    .on_mouse_move(|e, window, _| {
                        if e.pressed_button == Some(gpui::MouseButton::Left) {
                            window.start_window_move();
                        }
                    })
                    .on_click(|e, window, _| {
                        if e.click_count() == 2 {
                            window.zoom_window();
                        }
                    });
                drag
            })
            // A Mac's own close, minimize and zoom buttons sit at the left, so the mark does not.
            .child(div().flex_1().min_w_0().flex().items_center().pl(px(12.)).children((!cfg!(target_os = "macos")).then(|| app_mark(16.))))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().max_w(px(600.)).flex().items_center().gap(px(6.)).children(face).child(div().min_w_0().truncate().child(words))),
            )
            .children(match crate::update::state() {
                crate::update::State::Idle => None,
                state => {
                    let (label, ready) = match &state {
                        crate::update::State::Ready(v) => (format!("Nook {v} is ready · Restart"), true),
                        crate::update::State::Manual(v) => (format!("Nook {v} is out · Get it"), false),
                        crate::update::State::Idle => unreachable!(),
                    };
                    Some(
                        div()
                            .id("update-pill")
                            .occlude()
                            .relative()
                            .mr(px(8.))
                            .px(px(10.))
                            .py(px(3.))
                            .rounded_full()
                            .bg(t.accent)
                            .text_color(t.on_accent)
                            .cursor_pointer()
                            .child(label)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                if ready {
                                    crate::update::restart(cx);
                                } else {
                                    cx.open_url(crate::update::RELEASES);
                                }
                            })),
                    )
                }
            })
            .children((!cfg!(target_os = "macos") && !framed).then(|| {
                div()
                    .relative()
                    .h_full()
                    .flex()
                    .child(glyph_button("win-min", "win-min", false).on_click(|_, window, _| window.minimize_window()))
                    .child(glyph_button("win-max", if maximized { "win-restore" } else { "win-max" }, false).on_click(|_, window, _| {
                        if window.is_maximized() {
                            restore_window(window);
                        } else {
                            window.zoom_window();
                        }
                    }))
                    .child(glyph_button("win-close", "win-close", true).on_click(|_, window, _| {
                        if crate::tray::keeps_in_tray() && crate::tray::running() {
                            crate::tray::hide(window);
                        } else {
                            window.remove_window();
                        }
                    }))
            }))
            .into_any_element()
    }

    pub fn render_dialog(&mut self, dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let a_focused = self.field_a.read(cx).focus_handle_ref().is_focused(window);
        let b_focused = self.field_b.read(cx).focus_handle_ref().is_focused(window);
        let (title, about, go): (String, String, Option<&str>) = match &dialog {
            Dialog::Join => ("Join a space".into(), "Paste the invite link somebody sent you.".into(), Some("Join")),
            Dialog::Password { .. } => ("This space is locked".into(), "It needs its password as well as its link.".into(), Some("Open")),
            Dialog::Make => ("Make a space".into(), "Pick where to start, and give it a name. You can change all of it later.".into(), Some(if self.getting_template { "Getting it…" } else { "Make it" })),
            Dialog::Settings => ("Settings".into(), String::new(), Some("Save")),
            Dialog::NewChannel { voice } => (if *voice { "New voice channel".into() } else { "New channel".into() }, String::new(), Some("Make it")),
            Dialog::Topic => ("Channel topic".into(), "A line about what goes here.".into(), Some("Save")),
            Dialog::Invite => ("Invite people".into(), "Anyone with this link can join. Send it somewhere private.".into(), None),
            Dialog::DeleteAccount => (
                "Delete your account?".into(),
                "Your account goes from this computer, your other devices and your servers: your list of spaces and your settings. Your name in every space becomes Deleted user. Messages you sent stay where people can read them. It cannot be undone, and a backup file of it stops working.".into(),
                Some(if self.deleting_account { "Deleting…" } else { "Delete account" }),
            ),
            Dialog::LeaveSpace => {
                let name = self.space().map(|s| s.chat.lock().log.space_name()).filter(|n| !n.is_empty()).unwrap_or_else(|| "this space".into());
                (format!("Are you sure you want to leave {name}?"), "It goes from your list on every device. To come back, you need its invite link.".into(), Some("Yes, leave"))
            }
            Dialog::Profile(_) => (String::new(), String::new(), None),
            Dialog::NewNote => ("New note".into(), "What should the note be called?".into(), Some("Make it")),
            Dialog::Poll => ("Ask a poll".into(), String::new(), Some("Ask")),
            Dialog::StatusWords => ("What are you up to?".into(), "Everybody in your spaces sees it under your name.".into(), Some("Save")),
            Dialog::RenameNote => ("Rename the note".into(), String::new(), Some("Save")),
            Dialog::DeleteNote => ("Delete this note?".into(), "It goes for everybody in this space.".into(), Some("Delete")),
            Dialog::NewBoard => ("New whiteboard".into(), "What should the whiteboard be called?".into(), Some("Make it")),
            Dialog::RenameBoard => ("Rename the whiteboard".into(), String::new(), Some("Save")),
            Dialog::DeleteBoard => ("Delete this whiteboard?".into(), "It goes for everybody in this space, with all that is drawn on it.".into(), Some("Delete")),
            Dialog::BoardWords => ("Write on the board".into(), String::new(), Some("Put it on")),
        };
        let mut card = div()
            .id("dialog")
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
            .on_click(|_, _, cx| cx.stop_propagation());
        if !title.is_empty() {
            card = card.child(div().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(22.)).line_height(px(28.)).child(title));
        }
        if !about.is_empty() {
            card = card.child(div().text_color(t.text_secondary).text_size(px(14.)).child(about));
        }
        match &dialog {
            Dialog::Make => {
                let caption = |text: &'static str| div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_secondary).child(text);
                let picked = self.make_template;
                let mut grid = div().flex().flex_wrap().gap(px(8.));
                for template in nook_core::templates::TEMPLATES {
                    let on = template.id == picked;
                    grid = grid.child(
                        div()
                            .id(SharedString::from(format!("tpl-{}", template.id)))
                            .w(px(214.))
                            .p(px(10.))
                            .rounded(px(10.))
                            .border_1()
                            .border_color(if on { t.accent } else { t.border })
                            .bg(if on { t.accent_soft } else { t.surface_2 })
                            .cursor_pointer()
                            .hover(|s| s.border_color(t.border_strong))
                            .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(template.title))
                            .child(div().text_size(px(12.)).line_height(px(16.)).text_color(t.text_muted).child(template.about))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.make_template = template.id;
                                let hint = if template.id == "scratch" { "Name your space" } else { template.example };
                                this.field_a.update(cx, |f, cx| f.set_placeholder(hint.to_string(), cx));
                                cx.notify();
                            })),
                    );
                }
                card = card
                    .w(px(500.))
                    .child(grid)
                    .child(caption("Its name"))
                    .child(field_frame(a_focused, cx).child(self.field_a.clone()))
                    .child(caption("Or bring a Discord server's channels and roles, from its template link"))
                    .child(field_frame(b_focused, cx).child(self.field_b.clone()));
            }
            Dialog::Join | Dialog::Password { .. } | Dialog::NewChannel { .. } | Dialog::Topic | Dialog::NewNote | Dialog::StatusWords | Dialog::RenameNote | Dialog::NewBoard | Dialog::RenameBoard | Dialog::BoardWords => {
                card = card.child(field_frame(a_focused, cx).child(self.field_a.clone()));
            }
            Dialog::Poll => {
                let caption = |text: &'static str| div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_secondary).child(text);
                card = card
                    .child(caption("The question"))
                    .child(field_frame(a_focused, cx).child(self.field_a.clone()))
                    .child(caption("The answers, separated by commas"))
                    .child(field_frame(b_focused, cx).child(self.field_b.clone()));
            }
            Dialog::Settings => {
                let mode = theme::mode(cx);
                let me_key = me::identity().pubkey.clone();
                let picture = nook_core::store::store().get("nook.avatar.v1").unwrap_or_else(|| {
                    registry::all().iter().map(|s| { let chat = s.chat.lock(); chat.avatar_of(&chat.me) }).find(|p| !p.is_empty()).unwrap_or_default()
                });
                let cover = nook_core::store::store().get("nook.cover.v1").unwrap_or_else(|| {
                    registry::all().iter().map(|s| { let chat = s.chat.lock(); chat.cover_of(&chat.me) }).find(|p| !p.is_empty()).unwrap_or_default()
                });
                let has_picture = !picture.is_empty();
                let has_cover = !cover.is_empty();
                let strip = match crate::widgets::picture(&cover) {
                    Some(image) => div().w_full().h(px(92.)).rounded(px(12.)).overflow_hidden().child(gpui::img(image).size_full().rounded(px(12.)).object_fit(gpui::ObjectFit::Cover)).into_any_element(),
                    None => div()
                        .w_full()
                        .h(px(92.))
                        .rounded(px(12.))
                        .bg(t.surface_2)
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(6.))
                        .text_size(px(13.))
                        .text_color(t.text_secondary)
                        .child(icon("image", 16., t.text_secondary))
                        .child("Add a cover image")
                        .into_any_element(),
                };
                card = card
                    .child(label("Name, picture and cover", cx))
                    .child(div().id("pick-cover").cursor_pointer().child(strip).on_click(cx.listener(|this, _, _, cx| this.choose_picture(true, cx))))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(div().id("pick-face").cursor_pointer().child(avatar(&me_key, &me::display_name(), &picture, 56., cx)).on_click(cx.listener(|this, _, _, cx| this.choose_picture(false, cx))))
                            .child(button("change-face", "Change picture", Kind::Secondary, cx).on_click(cx.listener(|this, _, _, cx| this.choose_picture(false, cx))))
                            .when(has_picture, |row| {
                                row.child(button("remove-face", "Remove", Kind::Ghost, cx).on_click(cx.listener(|this, _, _, cx| {
                                    this.set_picture(false, None);
                                    cx.notify();
                                })))
                            })
                            .when(has_cover, |row| {
                                row.child(button("remove-cover", "Remove cover", Kind::Ghost, cx).on_click(cx.listener(|this, _, _, cx| {
                                    this.set_picture(true, None);
                                    cx.notify();
                                })))
                            }),
                    )
                    .child(label("Your name", cx))
                    .child(field_frame(a_focused, cx).child(self.field_a.clone()))
                    .child(label("Server for new spaces", cx))
                    .child(field_frame(b_focused, cx).child(self.field_b.clone()))
                    .child(label("Look", cx))
                    .child(div().flex().gap(px(8.)).children([("System", Mode::System), ("Light", Mode::Light), ("Dark", Mode::Dark)].into_iter().map(|(name, m)| {
                        button(SharedString::from(format!("mode-{name}")), name, if m == mode { Kind::Accent } else { Kind::Secondary }, cx).on_click(cx.listener(move |_, _, window, cx| theme::set_mode(m, window, cx)))
                    })));
            }
            Dialog::Invite => {
                if let Some(space) = self.space() {
                    let pass = space.note().and_then(|n| n.pass).unwrap_or_default();
                    let link = room_link(&space.secret, space.locked, &space.server, &pass);
                    let copy = link.clone();
                    card = card
                        .child(div().px(px(12.)).py(px(10.)).rounded(px(10.)).bg(t.surface_2).text_size(px(13.)).font_family(theme::mono()).child(link))
                        .when(space.locked, |c| c.child(div().text_size(px(13.)).text_color(t.text_muted).child("They'll need the password too: send it another way.")))
                        .child(button("copy-link", "Copy link", Kind::Accent, cx).on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                            this.say("Link copied.", cx);
                        })));
                }
            }
            Dialog::Profile(key) => {
                if let Some(space) = self.space() {
                    let me_key = space.chat.lock().me.clone();
                    let who = key.clone();
                    let mine = *key == me_key;
                    card = card
                        .max_h(window.viewport_size().height - px(48.))
                        .overflow_y_scroll()
                        .child(self.render_profile_card(&space, key, cx))
                        .when(mine, |c| {
                            c.child(button("edit-profile", "Edit profile", Kind::Secondary, cx).on_click(cx.listener(|this, _, window, cx| {
                                this.dialog = None;
                                this.open_settings(Some("profile"), window, cx);
                            })))
                        })
                        .when(*key != me_key, |c| {
                            c.child(button("dm", "Message", Kind::Accent, cx).on_click(cx.listener(move |this, _, window, cx| {
                                this.dialog = None;
                                this.pick_channel(format!("@{who}"), window, cx);
                            })))
                        });
                    if *key != me_key {
                        card = card.child(self.hearing_controls(key, cx));
                    }
                }
            }
            Dialog::LeaveSpace | Dialog::DeleteNote | Dialog::DeleteBoard | Dialog::DeleteAccount => {}
        }
        card = card.children(self.error.clone().map(|e| div().text_size(px(14.)).text_color(t.danger).child(e)));
        let danger = matches!(dialog, Dialog::LeaveSpace | Dialog::DeleteNote | Dialog::DeleteBoard | Dialog::DeleteAccount);
        card = card.child(
            div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .child(button("cancel", if go.is_some() { "Cancel" } else { "Close" }, Kind::Ghost, cx).on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx))))
                .children(go.map(|go| button("go", go, if danger { Kind::Danger } else { Kind::Primary }, cx).on_click(cx.listener(|this, _, window, cx| this.submit_dialog(window, cx))))),
        );
        div()
            .id("scrim")
            .absolute()
            .inset_0()
            .occlude()
            .bg(t.scrim)
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx)))
            .child(card)
            .into_any_element()
    }
}

/// Nook's own mark, as the app icon draws it: the ghost on a dark rounded square.
fn app_mark(size: f32) -> impl IntoElement {
    let inner = size * 0.72;
    let layer = |name: &str, colour: gpui::Hsla| gpui::svg().path(SharedString::from(format!("icons/{name}.svg"))).absolute().top_0().left_0().size(px(inner)).text_color(colour);
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size / 4.))
        .bg(gpui::rgb(0x151518))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .relative()
                .size(px(inner))
                .child(layer("ghost-body", gpui::rgb(0xFBF7EF).into()))
                .child(layer("ghost-eyes", gpui::rgb(0x151518).into()))
                .child(layer("ghost-cheeks", gpui::rgb(0xFF8A5B).into())),
        )
}

/// A channel's mark: its emoji, or an icon, with a small lock when it is kept to some levels.
fn channel_mark(icon_name: &str, emoji: &str, kept: bool, colour: gpui::Hsla, picked: bool, t: &crate::theme::Theme) -> AnyElement {
    let mark = if emoji.is_empty() {
        div().flex_none().child(icon(icon_name, 16., if picked { colour } else { colour.opacity(0.75) })).into_any_element()
    } else {
        div().flex_none().w(px(16.)).text_size(px(14.)).line_height(px(16.)).flex().justify_center().child(emoji.to_string()).into_any_element()
    };
    if !kept {
        return mark;
    }
    div()
        .relative()
        .flex_none()
        .child(mark)
        .child(div().absolute().right(px(-4.)).bottom(px(-3.)).p(px(1.)).rounded(px(6.)).bg(t.surface_0).child(icon("lock", 9., t.text_secondary)))
        .into_any_element()
}

/// The dot a person's presence shows: good, warn, bad, or idle for a ring.
pub fn presence_look(said: &serde_json::Map<String, serde_json::Value>, here: bool) -> &'static str {
    if !here {
        return "idle";
    }
    match said.get("status").and_then(|v| v.as_str()).unwrap_or("online") {
        "dnd" => "bad",
        "invisible" => "idle",
        "idle" => "warn",
        _ if said.get("away").and_then(|v| v.as_bool()).unwrap_or(false) => "warn",
        _ => "good",
    }
}

/// What a person is up to, under their name: sharing, their status, a game, a song, or voice.
fn person_doing(said: &serde_json::Map<String, serde_json::Value>, t: &crate::theme::Theme) -> Option<AnyElement> {
    let line = |icon_name: Option<&str>, text: String, colour: gpui::Hsla| {
        div()
            .flex()
            .items_center()
            .gap(px(5.))
            .min_w_0()
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(colour)
            .children(icon_name.map(|n| icon(n, 12., colour)))
            .child(div().min_w_0().truncate().child(text))
            .into_any_element()
    };
    if said.get("sharing").is_some_and(|v| v.as_bool() == Some(true) || v.is_string()) {
        return Some(line(None, "Sharing their screen".into(), t.danger));
    }
    if let Some(text) = said.get("statusText").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
        return Some(line(None, text.trim().to_string(), t.text_secondary));
    }
    if let Some(game) = said.get("playing").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        return Some(line(Some("game"), format!("Playing {game}"), t.text_secondary));
    }
    if let Some(song) = said.get("listening").and_then(|v| v.as_object()) {
        let title = song.get("t").and_then(|v| v.as_str()).unwrap_or("").trim();
        if !title.is_empty() {
            return Some(line(Some("music"), title.to_string(), t.text_secondary));
        }
    }
    let voice = said.get("voice").and_then(|v| v.as_str()).map(nook_core::clean::clean_channel).filter(|s| !s.is_empty())?;
    Some(line(Some("volume-low"), if voice.starts_with("call:") { "In a call".into() } else { format!("In {voice}") }, t.text_muted))
}

/// Your own picture: what the space knows, or what this device keeps.
fn my_avatar(avatars: &std::collections::HashMap<String, String>, me: &str) -> String {
    // As the web app: the picture you chose here first, then the one a space has for you.
    nook_core::store::store().get("nook.avatar.v1").unwrap_or_else(|| avatars.get(me).cloned().unwrap_or_default())
}

/// The edges the window is resized by, on Linux, where the app draws its own frame.
#[cfg(target_os = "linux")]
pub fn window_edges(window: &Window) -> Option<impl IntoElement> {
    use gpui::{CursorStyle, ResizeEdge};
    if window.is_maximized() || window.is_fullscreen() || matches!(window.window_decorations(), gpui::Decorations::Server) {
        return None;
    }
    let (thin, corner) = (px(5.), px(12.));
    let edge = |name: &'static str, edge: ResizeEdge, cursor: CursorStyle| {
        div().id(name).absolute().occlude().cursor(cursor).on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            window.start_window_resize(edge);
        })
    };
    Some(
        div()
            .absolute()
            .inset_0()
            .child(edge("edge-t", ResizeEdge::Top, CursorStyle::ResizeUpDown).top_0().left_0().right_0().h(px(3.)))
            .child(edge("edge-b", ResizeEdge::Bottom, CursorStyle::ResizeUpDown).bottom_0().left_0().right_0().h(thin))
            .child(edge("edge-l", ResizeEdge::Left, CursorStyle::ResizeLeftRight).top_0().bottom_0().left_0().w(thin))
            .child(edge("edge-r", ResizeEdge::Right, CursorStyle::ResizeLeftRight).top_0().bottom_0().right_0().w(px(3.)))
            .child(edge("edge-tl", ResizeEdge::TopLeft, CursorStyle::ResizeUpLeftDownRight).top_0().left_0().size(px(6.)))
            .child(edge("edge-tr", ResizeEdge::TopRight, CursorStyle::ResizeUpRightDownLeft).top_0().right_0().size(px(4.)))
            .child(edge("edge-bl", ResizeEdge::BottomLeft, CursorStyle::ResizeUpRightDownLeft).bottom_0().left_0().size(corner))
            .child(edge("edge-br", ResizeEdge::BottomRight, CursorStyle::ResizeUpLeftDownRight).bottom_0().right_0().size(corner)),
    )
}

/// Back from maximized to the size it was: gpui only maximizes.
fn restore_window(window: &Window) {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = HasWindowHandle::window_handle(window) {
            if let RawWindowHandle::Win32(h) = handle.as_raw() {
                unsafe {
                    windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow(h.hwnd.get() as _, windows_sys::Win32::UI::WindowsAndMessaging::SW_RESTORE);
                }
            }
        }
    }
    #[cfg(not(windows))]
    window.zoom_window();
}

/// When a space was last opened, in words: today, yesterday, 4 days ago, or the date.
fn when_label(at_ms: f64, now_ms: f64) -> String {
    if at_ms <= 0.0 {
        return "not opened yet".into();
    }
    let days = ((now_ms - at_ms) / 86_400_000.0).floor() as i64;
    match days {
        i64::MIN..=0 => "today".into(),
        1 => "yesterday".into(),
        2..=29 => format!("{days} days ago"),
        _ => {
            let secs = (at_ms / 1000.0) as i64;
            chrono::DateTime::from_timestamp(secs, 0).map(|d| d.with_timezone(&chrono::Local).format("%-d %b %Y").to_string()).unwrap_or_default()
        }
    }
}
