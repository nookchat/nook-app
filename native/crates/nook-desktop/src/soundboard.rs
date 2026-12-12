//! The soundboard: a panel above the sound button while in a voice channel, with every sound to
//! press. Adding sounds, changing them and who may use them is in Space settings.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{anchored, deferred, div, prelude::*, px, AnyElement, Context, FontWeight, SharedString, Window};
use nook_core::log::{BoardGroup, BoardSound, MEMBER};
use nook_core::space::Space;

use crate::app::{NookApp, Page};
use crate::settings::{note, switch_row};
use crate::theme::{theme, DISPLAY};
use crate::widgets::{button, icon, icon_button, Kind};

/// Sounds in no group first, then each group in its order.
fn sections(space: &Space) -> Vec<(Option<BoardGroup>, Vec<BoardSound>)> {
    let (sounds, groups) = {
        let chat = space.chat.lock();
        (chat.log.board_sounds(), chat.log.board_groups())
    };
    let mut out = vec![(None, sounds.iter().filter(|s| s.group.is_empty() || !groups.iter().any(|g| g.id == s.group)).cloned().collect())];
    for g in groups.iter() {
        out.push((Some(g.clone()), sounds.iter().filter(|s| s.group == g.id).cloned().collect()));
    }
    out
}

/// The space you are in voice in: where a sound goes.
fn voice_space() -> Option<Arc<Space>> {
    nook_media::voice::in_voice().and_then(|(room, _)| nook_core::registry::get(&room))
}

impl NookApp {
    pub fn open_sound_menu(&mut self, cx: &mut Context<Self>) {
        let Some(space) = voice_space() else {
            return self.say("Join a voice channel to play sounds. Only the people in it hear them.", cx);
        };
        crate::sounds::warm(&space);
        self.sound_menu = true;
        cx.notify();
    }

    pub fn close_sound_menu(&mut self, cx: &mut Context<Self>) {
        self.sound_menu = false;
        self.sound_menu_closed = Some(Instant::now());
        cx.notify();
    }

    pub fn toggle_sound_menu(&mut self, cx: &mut Context<Self>) {
        // The same press already closed it, by landing outside it.
        if self.sound_menu_closed.take().is_some_and(|at| at.elapsed() < Duration::from_millis(400)) {
            return;
        }
        if self.sound_menu {
            self.close_sound_menu(cx);
        } else {
            self.open_sound_menu(cx);
        }
    }

    /// Plays a sound to the voice channel you are in, whichever space that is in.
    pub fn play_sound(&mut self, board_id: &str, cx: &mut Context<Self>) {
        let Some(space) = voice_space().or_else(|| self.space()) else { return };
        if let Err(why) = crate::sounds::send(&space, board_id) {
            self.say(why, cx);
        }
    }

    /// One sound: pressed to play it, or in Space settings to change it. A right click plays it to
    /// you alone.
    fn sound_tile(&self, space: &Arc<Space>, s: &BoardSound, changing: bool, live: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let (sound, heard, room) = (s.clone(), s.id.clone(), space.clone());
        div()
            .id(SharedString::from(format!("{}-{}", if changing { "keep" } else { "sound" }, s.id)))
            .flex()
            .items_center()
            .gap(px(7.))
            .w(px(if changing { 168. } else { 150. }))
            .h(px(40.))
            .px(px(10.))
            .rounded(px(10.))
            .bg(t.surface_2)
            .text_size(px(13.5))
            .font_weight(FontWeight::MEDIUM)
            .when(live, |d| d.cursor_pointer().hover(|s| s.bg(t.accent_soft)).active(|s| s.opacity(0.7)))
            .when(!live, |d| d.opacity(0.5))
            .child(div().flex_none().text_size(px(16.)).child(if s.emoji.is_empty() { "🔊".to_string() } else { s.emoji.clone() }))
            .child(div().flex_1().min_w_0().truncate().child(s.label.clone()))
            .when(changing && live, |d| d.child(icon("edit", 12., t.text_muted)))
            .when(live, |d| {
                d.on_click(cx.listener(move |this, _, window, cx| {
                    if changing {
                        this.edit_sound(&sound, window, cx);
                    } else {
                        this.play_sound(&sound.id, cx);
                    }
                }))
            })
            .on_mouse_down(gpui::MouseButton::Right, move |_, _, cx| {
                crate::sounds::preview(&room, &heard);
                cx.stop_propagation();
            })
            .into_any_element()
    }

