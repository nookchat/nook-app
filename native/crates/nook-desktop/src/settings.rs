//! Settings as the web app lays them out: the tabs on the left, one page at a time on the right.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::{canvas, div, prelude::*, px, AnyElement, Bounds, Context, DragMoveEvent, FontWeight, MouseButton, Pixels, SharedString, Window};
use nook_core::book::{add_server, default_server, known_servers, own_servers, set_default_server};
use nook_core::cluster::Answer;
use nook_core::me;
use nook_core::registry;
use nook_media::audio::{self, MicSettings, LOUD_DB, QUIET_DB};
use nook_media::dsp::{BANDS, EQ_RANGE, PRESETS, VOICES};

use crate::app::NookApp;
use crate::theme::{self, theme, Mode, DISPLAY};
use crate::update::{self, Found, State};
use crate::widgets::{avatar, button, field_frame, icon, Kind};

/// The tabs, in the order of the list, with the heading of the section each opens.
const TABS: &[(&str, &str, &str, &str)] = &[
    ("profile", "Profile", "user", "Account"),
    ("devices", "Devices & backup", "device", "Account"),
    ("servers", "Servers", "server", "Account"),
    ("mcp", "MCP", "bot", "Account"),
    ("appearance", "Appearance", "sun", "App"),
    ("voice", "Voice & audio", "mic", "App"),
    ("notifications", "Notifications", "bell", "App"),
    ("activity", "Activity", "game", "App"),
    ("about", "About", "info", ""),
];

const MY_EQ: [&str; 5] = ["eq-0", "eq-1", "eq-2", "eq-3", "eq-4"];
const PERSON_EQ: [&str; 5] = ["peq-0", "peq-1", "peq-2", "peq-3", "peq-4"];

/// What the settings page holds while it is open.
#[derive(Default)]
pub struct SettingsState {
    pub tab: Option<&'static str>,
    /// Microphones, speakers, and the system's own of each.
    pub devices: Option<(Vec<String>, Vec<String>, String, String)>,
    /// The device list that is open: "input" or "output".
    pub open_select: Option<&'static str>,
    /// Where each slider was last drawn, so a click lands on the right value.
    pub sliders: Rc<RefCell<HashMap<&'static str, Bounds<Pixels>>>>,
    pub test_error: Option<String>,
    pub meter: Option<gpui::Task<()>>,
    /// What the last test of each server said, by address. None while one is under way.
    pub server_tests: HashMap<String, Option<Answer>>,
    /// A look for a newer version, asked for on the About page.
    pub checking_update: bool,
    pub update_found: Option<Found>,
    /// The rest of how you hear a person, unfolded on their card.
    pub person_sound_open: bool,
}

/// A slider being dragged.
#[derive(Clone)]
pub struct SliderDrag(&'static str);

struct NoGhost;
impl Render for NoGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn tab_label(id: &str) -> &'static str {
    TABS.iter().find(|t| t.0 == id).map(|t| t.1).unwrap_or("Settings")
}

impl NookApp {
    pub fn settings_open(&self) -> bool {
        self.settings.tab.is_some()
    }

