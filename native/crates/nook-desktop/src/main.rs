//! Nook for the desktop.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

/// A shortcut's key with Ctrl, or Command on a Mac.
#[macro_export]
macro_rules! secondary {
    ($key:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $key)
        } else {
            concat!("ctrl-", $key)
        }
    };
}

mod account;
mod activity;
mod app;
mod calls;
mod came_over;
mod cameras;
mod chat;
mod clips;
mod emoji;
mod emoji_data;
mod format;
mod gif;
mod home;
mod media;
mod mentions;
mod commands;
mod cues;
mod keep_awake;
mod linking;
mod logfile;
mod note_cursors;
mod notes;
mod notify;
mod outbox;
mod picture;
mod profile_card;
mod select;
mod settings;
mod share;
mod space_settings;
mod sound_maker;
mod status;
mod typing;
mod side;
mod soundboard;
mod sounds;
mod youtube;
mod stage;
mod theme;
mod tldraw;
mod transfers;
mod whiteboard;
mod tour;
mod tray;
mod update;
mod viewer;
mod views;
mod whats_new;
mod voice_notes;
mod widgets;

use std::borrow::Cow;

use anyhow::Result;
use gpui::{px, size, App, AppContext, AssetSource, Bounds, SharedString, TitlebarOptions, WindowBounds, WindowOptions};
use gpui_platform::application;
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "assets"]
struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(Self::get(path).map(|f| f.data))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(Self::iter().filter(|p| p.starts_with(path)).map(|p| SharedString::from(p.to_string())).collect())
    }
}

fn load_fonts(cx: &App) {
    let fonts: Vec<Cow<'static, [u8]>> = Assets::iter().filter(|p| p.starts_with("fonts/")).filter_map(|p| Assets::get(&p)).map(|f| f.data).collect();
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        log::warn!("fonts: {e:#}");
    }
    theme::find_fonts(cx);
}

fn main() {
    if tray::already_running() {
        return;
    }
    application().with_assets(Assets).run(|cx: &mut App| {
        // A first start beside the Electron app: be the same person, with the same servers.
        if let Some(done) = nook_core::import::adopt_if_new() {
            log::info!("came over from the Nook app: {} settings", done.keys);
        }
        logfile::start();
        notify::register();
        update::start();
        activity::start();
        load_fonts(cx);
        theme::init(cx);
        widgets::input::bind_keys(cx);
        app::bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Nook".into()),
                    appears_transparent: true,
                    // A Mac's window buttons, in the middle of the 32 px title bar.
                    traffic_light_position: Some(gpui::point(px(12.), px(10.))),
                }),
                window_min_size: Some(size(px(720.), px(480.))),
                // On Linux the app draws its own title bar and edges, as it does on Windows.
                #[cfg(target_os = "linux")]
                window_decorations: Some(gpui::WindowDecorations::Client),
                #[cfg(target_os = "linux")]
                app_id: Some("app.nook.native".into()),
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(|cx| app::NookApp::new(window, cx));
                view.update(cx, |this, cx| {
                    if this.welcomed && !this.came_over {
                        this.whats_new_after_start(cx);
                    }
                });
                // Close puts the window away in the tray, as the Electron app does.
                tray::start(window);
                window.on_window_should_close(cx, |window, _| {
                    if tray::keeps_in_tray() && tray::running() {
                        tray::hide(window);
                        return false;
                    }
                    true
                });
                // Follow the system's light or dark when the person has not picked one.
                window
                    .observe_window_appearance(|window, cx| {
                        let mode = theme::mode(cx);
                        theme::follow_system(mode, window, cx);
                    })
                    .detach();
                view
            },
        )
        .detach();
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                tray::remove();
                nook_core::registry::stop_all();
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