    /// The panel above the sound button. It is a child of the button, so it opens where that is.
    pub fn render_sound_menu(&mut self, space: &Arc<Space>, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.sound_menu {
            return None;
        }
        let t = theme(cx);
        let can = space.chat.lock().can("soundboard");
        let mut body = div().flex().flex_col().gap(px(8.));
        let mut any = false;
        for (group, sounds) in sections(space) {
            if sounds.is_empty() {
                continue;
            }
            any = true;
            if let Some(g) = group {
                body = body.child(div().pt(px(6.)).text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_muted).child(format!("{} {}", g.emoji, g.label).trim().to_string()));
            }
            let mut row = div().flex().flex_wrap().gap(px(8.));
            for s in &sounds {
                row = row.child(self.sound_tile(space, s, false, can, cx));
            }
            body = body.child(row);
        }
        let hint = if !can {
            Some("Your level cannot use the soundboard here.")
        } else if !any {
            Some("Nobody has added a sound here yet.")
        } else {
            None
        };
        if let Some(hint) = hint {
            body = body.child(div().py(px(4.)).text_size(px(13.)).text_color(t.text_muted).child(hint));
        }
        let room = space.room.id.clone();
        let panel = div()
            .id("sound-menu")
            .occlude()
            .w(px(500.))
            .max_h((window.viewport_size().height - px(160.)).min(px(440.)))
            .mb(px(10.))
            .flex()
            .flex_col()
            .rounded(px(16.))
            .bg(t.surface_1)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .cursor_default()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_sound_menu(cx)))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(16.))
                    .pr(px(10.))
                    .pt(px(12.))
                    .pb(px(8.))
                    .child(icon("music", 16., t.accent_text))
                    .child(div().flex_1().font_family(DISPLAY).text_size(px(16.)).font_weight(FontWeight::BOLD).text_color(t.text_primary).child("Soundboard"))
                    .when(can, |d| {
                        d.child(icon_button("sound-menu-keep", "settings", 15., cx).tooltip(crate::emoji::gpui_tooltip("Add and change sounds")).on_click(cx.listener(move |this, _, window, cx| {
                            this.close_sound_menu(cx);
                            this.go(Page::Space(room.clone()), window, cx);
                            this.open_space_settings(Some("soundboard"), None, window, cx);
                        })))
                    }),
            )
            .child(div().id("sound-menu-list").flex_1().min_h_0().overflow_y_scroll().px(px(16.)).pb(px(14.)).child(body));
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .child(deferred(anchored().anchor(gpui::Anchor::BottomLeft).snap_to_window_with_margin(px(12.)).child(panel)).with_priority(2))
                .into_any_element(),
        )
    }

    /// Space settings, Soundboard: who may use it, and its sounds to add and change.
    pub fn soundboard_page(&mut self, space: &Arc<Space>, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        // Only to a level that may change what everybody may do.
        let members = {
            let chat = space.chat.lock();
            let auth = chat.log.authority();
            let member = auth.list().iter().find(|l| l.id == MEMBER).cloned();
            member.filter(|m| auth.may_edit(&chat.me, m))
        };
        let mut page = div().w_full().flex().flex_col().gap(px(16.));
        if let Some(member) = members {
            let on = member.has("soundboard");
            let space = space.clone();
            page = page.child(self.section("Who can use it", cx).child(
                switch_row("board-members", "Everybody can use the soundboard", "Off, only the levels you choose can. Set that for each level under Levels.", on, cx).on_click(cx.listener(move |_, _, _, cx| {
                    let mut next = member.clone();
                    next.can.retain(|c| c != "soundboard");
                    if !on {
                        next.can.push("soundboard".into());
                    }
                    space.write(|c| c.set_level(&next));
                    cx.notify();
                })),
            ));
        }
        let mut list = self
            .section("Sounds", cx)
            .child(note("Press a sound to rename it, move it or take it off. Right click one to hear it yourself. To play them, join a voice channel and press the music button.", cx))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .py(px(6.))
                    .child(button("board-add", "Add a sound", Kind::Accent, cx).on_click(cx.listener(|this, _, window, cx| this.add_sound(window, cx))))
                    .child(button("board-group", "New group", Kind::Secondary, cx).on_click(cx.listener(|this, _, window, cx| this.edit_group(None, window, cx)))),
            );
        let mut any = false;
        for (group, sounds) in sections(space) {
            any |= !sounds.is_empty() || group.is_some();
            if let Some(g) = group {
                let mine = crate::sound_maker::may_change(space, &g.maker);
                list = list.child(
                    div()
                        .id(SharedString::from(format!("group-{}", g.id)))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .pt(px(8.))
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_secondary)
                        .child(format!("{} {}", g.emoji, g.label).trim().to_string())
                        .when(mine, |d| {
                            d.cursor_pointer()
                                .hover(|s| s.text_color(t.text_primary))
                                .child(icon("edit", 12., t.text_muted))
                                .on_click(cx.listener(move |this, _, window, cx| this.edit_group(Some(&g), window, cx)))
                        }),
                );
                if sounds.is_empty() {
                    list = list.child(div().text_size(px(13.)).text_color(t.text_muted).child("No sounds in it yet."));
                }
            }
            if !sounds.is_empty() {
                let mut row = div().flex().flex_wrap().gap(px(8.));
                for s in &sounds {
                    row = row.child(self.sound_tile(space, s, true, crate::sound_maker::may_change(space, &s.maker), cx));
                }
                list = list.child(row);
            }
        }
        if !any {
            list = list.child(div().text_size(px(13.5)).text_color(t.text_muted).child("No sounds yet. Add one from a sound or video file, or a YouTube link."));
        }
        page.child(list).into_any_element()
    }
}