    pub fn open_settings(&mut self, tab: Option<&'static str>, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog = None;
        self.error = None;
        self.settings.tab = Some(tab.unwrap_or("profile"));
        self.settings.open_select = None;
        // What was found out last time may no longer be so.
        self.settings.server_tests.retain(|_, answer| answer.is_none());
        self.settings.update_found = None;
        self.fill_settings_fields(cx);
        // The meter moves while the Voice tab is open and sound is on.
        self.settings.meter = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(50)).await;
            let alive = this.update(cx, |this, cx| {
                if this.settings.tab == Some("voice") && audio::running().is_some() {
                    cx.notify();
                }
                // The words on the About page follow the download.
                if this.settings.tab == Some("about") && this.settings.checking_update {
                    cx.notify();
                }
                this.settings.tab.is_some()
            });
            if !matches!(alive, Ok(true)) {
                break;
            }
        }));
        self.load_devices(cx);
        let _ = window;
        cx.notify();
    }

    /// Your name, and an empty field for a server, as the settings pages show them.
    pub fn fill_settings_fields(&mut self, cx: &mut Context<Self>) {
        self.field_a.update(cx, |f, cx| {
            f.masked = false;
            f.multiline = false;
            f.set_placeholder("Your name".to_string(), cx);
            f.set_text(me::display_name(), cx);
        });
        self.field_b.update(cx, |f, cx| {
            f.set_placeholder("nook.example.org".to_string(), cx);
            f.set_text(String::new(), cx);
        });
    }

    pub fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if audio::testing() {
            audio::stop_test(nook_media::voice::in_voice().is_some());
        }
        self.settings.tab = None;
        self.settings.meter = None;
        self.settings.open_select = None;
        self.settings.test_error = None;
        crate::widgets::input::focus(&self.composer, window, cx);
        cx.notify();
    }

    fn show_tab(&mut self, tab: &'static str, cx: &mut Context<Self>) {
        self.settings.tab = Some(tab);
        self.settings.open_select = None;
        if tab == "voice" {
            self.load_devices(cx);
        }
        cx.notify();
    }

    fn load_devices(&mut self, cx: &mut Context<Self>) {
        let listing = cx.background_executor().spawn(async move {
            let (inputs, outputs) = audio::devices();
            let (sys_in, sys_out) = audio::system_devices();
            (inputs, outputs, sys_in, sys_out)
        });
        cx.spawn(async move |this, cx| {
            let found = listing.await;
            let _ = this.update(cx, |this, cx| {
                this.settings.devices = Some(found);
                cx.notify();
            });
        })
        .detach();
    }

    /// Enter in one of the settings fields.
    pub fn settings_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.field_a.read(cx).focus_handle_ref().is_focused(window) {
            self.save_name(cx);
        } else if self.field_b.read(cx).focus_handle_ref().is_focused(window) {
            self.add_server_from_field(cx);
        }
    }

    fn save_name(&mut self, cx: &mut Context<Self>) {
        let name: String = self.field_a.read(cx).text().trim().chars().take(32).collect();
        if name.is_empty() {
            self.say("Your name can't be empty.", cx);
            return;
        }
        if name != me::display_name() {
            me::save_display_name(&name);
            for space in registry::all() {
                space.announce_profile();
            }
        }
        self.say("Saved.", cx);
    }

    fn add_server_from_field(&mut self, cx: &mut Context<Self>) {
        let typed = self.field_b.read(cx).text().trim().to_string();
        let server = nook_core::server::server_url(&typed);
        if server.is_empty() {
            self.say("That is not a server address.", cx);
            return;
        }
        add_server(&server, true);
        if default_server().is_empty() {
            set_default_server(&server);
        }
        nook_core::rt::spawn(registry::catch_up());
        self.field_b.update(cx, |f, cx| f.set_text(String::new(), cx));
        self.say("Server added.", cx);
    }

    fn change_mic(&mut self, change: impl FnOnce(&mut MicSettings), cx: &mut Context<Self>) {
        let mut next = audio::mic_settings();
        change(&mut next);
        let devices_changed = {
            let before = audio::mic_settings();
            before.input != next.input || before.output != next.output
        };
        if devices_changed {
            // Opening a device can take a moment: not on the drawing thread.
            let opened = cx.background_executor().spawn(async move { audio::set_mic_settings(next) });
            cx.spawn(async move |this, cx| {
                let opened = opened.await;
                let _ = this.update(cx, |this, cx| {
                    if let Err(why) = opened {
                        this.say(why, cx);
                    }
                    cx.notify();
                });
            })
            .detach();
        } else if let Err(why) = audio::set_mic_settings(next) {
            self.say(why, cx);
        }
        cx.notify();
    }

    fn set_slider(&mut self, id: &'static str, fraction: f32, cx: &mut Context<Self>) {
        let f = fraction.clamp(0.0, 1.0);
        match id {
            "in-vol" => self.change_mic(|s| s.input_volume = (f * 200.0).round() / 100.0, cx),
            "out-vol" => self.change_mic(|s| s.output_volume = (f * 100.0).round() / 100.0, cx),
            "threshold" => self.change_mic(|s| s.threshold = (QUIET_DB + f * (LOUD_DB - QUIET_DB)).round(), cx),
            "person-vol" => {
                if let Some(key) = self.profile_key() {
                    nook_media::people::set_volume(&key, (f * 200.0).round() / 100.0);
                }
                cx.notify();
            }
            _ => {
                let gain = ((f * 2.0 - 1.0) * EQ_RANGE * 2.0).round() / 2.0;
                if let Some(i) = MY_EQ.iter().position(|x| *x == id) {
                    self.change_mic(|s| s.eq[i] = gain, cx);
                } else if let Some(i) = PERSON_EQ.iter().position(|x| *x == id) {
                    if let Some(key) = self.profile_key() {
                        let mut gains = nook_media::people::heard(&key).eq;
                        gains[i] = gain;
                        nook_media::people::set_eq(&key, gains);
                    }
                    cx.notify();
                }
            }
        }
    }

    /// The person whose profile card is open.
    pub fn profile_key(&self) -> Option<String> {
        match &self.dialog {
            Some(crate::app::Dialog::Profile(key)) => Some(key.clone()),
            _ => None,
        }
    }

    /// How you hear a person: their volume, and folded under it a mute for you alone and their
    /// equalizer. What is set in there is said while it is folded.
    pub fn hearing_controls(&self, key: &str, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let heard = nook_media::people::heard(key);
        let who = key.to_string();
        let open = self.settings.person_sound_open;
        let same = |preset: &[f32; 5]| heard.eq.iter().zip(preset.iter()).all(|(a, b)| (a - b).abs() < 0.05);
        let set = if heard.eq.iter().all(|g| g.abs() < 0.05) { "" } else { PRESETS.iter().find(|(_, p)| same(p)).map(|(name, _)| *name).unwrap_or("Custom") };
        let more = div()
            .id("person-sound-more")
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(32.))
            .mx(px(-8.))
            .px(px(8.))
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|s| s.bg(t.surface_2))
            .text_size(px(13.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.text_secondary)
            .child(icon(if open { "chevron-down" } else { "chevron-right" }, 14., t.text_muted))
            .child(div().flex_1().child("Mute and equalizer"))
            .when(!open, |d| d.child(div().text_size(px(12.5)).font_weight(FontWeight::NORMAL).text_color(t.text_muted).child(set)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.settings.person_sound_open = !this.settings.person_sound_open;
                cx.notify();
            }));
        let controls = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .pt(px(12.))
            .border_t_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_secondary).child("Volume"))
                    .child(div().text_size(px(12.5)).text_color(t.text_muted).child(if heard.muted { "Muted for you".to_string() } else { format!("{}%", (heard.volume * 100.0).round()) })),
            )
            .child(self.slider("person-vol", heard.volume / nook_media::people::LOUDEST, None, heard.muted, cx))
            .child(more);
        if !open {
            return controls;
        }
        controls
            .child(switch_row("person-mute", "Mute for me", "Only you stop hearing them", heard.muted, cx).on_click(cx.listener(move |_, _, _, cx| {
                nook_media::people::set_muted(&who, !nook_media::people::heard(&who).muted);
                cx.notify();
            })))
            .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_secondary).child("Equalizer"))
            .child(self.eq_editor(false, heard.eq, cx))
    }

    /// An equalizer: the ready-made settings, then a slider for each band. `mine` is your own
    /// voice; otherwise the person whose card is open.
    pub fn eq_editor(&self, mine: bool, gains: [f32; 5], cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let ids = if mine { &MY_EQ } else { &PERSON_EQ };
        let mut presets = div().flex().flex_wrap().gap(px(6.));
        for (name, preset) in PRESETS {
            let on = gains.iter().zip(preset.iter()).all(|(a, b)| (a - b).abs() < 0.05);
            let preset = *preset;
            presets = presets.child(
                div()
                    .id(SharedString::from(format!("{}-preset-{name}", if mine { "my" } else { "their" })))
                    .px(px(10.))
                    .py(px(4.))
                    .rounded_full()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .when(on, |d| d.bg(t.accent_soft).text_color(t.accent_text))
                    .when(!on, |d| d.bg(t.surface_1).border_1().border_color(t.border).text_color(t.text_secondary).hover(|s| s.bg(t.surface_2)))
                    .child(*name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if mine {
                            this.change_mic(|s| s.eq = preset, cx);
                        } else if let Some(key) = this.profile_key() {
                            nook_media::people::set_eq(&key, preset);
                            cx.notify();
                        }
                    })),
            );
        }
        let mut bands = div().flex().flex_col().gap(px(2.));
        for (i, (freq, name)) in BANDS.iter().enumerate() {
            let g = gains[i];
            let shown = if g.abs() < 0.05 { "0 dB".to_string() } else { format!("{g:+.1} dB") };
            let hz = if *freq >= 1000. { format!("{}k", freq / 1000.) } else { format!("{freq}") };
            bands = bands.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().w(px(118.)).flex_none().flex().gap(px(6.)).items_baseline().child(div().text_size(px(13.)).text_color(t.text_secondary).child(*name)).child(div().text_size(px(11.)).text_color(t.text_muted).child(format!("{hz}Hz"))))
                    .child(div().flex_1().child(self.slider(ids[i], (g / EQ_RANGE + 1.0) / 2.0, None, false, cx)))
                    .child(div().w(px(56.)).flex_none().text_right().text_size(px(12.5)).text_color(t.text_muted).child(shown)),
            );
        }
        div().flex().flex_col().gap(px(10.)).child(presets).child(bands)
    }

    /// Sees whether a server answers, and how fast.
    fn test_server(&mut self, server: String, cx: &mut Context<Self>) {
        if matches!(self.settings.server_tests.get(&server), Some(None)) {
            return;
        }
        self.settings.server_tests.insert(server.clone(), None);
        cx.notify();
        let asked = server.clone();
        let work = nook_core::rt::spawn(async move { nook_core::cluster::test_server(&asked).await });
        cx.spawn(async move |this, cx| {
            let answer = work.await.unwrap_or(Answer::Silent);
            let _ = this.update(cx, |this, cx| {
                this.settings.server_tests.insert(server, Some(answer));
                cx.notify();
            });
        })
        .detach();
    }

    fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.settings.checking_update {
            return;
        }
        self.settings.checking_update = true;
        self.settings.update_found = None;
        cx.notify();
        let work = nook_core::rt::spawn(update::check());
        cx.spawn(async move |this, cx| {
            let found = work.await.unwrap_or(Found::Failed);
            let _ = this.update(cx, |this, cx| {
                this.settings.checking_update = false;
                this.settings.update_found = Some(found);
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_test(&mut self, cx: &mut Context<Self>) {
        self.settings.test_error = None;
        if audio::testing() {
            audio::stop_test(nook_media::voice::in_voice().is_some());
            cx.notify();
            return;
        }
        let opening = cx.background_executor().spawn(async move { audio::start_test().map(|_| ()) });
        cx.spawn(async move |this, cx| {
            let opened = opening.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(err) = opened {
                    this.settings.test_error = Some(err);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn render_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let tab = self.settings.tab.unwrap_or("profile");
        let close = |id: &'static str, cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex_none()
                .size(px(36.))
                .rounded(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(t.surface_2))
                .child(icon("close", 20., t.text_secondary))
                .on_click(cx.listener(|this, _, window, cx| this.close_settings(window, cx)))
        };

        let mut nav = div()
            .id("settings-nav")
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
            .child(div().px(px(12.)).font_family(DISPLAY).font_weight(FontWeight::BOLD).pb(px(14.)).text_size(px(20.)).line_height(px(26.)).child("Your settings"));
        let mut group = None;
        for (i, (id, label, glyph, heading)) in TABS.iter().enumerate() {
            if i == 0 || group != Some(*heading) {
                group = Some(*heading);
                let mut head = div().flex_none().px(px(12.)).pb(px(6.)).text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_secondary).child(*heading);
                // A section without a name is still set apart from the one above it, by a line.
                head = if i == 0 { head } else if heading.is_empty() { head.mt(px(10.)).border_t_1().border_color(t.border) } else { head.mt(px(10.)).pt(px(16.)).border_t_1().border_color(t.border) };
                if !(i == 0 && heading.is_empty()) {
                    nav = nav.child(head);
                }
            }
            let on = *id == tab;
            let id: &'static str = id;
            nav = nav.child(
                div()
                    .id(SharedString::from(format!("tab-{id}")))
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
                    .child(div().truncate().child(*label))
                    .on_click(cx.listener(move |this, _, _, cx| this.show_tab(id, cx))),
            );
        }

        let page = match tab {
            "profile" => {
                let profile = self.settings_profile(window, cx);
                div().flex().flex_col().gap(px(20.)).child(profile).children(self.settings_old_app(cx)).child(self.settings_delete_account(cx)).into_any_element()
            }
            "devices" => self.settings_devices(cx),
            "mcp" => self.settings_mcp(cx),
            "servers" => self.settings_servers(window, cx),
            "appearance" => self.settings_appearance(cx),
            "voice" => self.settings_voice(cx),
            "notifications" => self.settings_notifications(cx),
            "activity" => self.settings_activity(cx),
            _ => self.settings_about(cx),
        };

        div()
            .id("settings")
            .size_full()
            .flex()
            .child(nav)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .pt(px(20.))
                    .pl(px(32.))
                    .pr(px(24.))
                    .child(
                        div()
                            .max_w(px(760.))
                            .min_h(px(44.))
                            .mb(px(6.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(div().flex_1().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(24.)).line_height(px(30.)).child(tab_label(tab)))
                            .child(close("settings-close", cx)),
                    )
                    .child(
                        div()
                            .id("settings-page")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(div().max_w(px(760.)).pt(px(12.)).pb(px(48.)).pr(px(2.)).flex().flex_col().gap(px(16.)).child(page)),
                    ),
            )
            .into_any_element()
    }

    pub(crate) fn section(&self, title: &str, cx: &Context<Self>) -> gpui::Div {
        let t = theme(cx);
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(20.))
            .pt(px(16.))
            .pb(px(20.))
            .rounded(px(14.))
            .bg(t.surface_1)
            .border_1()
            .border_color(t.border)
            .child(div().text_size(px(17.)).line_height(px(24.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_primary).child(title.to_string()))
    }

    fn settings_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let me_key = me::identity().pubkey.clone();
        let store = nook_core::store::store();
        let picture = store.get("nook.avatar.v1").unwrap_or_default();
        let cover = store.get("nook.cover.v1").unwrap_or_default();
        let has_picture = !picture.is_empty();
        let has_cover = !cover.is_empty();
        let focused = self.field_a.read(cx).focus_handle_ref().is_focused(window);
        let strip = match crate::widgets::picture(&cover) {
            Some(image) => div().w_full().h(px(108.)).rounded(px(12.)).overflow_hidden().child(gpui::img(image).size_full().rounded(px(12.)).object_fit(gpui::ObjectFit::Cover)).into_any_element(),
            None => div()
                .w_full()
                .h(px(108.))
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
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                self.section("Name, picture and cover", cx)
                    .child(note("What people see next to what you say, in every space.", cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .child(
                                div()
                                    .id("pick-face")
                                    .relative()
                                    .cursor_pointer()
                                    .child(avatar(&me_key, &me::display_name(), &picture, 72., cx))
                                    .child(div().absolute().right_0().bottom_0().size(px(24.)).rounded(px(12.)).bg(t.surface_2).border_2().border_color(t.surface_1).flex().items_center().justify_center().child(icon("edit", 12., t.text_secondary)))
                                    .on_click(cx.listener(|this, _, _, cx| this.choose_picture(false, cx))),
                            )
                            .child(div().flex_1().min_w_0().child(field_frame(focused, cx).child(self.field_a.clone())))
                            .child(button("save-name", "Save", Kind::Primary, cx).on_click(cx.listener(|this, _, _, cx| this.save_name(cx)))),
                    )
                    .when(has_picture, |d| {
                        d.child(div().flex().child(button("remove-face", "Remove picture", Kind::Ghost, cx).on_click(cx.listener(|this, _, _, cx| {
                            this.set_picture(false, None);
                            cx.notify();
                        }))))
                    })
                    .child(div().mt(px(6.)).text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child("Cover image"))
                    .child(note("The strip across the top of your profile, when somebody opens it.", cx))
                    .child(div().id("pick-cover").cursor_pointer().child(strip).on_click(cx.listener(|this, _, _, cx| this.choose_picture(true, cx))))
                    .when(has_cover, |d| {
                        d.child(div().flex().child(button("remove-cover", "Remove cover", Kind::Ghost, cx).on_click(cx.listener(|this, _, _, cx| {
                            this.set_picture(true, None);
                            cx.notify();
                        }))))
                    }),
            )
            .into_any_element()
    }

    fn settings_servers(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let own = own_servers();
        let all = known_servers();
        let chosen = default_server();
        let focused = self.field_b.read(cx).focus_handle_ref().is_focused(window);
        let row = |server: &String, mine: bool, cx: &mut Context<Self>| {
            let is_default = *server == chosen;
            let pick = server.clone();
            let tested = server.clone();
            let test = self.settings.server_tests.get(server);
            let testing = matches!(test, Some(None));
            let said = test.map(|answer| match answer {
                None => ("Testing…".to_string(), t.text_muted),
                Some(Answer::Up { ms, version }) if version.is_empty() => (format!("Connected · {ms} ms"), t.good()),
                Some(Answer::Up { ms, version }) => (format!("Connected · {ms} ms · server {version}"), t.good()),
                Some(Answer::NotNook) => ("Something answered, but not a working Nook server.".to_string(), t.danger),
                Some(Answer::Silent) => ("No answer. The server may be down, or the address wrong.".to_string(), t.danger),
            });
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(14.))
                .py(px(7.))
                .min_h(px(52.))
                .rounded(px(10.))
                .border_1()
                .border_color(t.border)
                .child(icon("server", 16., t.text_secondary))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().truncate().text_size(px(14.)).line_height(px(20.)).font_weight(FontWeight::SEMIBOLD).child(nook_core::server::server_tag(server)))
                        .child(div().truncate().text_size(px(12.)).line_height(px(17.)).text_color(t.text_muted).child(server.clone()))
                        .children(said.map(|(words, colour)| div().text_size(px(12.)).line_height(px(17.)).text_color(colour).child(words))),
                )
                .when(is_default, |d| d.child(div().px(px(8.)).py(px(2.)).rounded(px(999.)).bg(t.accent_soft).text_color(t.accent_text).text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).child("Default")))
                .when(!is_default && mine, |d| {
                    d.child(button(SharedString::from(format!("default-{server}")), "Make default", Kind::Secondary, cx).on_click(cx.listener(move |this, _, _, cx| {
                        set_default_server(&pick);
                        this.say("New spaces go there now.", cx);
                    })))
                })
                .child(
                    button(SharedString::from(format!("test-{server}")), "Test connection", Kind::Secondary, cx)
                        .when(testing, |b| b.opacity(0.5))
                        .on_click(cx.listener(move |this, _, _, cx| this.test_server(tested.clone(), cx))),
                )
        };
        let mut yours = self.section("Your servers", cx);
        if own.is_empty() {
            yours = yours.child(note("You have no server yet. Add one to make spaces.", cx));
        }
        for server in &own {
            yours = yours.child(row(server, true, cx));
        }
        let from_invites: Vec<&String> = all.iter().filter(|s| !own.contains(s)).collect();
        if !from_invites.is_empty() {
            yours = yours.child(div().mt(px(6.)).text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_secondary).child("From invites"));
            for server in from_invites {
                yours = yours.child(row(server, false, cx));
            }
        }
        yours = yours.child(
            div()
                .mt(px(6.))
                .flex()
                .gap(px(8.))
                .child(div().flex_1().child(field_frame(focused, cx).child(self.field_b.clone())))
                .child(button("add-server", "Add server", Kind::Secondary, cx).on_click(cx.listener(|this, _, _, cx| this.add_server_from_field(cx)))),
        );
        yours.into_any_element()
    }

    fn settings_notifications(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let on = crate::notify::enabled();
        let blocked = on && crate::notify::blocked_by_windows();
        let mut notes = self
            .section("Notifications", cx)
            .child(note("A notification when somebody mentions you or messages you, while Nook is in the background. Muted spaces and channels, and Do not disturb, stay quiet.", cx))
            .child(switch_row("n-on", "Show notifications", "On this computer", on, cx).on_click(cx.listener(|this, _, _, cx| {
                if crate::notify::enabled() {
                    crate::notify::set_enabled(false);
                } else {
                    this.turn_on_notifications(cx);
                }
                this.notify_offer = false;
                cx.notify();
            })));
        if blocked {
            notes = notes.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .p(px(12.))
                    .rounded(px(10.))
                    .bg(t.surface_2)
                    .child(div().flex_1().text_size(px(13.)).text_color(t.text_secondary).child("Windows has notifications turned off for Nook, so none show."))
                    .child(button("n-windows", "Open Windows settings", Kind::Secondary, cx).on_click(|_, _, _| crate::notify::open_windows_settings())),
            );
        }
        if on {
            let all = crate::notify::every_message();
            notes = notes
                .child(switch_row("n-all", "Every message", "Not only mentions and direct messages", all, cx).on_click(cx.listener(move |_, _, _, cx| {
                    crate::notify::set_every_message(!all);
                    cx.notify();
                })))
                .child(switch_row("n-words", "Show what was said", "Off shows only who wrote", crate::notify::show_words(), cx).on_click(cx.listener(|_, _, _, cx| {
                    crate::notify::set_show_words(!crate::notify::show_words());
                    cx.notify();
                })))
                .child(div().flex().child(button("n-test", "Send a test notification", Kind::Secondary, cx).on_click(|_, _, _| {
                    crate::notify::show("This is Nook".into(), "Notifications work on this computer.".into(), None);
                })));
        }
        let sounds = self
            .section("Sounds", cx)
            .child(switch_row("n-sounds", "Sounds", "A sound for messages, mentions, joining and leaving voice, and your own mute", crate::cues::sounds_on(), cx).on_click(cx.listener(|_, _, _, cx| {
                crate::cues::set_sounds(!crate::cues::sounds_on());
                if crate::cues::sounds_on() {
                    crate::cues::play(crate::cues::Cue::Message);
                }
                cx.notify();
            })));
        div().flex().flex_col().gap(px(16.)).child(notes).child(sounds).into_any_element()
    }

    fn settings_activity(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let now_line = |glyph: &'static str, words: String, lit: bool| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .p(px(12.))
                .rounded(px(10.))
                .bg(t.surface_2)
                .text_size(px(13.))
                .text_color(if lit { t.text_primary } else { t.text_muted })
                .child(icon(glyph, 16., if lit { t.accent } else { t.text_muted }))
                .child(div().flex_1().min_w_0().child(words))
        };
        let shows_game = crate::activity::shows_playing();
        let game = match crate::activity::playing() {
            _ if !shows_game => now_line("game", "Nobody sees what you play.".into(), false),
            Some(g) => now_line("game", format!("Playing {}", g.name), true),
            None => now_line("game", "No game is running now.".into(), false),
        };
        let shows_song = crate::activity::shows_listening();
        let song = match crate::activity::listening() {
            _ if !shows_song => now_line("music", "Nobody sees what you listen to.".into(), false),
            Some(s) if s.artist.is_empty() => now_line("music", format!("Listening to {}", s.title), true),
            Some(s) => now_line("music", format!("Listening to {} by {}", s.title, s.artist), true),
            None => now_line("music", "Spotify is not playing now.".into(), false),
        };
        let playing = self
            .section("What you are playing", cx)
            .child(note("Nook sees the game you have open and puts it under your name, the way Discord does.", cx))
            .child(switch_row("a-game", "Show what you are playing", "Everybody in your spaces sees it", shows_game, cx).on_click(cx.listener(move |_, _, _, cx| {
                crate::activity::set_shows_playing(!shows_game);
                cx.notify();
            })))
            .child(game);
        let mac_note = if cfg!(target_os = "macos") { " The first time, macOS asks if Nook may control Spotify." } else { "" };
        let listening = self
            .section("What you listen to", cx)
            .child(note(&format!("Nook asks the Spotify app on this computer which song it plays, and puts it under your name, the way Discord does. You need no Spotify login.{mac_note}"), cx))
            .child(switch_row("a-song", "Show what you listen to on Spotify", "Everybody in your spaces sees the song", shows_song, cx).on_click(cx.listener(move |_, _, _, cx| {
                crate::activity::set_shows_listening(!shows_song);
                cx.notify();
            })))
            .child(song);
        div().flex().flex_col().gap(px(16.)).child(playing).child(listening).into_any_element()
    }

    fn settings_appearance(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let mode = theme::mode(cx);
        let choices = [("System", Mode::System, "monitor"), ("Light", Mode::Light, "sun"), ("Dark", Mode::Dark, "moon")];
        self.section("Theme", cx)
            .child(note("Cream by day, charcoal after dark. System follows your device.", cx))
            .child(div().flex().gap(px(8.)).children(choices.into_iter().map(|(name, m, glyph)| {
                let on = m == mode;
                div()
                    .id(SharedString::from(format!("mode-{name}")))
                    .flex_1()
                    .h(px(44.))
                    .rounded(px(10.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(14.))
                    .when(on, |d| d.bg(t.brand).text_color(t.on_brand))
                    .when(!on, |d| d.border_2().border_color(t.border_strong).text_color(t.text_primary).hover(|s| s.bg(t.surface_2)))
                    .child(icon(glyph, 16., if on { t.on_brand } else { t.text_primary }))
                    .child(name)
                    .on_click(cx.listener(move |_, _, window, cx| theme::set_mode(m, window, cx)))
            })))
            .into_any_element()
    }

    fn settings_about(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let dir = nook_core::store::store().dir().display().to_string();
        let checking = self.settings.checking_update;
        let state = update::state();
        let said = match (&state, update::fetching(), &self.settings.update_found) {
            (State::Ready(v), ..) => Some(format!("Nook {v} has downloaded. Restart to use it.")),
            (State::Manual(v), ..) => Some(format!("Nook {v} is out, but could not be put in place here. Download it and install it over this one.")),
            (_, Some(v), _) => Some(format!("Nook {v} is downloading…")),
            _ if checking => Some("Checking…".to_string()),
            (_, _, Some(Found::Newest)) => Some("This is the newest version.".to_string()),
            (_, _, Some(Found::NoFile(v))) => Some(format!("Nook {v} is out, but not for this computer yet. Try again later.")),
            (_, _, Some(Found::Source)) => Some("This copy of Nook does not update itself. Get the newest one from the releases page.".to_string()),
            (_, _, Some(Found::Failed)) => Some("The check did not get through. Try again in a moment.".to_string()),
            _ => None,
        };
        let update_button = match state {
            State::Ready(_) => button("update-restart", "Restart to update", Kind::Primary, cx).on_click(cx.listener(|_, _, _, cx| update::restart(cx))),
            State::Manual(_) => button("update-get", "Download", Kind::Primary, cx).on_click(cx.listener(|_, _, _, cx| cx.open_url(update::RELEASES))),
            State::Idle => button("update-check", "Check for updates", Kind::Secondary, cx)
                .when(checking, |b| b.opacity(0.5))
                .on_click(cx.listener(|this, _, _, cx| this.check_for_updates(cx))),
        };
        let nook = self
            .section("Nook", cx)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(14.)).child(format!("Version {}n", update::current())))
                            .children(said.map(|words| note(&words, cx))),
                    )
                    .child(update_button),
            )
            .child(note(&format!("Your data on this computer: {dir}"), cx))
            .child(switch_row("tray-close", "Close to the tray", "Close keeps Nook running in the tray. Quit it from the tray icon.", crate::tray::keeps_in_tray(), cx).on_click(cx.listener(|_, _, _, cx| {
                crate::tray::set_keeps_in_tray(!crate::tray::keeps_in_tray());
                cx.notify();
            })));
        let news = self
            .section("What’s new", cx)
            .child(crate::whats_new::entries(&crate::whats_new::newest(5), cx).pt(px(4.)))
            .child(div().pt(px(6.)).flex().child(button("whats-new", "See every update", Kind::Secondary, cx).on_click(cx.listener(|this, _, _, cx| this.show_all_changes(cx)))));
        div().w_full().flex().flex_col().gap(px(16.)).child(nook).child(news).into_any_element()
    }

    /// A list to choose a device from, as the web app's select box.
    fn select(&mut self, which: &'static str, label: &str, list: &[String], chosen: &str, system: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let what = if which == "input" { "microphone" } else { "speaker" };
        let system_label = if system.is_empty() { format!("The system’s {what}") } else { format!("The system’s {what} ({system})") };
        let shown = if chosen.is_empty() || !list.iter().any(|d| d == chosen) { system_label.clone() } else { chosen.to_string() };
        let open = self.settings.open_select == Some(which);
        let mut options: Vec<(String, String)> = vec![(String::new(), system_label)];
        options.extend(list.iter().map(|d| (d.clone(), d.clone())));
        let mut column = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().text_size(px(13.5)).text_color(t.text_secondary).child(label.to_string()))
            .child(
                div()
                    .id(SharedString::from(format!("select-{which}")))
                    .h(px(40.))
                    .px(px(12.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if open { t.focus_ring } else { t.border_strong })
                    .bg(t.surface_0)
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .child(div().flex_1().min_w_0().truncate().text_size(px(14.)).child(shown))
                    .child(icon("chevron-down", 16., t.text_secondary))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.open_select = if this.settings.open_select == Some(which) { None } else { Some(which) };
                        cx.notify();
                    })),
            );
        if open {
            let mut menu = div().flex().flex_col().py(px(4.)).rounded(px(10.)).border_1().border_color(t.border).bg(t.surface_1).shadow_md();
            for (i, (value, text)) in options.into_iter().enumerate() {
                let picked = value == chosen || (value.is_empty() && !list.iter().any(|d| d == chosen));
                menu = menu.child(
                    div()
                        .id(SharedString::from(format!("opt-{which}-{i}")))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(7.))
                        .cursor_pointer()
                        .text_size(px(14.))
                        .hover(|s| s.bg(t.surface_2))
                        .child(div().w(px(16.)).when(picked, |d| d.child(icon("check", 14., t.accent))))
                        .child(div().flex_1().min_w_0().truncate().child(text))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.open_select = None;
                            let value = value.clone();
                            if which == "input" {
                                this.change_mic(|s| s.input = value, cx);
                            } else {
                                this.change_mic(|s| s.output = value, cx);
                            }
                        })),
                );
            }
            column = column.child(menu);
        }
        column.into_any_element()
    }

    /// A slider from 0 to 1, as the web app's range input.
    fn slider(&self, id: &'static str, value: f32, over: Option<AnyElement>, disabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let value = value.clamp(0.0, 1.0);
        let record = self.settings.sliders.clone();
        let read = self.settings.sliders.clone();
        let mut track = div()
            .id(SharedString::from(format!("slider-{id}")))
            .relative()
            .h(px(28.))
            .w_full()
            .flex()
            .items_center()
            .child(canvas(move |bounds, _, _| { record.borrow_mut().insert(id, bounds); }, |_, _, _, _| {}).absolute().inset_0());
        track = match over {
            // The level under the line: the thumb is the line the voice has to pass.
            Some(meter) => track.child(div().absolute().left_0().right_0().top(px(9.)).bottom(px(9.)).child(meter)),
            None => track.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .h(px(6.))
                    .rounded(px(3.))
                    .bg(t.surface_2)
                    .child(div().h_full().w(gpui::relative(value)).rounded(px(3.)).bg(t.brand)),
            ),
        };
        track = track.child(
            div()
                .absolute()
                .left(gpui::relative(value))
                .ml(px(-9.))
                .size(px(18.))
                .rounded(px(9.))
                .bg(if disabled { t.text_muted } else { t.text_primary })
                .border_2()
                .border_color(t.surface_1)
                .shadow_sm(),
        );
        if disabled {
            return track.opacity(0.5).into_any_element();
        }
        track
            .cursor_ew_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    let bounds = read.borrow().get(id).copied();
                    if let Some(b) = bounds {
                        let f = (ev.position.x - b.left()) / b.size.width;
                        this.set_slider(id, f, cx);
                    }
                }),
            )
            .on_drag(SliderDrag(id), |_, _, _, cx| cx.new(|_| NoGhost))
            .on_drag_move::<SliderDrag>(cx.listener(move |this, ev: &DragMoveEvent<SliderDrag>, _, cx| {
                if ev.drag(cx).0 != id {
                    return;
                }
                let f = (ev.event.position.x - ev.bounds.left()) / ev.bounds.size.width;
                this.set_slider(id, f, cx);
            }))
            .into_any_element()
    }

    fn settings_voice(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let s = audio::mic_settings();
        let (inputs, outputs, sys_in, sys_out) = self.settings.devices.clone().unwrap_or_default();
        let engine = audio::running();
        let testing = audio::testing();
        let (level, open) = engine.as_ref().map(|e| e.mic_level()).unwrap_or((0.0, false));
        let hearing = engine.as_ref().is_some_and(|e| e.hearing_yourself());
        let mut page = div().flex().flex_col().gap(px(16.));

        // The call you are in, and the way out of it.
        if let Some((room, channel)) = nook_media::voice::in_voice() {
            let space_name = registry::all().into_iter().find(|s| s.room.id == room).map(|s| s.chat.lock().log.space_name()).unwrap_or_default();
            page = page.child(
                self.section("Your call", cx).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(icon("signal", 18., t.good()))
                        .child(div().flex_1().min_w_0().flex().flex_col().child(div().font_weight(FontWeight::SEMIBOLD).child(format!("In {channel}"))).child(div().text_size(px(13.)).text_color(t.text_muted).truncate().child(space_name)))
                        .child(button("leave-call", "Leave call", Kind::Danger, cx).on_click(cx.listener(|this, _, _, cx| {
                            this.leave_voice(cx);
                            cx.notify();
                        }))),
                ),
            );
        }

        let input_select = self.select("input", "Microphone", &inputs, &s.input, &sys_in, cx);
        let output_select = self.select("output", "Speaker", &outputs, &s.output, &sys_out, cx);
        let vol = |label: &str, shown: String| div().flex().justify_between().child(div().text_size(px(13.5)).text_color(t.text_secondary).child(label.to_string())).child(div().text_size(px(12.5)).text_color(t.text_muted).child(shown));
        page = page.child(
            self.section("Devices", cx)
                .child(div().flex().gap(px(12.)).items_start().child(input_select).child(output_select))
                .when(self.settings.devices.is_none(), |d| d.child(note("Looking for your devices…", cx)))
                .child(
                    div()
                        .mt(px(6.))
                        .flex()
                        .gap(px(20.))
                        .child(div().flex_1().flex().flex_col().gap(px(4.)).child(vol("Input volume", format!("{}%", (s.input_volume * 100.0).round()))).child(self.slider("in-vol", s.input_volume / 2.0, None, false, cx)))
                        .child(div().flex_1().flex().flex_col().gap(px(4.)).child(vol("Output volume", format!("{}%", (s.output_volume * 100.0).round()))).child(self.slider("out-vol", s.output_volume, None, false, cx))),
                ),
        );

        let meter = |level: f32, colour: gpui::Hsla| {
            div()
                .w_full()
                .h_full()
                .min_h(px(8.))
                .p(px(1.))
                .rounded(px(999.))
                .border_1()
                .border_color(t.border)
                .bg(t.surface_2)
                .child(div().h_full().w(gpui::relative(level)).rounded(px(999.)).bg(colour))
        };
        let device_name = if s.input.is_empty() { sys_in.clone() } else { s.input.clone() };
        page = page.child(
            self.section("Mic test", cx)
                .child(note("Talk, and watch the bar. Hear yourself plays back what others would hear.", cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(t.border)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    icon_button_text("mic-test", if testing { "stop" } else { "mic" }, if testing { "Stop test" } else { "Test mic" }, false, cx)
                                        .on_click(cx.listener(|this, _, _, cx| this.toggle_test(cx))),
                                )
                                .when(testing, |d| {
                                    d.child(icon_button_text("hear", "volume", "Hear yourself", hearing, cx).on_click(cx.listener(|_, _, _, cx| {
                                        if let Some(engine) = audio::running() {
                                            engine.hear_yourself(!engine.hearing_yourself());
                                        }
                                        cx.notify();
                                    })))
                                })
                                .child(div().flex_1().min_w(px(40.)).h(px(8.)).child(meter(if engine.is_some() { level } else { 0.0 }, t.good()))),
                        )
                        .when(testing && hearing, |d| d.child(note("Wear headphones, or the speaker plays back into the mic.", cx)))
                        .when(testing, |d| d.child(div().text_size(px(12.5)).text_color(t.text_muted).truncate().child(device_name)))
                        .children(self.settings.test_error.clone().map(|e| div().text_size(px(13.)).text_color(t.danger).child(e))),
                ),
        );

        let threshold_at = (s.threshold - QUIET_DB) / (LOUD_DB - QUIET_DB);
        let gate_colour = if s.auto_sensitivity || open { t.good() } else { t.text_muted };
        let gauge = self.slider("threshold", threshold_at, Some(meter(if engine.is_some() { level } else { 0.0 }, gate_colour).into_any_element()), s.auto_sensitivity, cx);
        page = page.child(
            self.section("Input sensitivity", cx)
                .child(switch_row("auto-sense", "Set the sensitivity for me", "Off: your mic opens only above the line", s.auto_sensitivity, cx).on_click(cx.listener(|this, _, _, cx| {
                    this.change_mic(|s| s.auto_sensitivity = !s.auto_sensitivity, cx);
                })))
                .child(gauge)
                .child(note("Start the mic test to see your level. Green means the others hear you.", cx)),
        );
        page = page.child(
            self.section("Voice processing", cx)
                .child(switch_row("p-echo", "Echo cancellation", "Takes what your speakers play back out of your mic", s.echo, cx).on_click(cx.listener(|this, _, _, cx| this.change_mic(|s| s.echo = !s.echo, cx))))
                .child(switch_row("p-denoise", "Noise suppression", if s.smart { "Not needed while smart noise removal is on" } else { "Quiets steady sounds: fans, hum, traffic" }, s.denoise, cx).on_click(cx.listener(|this, _, _, cx| this.change_mic(|s| s.denoise = !s.denoise, cx))))
                .child(switch_row("p-smart", "Smart noise removal", "Sends your voice and nothing else: no keyboard, clicks, fans or barking", s.smart, cx).on_click(cx.listener(|this, _, _, cx| this.change_mic(|s| s.smart = !s.smart, cx))))
                .child(switch_row("p-gain", "Automatic gain", "Brings a quiet voice up and a loud one down", s.auto_gain, cx).on_click(cx.listener(|this, _, _, cx| this.change_mic(|s| s.auto_gain = !s.auto_gain, cx)))),
        );

        page = page.child(self.section("Your equalizer", cx).child(note("Shapes your voice as everybody hears it. Try it with the mic test and Hear yourself.", cx)).child(self.eq_editor(true, s.eq, cx)));

        let mut voices = div().grid().grid_cols(3).gap(px(8.));
        for (id, label, about) in VOICES {
            let on = s.voice == *id;
            voices = voices.child(
                div()
                    .id(SharedString::from(format!("voice-{id}")))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(10.))
                    .border_1()
                    .cursor_pointer()
                    .when(on, |d| d.bg(t.accent_soft).border_color(t.accent))
                    .when(!on, |d| d.border_color(t.border).hover(|s| s.bg(t.surface_2)))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(if on { t.accent_text } else { t.text_primary }).child(*label))
                    .child(div().text_size(px(12.)).text_color(t.text_muted).truncate().child(*about))
                    .on_click(cx.listener(move |this, _, _, cx| this.change_mic(|s| s.voice = id.to_string(), cx))),
            );
        }
        page = page.child(self.section("Voice changer", cx).child(note("Everybody in your calls hears the voice you pick.", cx)).child(voices));

        page.into_any_element()
    }
}

