//! A person's profile, as the web app opens it on a click on their name: a band in their colour
//! or their cover, their picture large, their name, what they said about themselves, and what
//! they do now, with the song they listen to and the game they play in full.

use std::sync::Arc;

use gpui::{div, img, prelude::*, px, AnyElement, Context, FontWeight, ObjectFit, SharedString};
use nook_core::space::Space;
use serde_json::{Map, Value};

use crate::app::NookApp;
use crate::media::Media;
use crate::theme::theme;
use crate::widgets::{avatar, icon, presence_dot};

/// The game somebody plays, from what their presence says.
pub struct Playing {
    pub name: String,
    pub steam: Option<u64>,
    /// How long, in milliseconds, now.
    pub for_ms: f64,
}

/// The song somebody listens to, from what their presence says.
pub struct Listening {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub track: String,
    pub art: String,
    /// Milliseconds, both: how far in, now, and how long.
    pub at: Option<(f64, f64)>,
}

/// What they said, read: `late` is how long ago they said it, so the clocks run on from then.
pub fn playing_of(said: &Map<String, Value>, late: f64) -> Option<Playing> {
    let name = said.get("playing")?.as_str()?.trim().to_string();
    if name.is_empty() {
        return None;
    }
    let steam = said.get("steam").and_then(|v| v.as_u64()).filter(|n| *n > 0);
    let for_ms = said.get("playingFor").and_then(|v| v.as_f64()).unwrap_or(0.0).max(0.0) + late;
    Some(Playing { name, steam, for_ms })
}

pub fn listening_of(said: &Map<String, Value>, late: f64) -> Option<Listening> {
    let song = said.get("listening")?.as_object()?;
    let text = |k: &str| song.get(k).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let title = text("t");
    if title.is_empty() {
        return None;
    }
    let art = text("art");
    let at = match (song.get("pos").and_then(|v| v.as_f64()), song.get("dur").and_then(|v| v.as_f64())) {
        (Some(pos), Some(dur)) if dur > 0.0 => Some(((pos + late).clamp(0.0, dur), dur)),
        _ => None,
    };
    Some(Listening {
        title,
        artist: text("a"),
        album: text("al"),
        track: text("id"),
        // Only Spotify's own pictures: a presence must not make everybody fetch any address.
        art: if art.starts_with("https://i.scdn.co/") { art } else { String::new() },
        at,
    })
}

/// "for 5 minutes", or "for 2 hours".
pub fn for_how_long(ms: f64) -> String {
    let minutes = ((ms / 60_000.0).round() as i64).max(1);
    if minutes < 60 {
        return format!("for {minutes} minute{}", if minutes == 1 { "" } else { "s" });
    }
    let hours = (minutes as f64 / 60.0).round() as i64;
    format!("for {hours} hour{}", if hours == 1 { "" } else { "s" })
}

/// 3:07, from milliseconds.
pub fn clock(ms: f64) -> String {
    let s = (ms / 1000.0).floor().max(0.0) as i64;
    format!("{}:{:02}", s / 60, s % 60)
}

pub fn song_link(song: &Listening) -> String {
    if !song.track.is_empty() && song.track.chars().all(|c| c.is_ascii_alphanumeric()) {
        return format!("https://open.spotify.com/track/{}", song.track);
    }
    let words = format!("{} {}", song.artist, song.title);
    let query: String = url::form_urlencoded::byte_serialize(words.trim().as_bytes()).collect();
    format!("https://open.spotify.com/search/{}", query.replace('+', "%20"))
}

pub fn steam_picture(steam: u64) -> String {
    format!("https://shared.cloudflare.steamstatic.com/store_item_assets/steam/apps/{steam}/header.jpg")
}

/// How the web app says a presence.
pub fn presence_words(said: &Map<String, Value>) -> &'static str {
    let away = said.get("away").and_then(|v| v.as_bool()).unwrap_or(false);
    match said.get("status").and_then(|v| v.as_str()).unwrap_or("online") {
        "dnd" => "Do not disturb",
        "invisible" => "Invisible",
        "idle" => "Idle",
        _ if away => "Here, but looking at something else",
        _ => "Online",
    }
}

fn picture(url: &str, w: f32, h: f32, round: f32, fallback: AnyElement) -> AnyElement {
    match crate::media::web(url) {
        Media::Ready(image) => img(image).w(px(w)).h(px(h)).flex_none().rounded(px(round)).object_fit(ObjectFit::Cover).into_any_element(),
        _ => fallback,
    }
}