pub(crate) fn note(text: &str, cx: &App) -> impl IntoElement {
    let t = theme(cx);
    div().text_size(px(13.)).line_height(px(18.)).text_color(t.text_muted).child(text.to_string())
}

use gpui::App;

fn icon_button_text(id: &'static str, glyph: &str, label: &'static str, on: bool, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = theme(cx);
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(36.))
        .px(px(14.))
        .rounded(px(10.))
        .cursor_pointer()
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .when(on, |d| d.bg(t.accent_soft).text_color(t.accent_text))
        .when(!on, |d| d.bg(t.surface_1).border_1().border_color(t.border).text_color(t.text_primary).hover(|s| s.bg(t.surface_2)))
        .child(icon(glyph, 15., if on { t.accent_text } else { t.text_primary }))
        .child(label)
}

pub fn switch_row(id: &'static str, label: &'static str, about: &'static str, on: bool, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = theme(cx);
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(14.))
        .min_h(px(52.))
        .px(px(14.))
        .py(px(8.))
        .rounded(px(10.))
        .border_1()
        .border_color(t.border)
        .cursor_pointer()
        .hover(|s| s.bg(t.surface_2))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(label))
                .child(div().text_size(px(12.5)).line_height(px(17.)).text_color(t.text_muted).child(about)),
        )
        .child(
            div()
                .flex_none()
                .relative()
                .w(px(38.))
                .h(px(22.))
                .rounded(px(11.))
                .when(on, |d| d.bg(t.brand))
                .when(!on, |d| d.bg(t.surface_2).border_1().border_color(t.border_strong))
                .child(div().absolute().top(px(3.)).left(px(if on { 19. } else { 3. })).size(px(16.)).rounded(px(8.)).bg(if on { t.on_brand } else { t.text_muted })),
        )
}