impl NookApp {
    /// The card's insides, for the profile dialog.
    pub fn render_profile_card(&mut self, space: &Arc<Space>, key: &str, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let (name, picture_url, cover, me_key, founder, level, bot) = {
            let chat = space.chat.lock();
            (
                chat.log.names().get(key).cloned().unwrap_or_default(),
                chat.log.avatars().get(key).cloned().unwrap_or_default(),
                chat.log.covers().get(key).cloned().unwrap_or_default(),
                chat.me.clone(),
                chat.founder().to_string(),
                chat.log.authority().level_of(key).clone(),
                chat.log.bots().contains_key(key),
            )
        };
        let you = key == me_key;
        // Your own: what this app says for you, now.
        let (said, here, late) = if you {
            let mut said = crate::status::extras(&crate::status::mine());
            said.extend(crate::activity::extras());
            // To look at the cards in a test build: never sent, only drawn here.
            #[cfg(debug_assertions)]
            if std::env::var_os("NOOK_TEST_PROFILE").is_some() {
                let pretend = serde_json::json!({"statusText": "Building the native app", "playing": "Factorio", "steam": 427520, "playingFor": 3_900_000,
                    "listening": {"t": "Strobe", "a": "deadmau5", "al": "For Lack of a Better Name", "dur": 637000, "pos": 201000}});
                said.extend(pretend.as_object().cloned().unwrap_or_default());
            }
            (said, true, 0.0)
        } else {
            let here = space.online().contains(key);
            let said = if here { space.said_by(key).unwrap_or_default() } else { Map::new() };
            let late = space.said_at(key).map(|at| (nook_core::bytes::now_ms() as f64 - at).clamp(0.0, 120_000.0)).unwrap_or(0.0);
            (said, here, late)
        };
        let shown = if you { nook_core::me::display_name() } else if name.is_empty() { format!("Someone {}", &key[..6.min(key.len())]) } else { name.clone() };
        let tag = format!("#{}", &key[..6.min(key.len())]);
        let plain = level.id == nook_core::log::MEMBER;
        let band_colour = t.level_colour(&level.colour).unwrap_or_else(|| gpui::hsla(crate::theme::Theme::hue_of(key) / 360.0, 0.45, 0.55, 1.0));

        // The band, and the picture over its edge.
        let band = match crate::widgets::picture(&cover) {
            Some(image) => div().w_full().h(px(96.)).rounded(px(14.)).overflow_hidden().child(img(image).size_full().rounded(px(14.)).object_fit(ObjectFit::Cover)).into_any_element(),
            None => div().w_full().h(px(96.)).rounded(px(14.)).bg(band_colour).into_any_element(),
        };
        let look = crate::views::presence_look(&said, here);
        let face = div()
            .relative()
            .flex_none()
            .self_start()
            .p(px(5.))
            .rounded(px(50.))
            .bg(t.surface_1)
            .child(avatar(key, &shown, &picture_url, 84., cx))
            .when(here && !bot, |d| d.child(div().absolute().right(px(4.)).bottom(px(4.)).child(presence_dot(look, 20., t.surface_1, cx))));
        let words = if bot { "Bot" } else if here { presence_words(&said) } else { "Offline" };
        let who = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .min_w_0()
                    .child(div().min_w_0().truncate().font_family(crate::theme::DISPLAY).font_weight(FontWeight::BOLD).text_size(px(22.)).line_height(px(28.)).child(shown.clone()))
                    .when(key == founder, |d| d.child(icon("crown", 15., t.warn()))),
            )
            .child(div().min_w_0().truncate().text_size(px(13.)).line_height(px(18.)).text_color(t.text_muted).child(format!("{tag} · {words}")));
        // The name stands beside the picture, in the part of the row that is under the band.
        let head = div().flex().items_end().gap(px(10.)).mt(px(-52.)).ml(px(16.)).child(face).child(who);

        let mut body = div().flex().flex_col().gap(px(12.)).child(band).child(head);
        if let Some(text) = said.get("statusText").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
            body = body.child(div().text_size(px(14.)).line_height(px(20.)).text_color(t.text_secondary).child(text.to_string()));
        }
        let heading = |words: &'static str| div().text_size(px(11.)).font_weight(FontWeight::BOLD).text_color(t.text_muted).child(words.to_uppercase());
        if !plain {
            let colour = t.level_colour(&level.colour).unwrap_or(t.text_secondary);
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .self_start()
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(12.))
                    .bg(t.surface_2)
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(div().size(px(9.)).rounded(px(5.)).bg(colour))
                    .child(level.name.clone()),
            );
        }
        if said.get("sharing").is_some_and(|v| v.as_bool() == Some(true) || v.is_string()) {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(heading("Now"))
                    .child(div().flex().items_center().gap(px(6.)).text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(t.danger).child(div().size(px(8.)).rounded(px(4.)).bg(t.danger)).child("Sharing their screen")),
            );
        }
        if let Some(song) = listening_of(&said, late) {
            body = body.child(self.song_card(&song, cx));
        }
        if let Some(game) = playing_of(&said, late) {
            body = body.child(self.game_card(&game, cx));
        }
        body
    }

    fn song_card(&mut self, song: &Listening, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let blank = div().size(px(64.)).flex_none().rounded(px(8.)).bg(t.surface_2).flex().items_center().justify_center().child(icon("music", 22., t.text_muted)).into_any_element();
        let art = if song.art.is_empty() { blank } else { picture(&song.art, 64., 64., 8., blank) };
        let link = song_link(song);
        let small = |text: String| div().min_w_0().truncate().text_size(px(12.)).text_color(t.text_muted).child(text);
        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(12.))
            .rounded(px(12.))
            .bg(t.surface_2)
            .child(
                div().flex().gap(px(12.)).child(art).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .child(div().flex().items_center().gap(px(5.)).text_size(px(11.)).font_weight(FontWeight::BOLD).text_color(t.text_muted).child(icon("music", 12., t.text_muted)).child("LISTENING TO SPOTIFY"))
                        .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(song.title.clone()))
                        .when(!song.artist.is_empty(), |d| d.child(small(format!("by {}", song.artist))))
                        .when(!song.album.is_empty(), |d| d.child(small(format!("on {}", song.album)))),
                ),
            );
        if let Some((played, total)) = song.at {
            let share = if total > 0.0 { (played / total).clamp(0.0, 1.0) as f32 } else { 0.0 };
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(11.))
                    .text_color(t.text_muted)
                    .child(clock(played))
                    .child(div().flex_1().h(px(4.)).rounded(px(2.)).bg(t.border).child(div().h_full().w(gpui::relative(share)).rounded(px(2.)).bg(t.text_secondary)))
                    .child(clock(total)),
            );
            // The bar moves while the card is open.
            if !self.profile_ticking {
                self.profile_ticking = true;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                    let _ = this.update(cx, |this, cx| {
                        this.profile_ticking = false;
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        card.child(
            div()
                .id("song-open")
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .h(px(32.))
                .rounded(px(8.))
                .bg(t.surface_1)
                .cursor_pointer()
                .hover(move |s| s.bg(t.hover()))
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(icon("play", 13., t.text_primary))
                .child("Play on Spotify")
                .on_click(move |_, _, cx| cx.open_url(&link)),
        )
        .into_any_element()
    }

    fn game_card(&mut self, game: &Playing, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let art = game.steam.map(|id| picture(&steam_picture(id), 137., 64., 8., div().into_any_element()));
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .p(px(12.))
            .rounded(px(12.))
            .bg(t.surface_2)
            .children(art)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(div().flex().items_center().gap(px(5.)).text_size(px(11.)).font_weight(FontWeight::BOLD).text_color(t.text_muted).child(icon("game", 12., t.text_muted)).child("PLAYING"))
                    .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(SharedString::from(game.name.clone())))
                    .child(div().text_size(px(12.)).text_color(t.text_muted).child(for_how_long(game.for_ms))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn said(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn a_game_is_read_with_its_time() {
        let g = playing_of(&said(json!({"playing": "Factorio", "steam": 427520, "playingFor": 600000})), 60_000.0).unwrap();
        assert_eq!(g.name, "Factorio");
        assert_eq!(g.steam, Some(427520));
        assert_eq!(for_how_long(g.for_ms), "for 11 minutes");
        assert!(playing_of(&said(json!({"playing": " "})), 0.0).is_none());
        assert_eq!(for_how_long(30_000.0), "for 1 minute");
        assert_eq!(for_how_long(2.6 * 3_600_000.0), "for 3 hours");
    }

    #[test]
    fn a_song_is_read_and_linked() {
        let s = listening_of(&said(json!({"listening": {"t": "Song", "a": "Band & Co", "dur": 200000, "pos": 190000, "art": "https://evil.example/x.png"}})), 30_000.0).unwrap();
        assert_eq!(s.at, Some((200000.0, 200000.0)));
        assert_eq!(s.art, "");
        assert_eq!(song_link(&s), "https://open.spotify.com/search/Band%20%26%20Co%20Song");
        let s = listening_of(&said(json!({"listening": {"t": "Song", "a": "A", "id": "4uLU6hMCjMI75M1A2tKUQC"}})), 0.0).unwrap();
        assert_eq!(song_link(&s), "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC");
        assert!(listening_of(&said(json!({"listening": {"t": ""}})), 0.0).is_none());
        assert_eq!(clock(187_000.0), "3:07");
    }
}
