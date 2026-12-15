//! Your account on more than one device: giving it to a new one, taking it from an old one, a
//! recovery key, a backup file, and logging out. The codes, keys and files are the web app's own.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gpui::{canvas, div, fill, point, prelude::*, px, size, AnyElement, Bounds, ClipboardItem, Context, FontWeight, Window};
use nook_core::book::{default_server, known_servers, new_space_server};
use nook_core::bytes::now_ms;
use nook_core::link::{self, Arrived, LinkState, Offer};
use nook_core::server::{server_tag, server_url};
use nook_core::{rt, store::store, vault};

use crate::app::{Dialog, NookApp};
use crate::settings::note;
use crate::theme::{self, theme, Theme, DISPLAY};
use crate::widgets::{avatar, button, field_frame, ghost, icon, label, Kind};

/// When a backup was last saved here, as the web app keeps it.
const SAVED_KEY: &str = "nook.backup.v1";
/// The new device takes the account within a second or two of it being left.
const SLOW: Duration = Duration::from_secs(15);
/// The largest file that is read as a backup: a real one is a few kilobytes.
const MOST_BACKUP: u64 = 16 * 1024 * 1024;
/// One square of the QR code, and the white around it.
const DOT: f32 = 5.;
const QUIET: f32 = 4. * DOT;

/// What the Link a device dialog shows.
#[derive(Clone)]
pub enum Giving {
    Making,
    Code(Offer),
    /// Left for a new device that shows its own code. `slow`: it should have taken it by now.
    Sent { offer: Offer, slow: bool },
    /// `opened`: the other device had taken it before this.
    News { state: LinkState, opened: bool },
    Failed(String),
}

#[derive(Default)]
pub struct Linking {
    pub giving: Option<Giving>,
    /// An account that came to this computer, until somebody says it is theirs.
    pub arrived: Option<Arrived>,
    /// A backup with a password: the name in it, and the file.
    pub locked: Option<(String, String)>,
    /// A recovery key just made, with its server. It shows once.
    pub made_key: Option<(String, String)>,
    pub busy: bool,
    /// Ends the link, or the wait, that is going on.
    stop: Option<Arc<AtomicBool>>,
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn day(iso: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(iso).map(|at| at.with_timezone(&chrono::Local).format("%-d %B %Y").to_string()).unwrap_or_default()
}

/// What logging out would cost: the ways back in this device knows of.
fn log_out_words(backup: bool, key: bool) -> String {
    let start = "This computer forgets you: your key, your spaces and your settings.";
    let ways = match (backup, key) {
        (true, true) => "your backup file or your recovery key",
        (true, false) => "your backup file",
        (false, true) => "your recovery key",
        (false, false) => return format!("{start} You have no backup or recovery key from here. If no other device is signed in as you, you lose this account and its spaces for good."),
    };
    format!("{start} To come back, choose “I have an account”, then link from another device or use {ways}.")
}

/// The dialog's words for how a link went.
fn news_words(state: LinkState, opened: bool) -> (&'static str, &'static str) {
    match state {
        LinkState::Opened => ("Your other device has the code", "Waiting for it to say yes…"),
        LinkState::Linked => ("Linked", "Your other device is you now, with the same spaces and messages."),
        LinkState::Declined => ("Not linked", "The other device did not take the account. The code is used up."),
        _ if opened => ("No word from the other device", "It took the code, but never said how it went. If your spaces are there, you are done. If not, make a new code."),
        _ => ("The code ran out", "A code works for ten minutes. Nobody used this one."),
    }
}

/// A QR code, black on white whatever the theme: cameras want it that way.
fn qr(text: &str) -> Option<AnyElement> {
    let code = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::M).ok()?;
    let wide = code.width();
    let dark: Vec<bool> = code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect();
    let dots = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            for y in 0..wide {
                let mut x = 0;
                while x < wide {
                    let from = x;
                    while x < wide && dark[y * wide + x] {
                        x += 1;
                    }
                    if x > from {
                        let at = bounds.origin + point(px(from as f32 * DOT), px(y as f32 * DOT));
                        window.paint_quad(fill(Bounds::new(at, size(px((x - from) as f32 * DOT), px(DOT))), gpui::black()));
                    }
                    x += 1;
                }
            }
        },
    )
    .size(px(wide as f32 * DOT));
    Some(div().flex_none().p(px(QUIET)).rounded(px(12.)).bg(gpui::white()).child(dots).into_any_element())
}

fn big(text: String, at: f32, t: &Theme) -> gpui::Div {
    div().font_family(theme::mono()).font_weight(FontWeight::BOLD).text_size(px(at)).line_height(px(at * 1.3)).text_color(t.accent_text).child(text)
}

fn warn(words: &'static str, t: &Theme) -> impl IntoElement {
    div()
        .flex()
        .gap(px(10.))
        .p(px(12.))
        .rounded(px(12.))
        .bg(t.surface_2)
        .child(div().pt(px(1.)).child(icon("shield", 16., t.text_secondary)))
        .child(div().flex_1().min_w_0().text_size(px(13.)).line_height(px(18.)).text_color(t.text_secondary).child(words))
}

fn welcome_card(t: &Theme) -> gpui::Div {
    div().w(px(460.)).my_auto().flex_none().flex().flex_col().gap(px(14.)).p(px(32.)).rounded(px(20.)).bg(t.surface_1).border_1().border_color(t.border).shadow_lg()
}

impl NookApp {
    /// Ends whatever link or wait was going on, and gives the flag that ends the next.
    fn next_link(&mut self) -> Arc<AtomicBool> {
        self.end_link();
        let stop = Arc::new(AtomicBool::new(false));
        self.linking.stop = Some(stop.clone());
        stop
    }

    pub fn end_link(&mut self) {
        if let Some(stop) = self.linking.stop.take() {
            stop.store(true, Ordering::SeqCst);
        }
    }

    // ---- Giving this account to a new device ----

    pub fn open_link_device(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_dialog(Dialog::LinkDevice, window, cx);
        self.linking.giving = Some(Giving::Making);
        self.offer_account(None, cx);
    }

    /// Leaves the account on the server, under a new code or the one typed, and follows it.
    fn offer_account(&mut self, typed: Option<(String, String)>, cx: &mut Context<Self>) {
        let sent = typed.is_some();
        let stop = self.next_link();
        self.error = None;
        self.linking.busy = sent;
        cx.notify();
        let made = cx.background_executor().spawn(async move { rt::wait(link::offer_link(typed)) });
        cx.spawn(async move |this, cx| {
            let made = made.await;
            let _ = this.update(cx, |this, cx| {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                this.linking.busy = false;
                match made {
                    Ok(offer) => {
                        this.linking.giving = Some(if sent { Giving::Sent { offer: offer.clone(), slow: false } } else { Giving::Code(offer.clone()) });
                        this.follow_offer(offer, stop, cx);
                    }
                    Err(why) => {
                        // The code on show still works: it is followed again.
                        match this.linking.giving.clone() {
                            Some(Giving::Code(offer)) if sent => {
                                this.error = Some(why);
                                this.follow_offer(offer, stop, cx);
                            }
                            _ => this.linking.giving = Some(Giving::Failed(why)),
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows what becomes of a link, and the time it has left, until `stop`.
    fn follow_offer(&mut self, offer: Offer, stop: Arc<AtomicBool>, cx: &mut Context<Self>) {
        let until = offer.until;
        let stopped = stop.clone();
        cx.spawn(async move |this, cx| {
            let (mut was, mut at) = (LinkState::Waiting, None);
            loop {
                let (asked, mut from) = (offer.clone(), at);
                let told = cx.background_executor().spawn(async move {
                    rt::wait(async move {
                        let state = link::watch_offer(&asked, was, &mut from).await;
                        (state, from)
                    })
                });
                let (state, place) = told.await;
                let Some(state) = state else { return };
                at = place;
                let opened = was == LinkState::Opened;
                was = state;
                let on = this.update(cx, |this, cx| {
                    if stopped.load(Ordering::SeqCst) {
                        return false;
                    }
                    this.linking.giving = Some(Giving::News { state, opened });
                    this.error = None;
                    cx.notify();
                    true
                });
                if !matches!(on, Ok(true)) || state != LinkState::Opened {
                    return;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let began = std::time::Instant::now();
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let on = this.update(cx, |this, cx| {
                    if stop.load(Ordering::SeqCst) {
                        return false;
                    }
                    let over = now_ms() >= until;
                    match this.linking.giving.as_mut() {
                        Some(Giving::Code(_)) if !over => {}
                        Some(Giving::Sent { slow, .. }) if !over => *slow = began.elapsed() > SLOW,
                        Some(Giving::Code(_) | Giving::Sent { .. }) => this.linking.giving = Some(Giving::News { state: LinkState::Gone, opened: false }),
                        _ => return false,
                    }
                    cx.notify();
                    true
                });
                if !matches!(on, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// The code the new device shows was typed here.
    pub fn send_to_code(&mut self, cx: &mut Context<Self>) {
        if self.linking.busy || !matches!(self.linking.giving, Some(Giving::Code(_))) {
            return;
        }
        let fallback = [new_space_server(), default_server()].into_iter().find(|s| !s.is_empty()).or_else(|| known_servers().first().cloned()).unwrap_or_default();
        match link::read_offer(self.field_a.read(cx).text(), &fallback) {
            Some(typed) => self.offer_account(Some(typed), cx),
            None => {
                self.error = Some("That isn’t a code. It is three groups of four letters and numbers.".into());
                cx.notify();
            }
        }
    }

    pub fn render_link_device(&mut self, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let middle = || div().flex().flex_col().items_center().text_center().gap(px(12.));
        let news = |title: &str, words: String, again: bool, cx: &mut Context<Self>| {
            middle()
                .py(px(12.))
                .child(ghost(64., cx))
                .child(div().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(22.)).line_height(px(28.)).child(title.to_string()))
                .child(div().w_full().max_w(px(360.)).text_size(px(14.)).line_height(px(20.)).text_color(t.text_secondary).child(words))
                .when(again, |d| d.child(button("link-again", "Make a new code", Kind::Primary, cx).on_click(cx.listener(|this, _, window, cx| this.open_link_device(window, cx)))))
                .into_any_element()
        };
        match self.linking.giving.clone() {
            None | Some(Giving::Making) => middle().py(px(40.)).text_color(t.text_muted).child("Making a code…").into_any_element(),
            Some(Giving::Failed(why)) => news("That did not work", why, true, cx),
            Some(Giving::News { state, opened }) => {
                let (title, words) = news_words(state, opened);
                news(title, words.into(), !matches!(state, LinkState::Opened | LinkState::Linked), cx)
            }
            Some(Giving::Sent { slow: false, .. }) => news("Sent to the new device", "It asks for the account in a moment.".into(), false, cx),
            Some(Giving::Sent { offer, .. }) => {
                let places = offer.servers.iter().map(|s| server_tag(s)).collect::<Vec<_>>().join(", ");
                news("The new device has not picked it up", format!("Check that it still shows {}, and that the server under the code is {places}.", offer.code), true, cx)
            }
            Some(Giving::Code(offer)) => {
                let left = ((offer.until - now_ms()) / 1000).max(0);
                let server = offer.servers.first().map(|s| server_tag(s)).unwrap_or_default();
                let copied = offer.link.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(
                        middle()
                            .child(div().text_size(px(14.)).text_color(t.text_secondary).child("Point the camera of your phone at this code."))
                            .children(qr(&offer.link))
                            .child(button("copy-offer", "Copy link", Kind::Secondary, cx).on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                                this.say("Link copied. Open it on the other device.", cx);
                            })))
                            .child(div().w_full().text_size(px(13.)).text_color(t.text_muted).child("or open Nook on the other device, choose “I have an account”, and type this"))
                            .child(big(offer.code.clone(), 26., &t))
                            .child(div().text_size(px(13.)).text_color(t.text_muted).child(format!("Server: {server}  ·  works once, for {}:{:02} more", left / 60, left % 60))),
                    )
                    .child(div().h(px(1.)).flex_none().bg(t.border))
                    .child(label("Does the new device show a code? Type it here", cx))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(div().flex_1().min_w_0().child(field_frame(focused, cx).child(self.field_a.clone())))
                            .child(button("send-code", if self.linking.busy { "Sending…" } else { "Link it" }, Kind::Secondary, cx).h(px(42.)).on_click(cx.listener(|this, _, _, cx| this.send_to_code(cx)))),
                    )
                    .child(warn("Only use this on your own device. Whoever uses it becomes you.", &t))
                    .into_any_element()
            }
        }
    }

    // ---- Taking an account here, at the welcome ----

    /// An account came: it is shown before this computer becomes it.
    fn account_came(&mut self, came: Result<Arrived, String>, cx: &mut Context<Self>) {
        self.linking.busy = false;
        match came {
            Ok(arrived) => {
                self.end_link();
                self.waiting = None;
                self.error = None;
                self.linking.arrived = Some(arrived);
            }
            Err(why) => self.error = Some(why),
        }
        cx.notify();
    }

    /// The server typed under the code, or the one this device knows.
    fn link_server(&self, cx: &Context<Self>) -> String {
        let typed = server_url(self.welcome_server.read(cx).text());
        if typed.is_empty() {
            default_server()
        } else {
            typed
        }
    }

    /// Takes what was typed or pasted: a link, a code, or a recovery key.
    pub fn take_link(&mut self, cx: &mut Context<Self>) {
        if self.linking.busy {
            return;
        }
        let raw = self.link_input.read(cx).text().to_string();
        let server = self.link_server(cx);
        let offer = link::read_offer(&raw, &server);
        let key = vault::read_key(&raw, &server);
        if offer.is_none() && key.is_none() {
            let lacks_server = link::read_offer(&raw, "a.b").is_some() || vault::read_key(&raw, "a.b").is_some();
            self.error = Some(if lacks_server { "Type the server too. It is under the code on your other device." } else { "That isn’t a link, a code or a recovery key. A code is three groups of four." }.into());
            return cx.notify();
        }
        self.linking.busy = true;
        self.error = None;
        cx.notify();
        let asked = cx.background_executor().spawn(async move {
            rt::wait(async move {
                match (offer, key) {
                    (Some((code, server)), _) => link::open_offer(&code, &server).await,
                    (_, Some((key, server))) => vault::open_recovery_key(&key, &server).await,
                    _ => Err(String::new()),
                }
            })
        });
        cx.spawn(async move |this, cx| {
            let came = asked.await;
            let _ = this.update(cx, |this, cx| this.account_came(came, cx));
        })
        .detach();
    }

    /// Shows a code here for the signed-in device to type, and waits for the account.
    pub fn show_code(&mut self, cx: &mut Context<Self>) {
        let server = self.link_server(cx);
        if server.is_empty() {
            self.error = Some("Type your server first: the code waits there. It is in Settings, Servers on your other device.".into());
            return cx.notify();
        }
        let stop = self.next_link();
        let waiting = link::start_waiting(&server);
        self.waiting = Some(waiting.clone());
        self.error = None;
        cx.notify();
        let stopped = stop.clone();
        let asked = cx.background_executor().spawn(async move { rt::wait(link::wait_for_link(waiting, move || stopped.load(Ordering::SeqCst))) });
        cx.spawn(async move |this, cx| {
            let came = asked.await;
            let _ = this.update(cx, |this, cx| {
                if stop.load(Ordering::SeqCst) {
                    // Too late: the other device hears that nothing came of it.
                    if let Ok(arrived) = came {
                        rt::spawn(async move { arrived.answer(false).await });
                    }
                    return;
                }
                this.waiting = None;
                this.account_came(came, cx);
            });
        })
        .detach();
    }

    pub fn stop_waiting(&mut self, cx: &mut Context<Self>) {
        self.end_link();
        self.waiting = None;
        cx.notify();
    }

    fn choose_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asked = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Use this backup".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = asked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update_in(cx, |this, window, cx| this.take_backup(&path, window, cx));
        })
        .detach();
    }

    pub fn take_backup(&mut self, path: &std::path::Path, window: &mut Window, cx: &mut Context<Self>) {
        let small = std::fs::metadata(path).is_ok_and(|m| m.len() < MOST_BACKUP);
        let text = if small { std::fs::read_to_string(path).unwrap_or_default() } else { String::new() };
        self.error = None;
        match link::read_backup(&text) {
            None => self.error = Some("That file is not a Nook backup. Its name starts with nook-.".into()),
            Some((name, true)) => {
                self.linking.locked = Some((name, text));
                self.field_a.update(cx, |f, cx| {
                    f.masked = true;
                    f.set_placeholder("The password you gave it".to_string(), cx);
                    f.set_text(String::new(), cx);
                });
                crate::widgets::input::focus(&self.field_a, window, cx);
            }
            Some((_, false)) => return self.account_came(link::open_backup(&text, ""), cx),
        }
        cx.notify();
    }

    pub fn open_locked_backup(&mut self, cx: &mut Context<Self>) {
        let Some((_, text)) = self.linking.locked.clone().filter(|_| !self.linking.busy) else { return };
        let password = self.field_a.read(cx).text().to_string();
        self.linking.busy = true;
        self.error = None;
        cx.notify();
        let asked = cx.background_executor().spawn(async move { link::open_backup(&text, &password) });
        cx.spawn(async move |this, cx| {
            let came = asked.await;
            let _ = this.update(cx, |this, cx| this.account_came(came, cx));
        })
        .detach();
    }

    fn leave_locked(&mut self, cx: &mut Context<Self>) {
        self.linking.locked = None;
        self.error = None;
        self.field_a.update(cx, |f, cx| {
            f.masked = false;
            f.set_text(String::new(), cx);
        });
        cx.notify();
    }

    /// Yes, or no, to the account that came.
    fn answer_arrived(&mut self, yes: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(arrived) = self.linking.arrived.take() else { return };
        self.leave_locked(cx);
        self.link_input.update(cx, |f, cx| f.clear(cx));
        let done = if yes { link::adopt(&arrived.bundle).map(Some) } else { Ok(None) };
        let linked = matches!(done, Ok(Some(_)));
        rt::spawn(async move { arrived.answer(linked).await });
        match done {
            Ok(Some(name)) => self.adopted(name, window, cx),
            Ok(None) => cx.notify(),
            Err(why) => {
                self.error = Some(why);
                cx.notify();
            }
        }
    }

    /// The account that came: whose it is, and whether to be them.
    fn render_arrived(&mut self, arrived: &Arrived, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let bundle = &arrived.bundle;
        let name = if bundle.n.is_empty() { "this account".to_string() } else { bundle.n.clone() };
        let key = nook_core::identity::public_key_of(&bundle.k);
        let servers = bundle.servers.iter().map(|s| server_tag(s)).collect::<Vec<_>>().join(", ");
        welcome_card(&t)
            .items_center()
            .text_center()
            .child(avatar(&key, &name, bundle.a.as_deref().unwrap_or(""), 88., cx))
            .child(div().w_full().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(28.)).line_height(px(34.)).child(format!("Are you {name}?")))
            .child(div().w_full().text_size(px(14.)).line_height(px(20.)).text_color(t.text_secondary).child("This computer becomes that account, with its spaces, messages and settings."))
            .when(!servers.is_empty(), |d| d.child(div().w_full().text_size(px(13.)).text_color(t.text_muted).child(format!("On {servers}"))))
            .child(div().w_full().text_left().child(warn("Only go on if you did this yourself, on your own device. Whoever else made the code or the file holds the key to this account, and could read what you write.", &t)))
            .child(button("arrived-yes", format!("Continue as {name}"), Kind::Primary, cx).w_full().on_click(cx.listener(|this, _, window, cx| this.answer_arrived(true, window, cx))))
            .child(button("arrived-no", "That’s not me", Kind::Ghost, cx).w_full().on_click(cx.listener(|this, _, window, cx| this.answer_arrived(false, window, cx))))
            .into_any_element()
    }

    /// "I have an account": every way back in, the easy ones first.
    pub fn render_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        if let Some(arrived) = self.linking.arrived.clone() {
            return self.render_arrived(&arrived, cx);
        }
        let (password_on, link_on, server_on) = {
            let on = |f: &gpui::Entity<crate::widgets::input::TextInput>| f.read(cx).focus_handle_ref().is_focused(window);
            (on(&self.field_a), on(&self.link_input), on(&self.welcome_server))
        };
        let error = self.error.clone().map(|e| div().text_size(px(14.)).text_color(t.danger).child(e));
        let title = |words: String| div().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(28.)).line_height(px(34.)).child(words);
        if let Some((name, _)) = self.linking.locked.clone() {
            return welcome_card(&t)
                .child(title(if name.is_empty() { "This backup has a password".into() } else { format!("The backup of {name}") }))
                .child(label("Password", cx))
                .child(field_frame(password_on, cx).child(self.field_a.clone()))
                .children(error)
                .child(button("open-backup", if self.linking.busy { "Opening…" } else { "Open it" }, Kind::Primary, cx).w_full().on_click(cx.listener(|this, _, _, cx| this.open_locked_backup(cx))))
                .child(button("locked-back", "Back", Kind::Ghost, cx).w_full().on_click(cx.listener(|this, _, _, cx| this.leave_locked(cx))))
                .into_any_element();
        }
        let mut card = welcome_card(&t)
            .child(title("Welcome back".into()))
            .child(div().text_color(t.text_secondary).text_size(px(14.)).child("You stay the same person, in the same spaces, with the same name."));
        if let Some(name) = self.found.as_ref().map(|f| f.name.clone()) {
            card = card
                .child(label("On this computer", cx))
                .child(note("The old Nook app is signed in here.", cx))
                .child(button("bring-over", format!("Continue as {name}"), Kind::Accent, cx).w_full().on_click(cx.listener(|this, _, window, cx| this.bring_over(window, cx))))
                .child(div().h(px(1.)).flex_none().bg(t.border));
        }
        card = card
            .child(note("On your other device, open Settings, Devices & backup, then Link a device. Copy its link, or type its code here. A recovery key works here too.", cx))
            .child(label("Link, code or recovery key", cx))
            .child(field_frame(link_on, cx).child(self.link_input.clone()))
            .when(known_servers().is_empty(), |d| d.child(label("Server: it is under the code", cx)).child(field_frame(server_on, cx).child(self.welcome_server.clone())))
            .child(button("take-link", if self.linking.busy { "Looking for you…" } else { "Continue" }, Kind::Primary, cx).w_full().on_click(cx.listener(|this, _, _, cx| this.take_link(cx))))
            .children(error);
        card = match self.waiting.clone() {
            Some(w) => card.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .text_center()
                    .gap(px(8.))
                    .p(px(16.))
                    .rounded(px(14.))
                    .bg(t.surface_2)
                    .child(div().w_full().text_size(px(13.)).text_color(t.text_secondary).child("Type this under Link a device, on your other device:"))
                    .child(big(w.code.clone(), 28., &t))
                    .child(div().text_size(px(12.)).text_color(t.text_muted).child(format!("Server: {}  ·  waiting…", server_tag(&w.server))))
                    .child(button("stop-wait", "Stop", Kind::Ghost, cx).on_click(cx.listener(|this, _, _, cx| this.stop_waiting(cx)))),
            ),
            None => card.child(button("show-code", "Show a code to type on the other device", Kind::Secondary, cx).w_full().on_click(cx.listener(|this, _, _, cx| this.show_code(cx)))),
        };
        card.child(button("use-backup", "Use a backup file", Kind::Secondary, cx).w_full().on_click(cx.listener(|this, _, window, cx| this.choose_backup(window, cx))))
            .child(button("welcome-back", "Back", Kind::Ghost, cx).w_full().on_click(cx.listener(|this, _, window, cx| {
                this.stop_waiting(cx);
                this.has_account = false;
                this.error = None;
                crate::widgets::input::focus(&this.welcome_name, window, cx);
            })))
            .into_any_element()
    }

    // ---- Settings, Devices & backup ----

    pub fn settings_devices(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let key = vault::recovery();
        let saved = store().get(SAVED_KEY).map(|at| day(&at)).filter(|d| !d.is_empty());
        let row = || div().flex().flex_wrap().gap(px(8.));
        let (has_key, has_backup) = (key.is_some(), saved.is_some());
        let key_words = match &key {
            Some(key) => format!("A recovery key is in use, made {}. It is the way back in if you lose every device.", day(&key.at)),
            None => "A code to keep in your password manager. It is the way back in if you lose every device.".into(),
        };
        let backup_words = match saved {
            Some(day) => format!("Your account in one small file. You saved one on {day}."),
            None => "Your account in one small file, in case this computer is lost. You have not saved one here yet.".into(),
        };
        let making = if self.linking.busy {
            "Making it…"
        } else if has_key {
            "Make a new recovery key"
        } else {
            "Make a recovery key"
        };
        div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(
                self.section("Other devices", cx)
                    .child(note("Use Nook on your phone or another computer, with the same spaces and messages.", cx))
                    .child(row().child(button("link-device", "Link a device", Kind::Primary, cx).on_click(cx.listener(|this, _, window, cx| this.open_link_device(window, cx))))),
            )
            .child(
                self.section("Recovery key", cx).child(note(&key_words, cx)).child(
                    row()
                        .child(button("make-key", making, Kind::Secondary, cx).on_click(cx.listener(|this, _, window, cx| this.make_recovery_key(window, cx))))
                        .when_some(key, |d, key| d.child(button("drop-key", "Remove", Kind::Ghost, cx).on_click(cx.listener(move |this, _, _, cx| this.drop_recovery_key(key.clone(), cx))))),
                ),
            )
            .child(
                self.section("Backup", cx)
                    .child(note(&backup_words, cx))
                    .child(row().child(button("save-backup", "Save a backup", Kind::Secondary, cx).on_click(cx.listener(|this, _, window, cx| this.open_dialog(Dialog::SaveBackup, window, cx))))),
            )
            .child(
                self.section("Log out", cx)
                    .child(note("Nook forgets you on this computer. Your spaces and messages stay on your other devices.", cx))
                    .child(row().child(
                        button("log-out", "Log out", Kind::Danger, cx).on_click(cx.listener(move |this, _, window, cx| this.open_dialog(Dialog::LogOut { about: log_out_words(has_backup, has_key) }, window, cx))),
                    )),
            )
            .into_any_element()
    }

    fn make_recovery_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.linking.busy {
            return;
        }
        self.linking.busy = true;
        cx.notify();
        let made = cx.background_executor().spawn(async move { rt::wait(vault::make_recovery_key(now_iso())) });
        cx.spawn_in(window, async move |this, cx| {
            let made = made.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.linking.busy = false;
                match made {
                    Ok(made) => {
                        this.open_dialog(Dialog::RecoveryKey, window, cx);
                        this.linking.made_key = Some(made);
                    }
                    Err(why) => this.say(why, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn drop_recovery_key(&mut self, key: vault::Record, cx: &mut Context<Self>) {
        let gone = cx.background_executor().spawn(async move { rt::wait(vault::drop_vault(&key)) });
        cx.spawn(async move |this, cx| {
            let gone = gone.await;
            let _ = this.update(cx, |this, cx| match gone {
                Ok(()) => this.say("The recovery key no longer works.", cx),
                Err(why) => this.say(format!("{why} The key still works."), cx),
            });
        })
        .detach();
    }

    /// The key just made: it shows once.
    pub fn render_recovery_key(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let Some((key, server)) = self.linking.made_key.clone() else { return div().into_any_element() };
        let tag = server_tag(&server);
        let whole = format!("{key}@{tag}");
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .p(px(16.))
                    .rounded(px(14.))
                    .bg(t.surface_2)
                    .child(big(key, 21., &t))
                    .child(div().text_size(px(13.)).text_color(t.text_muted).child(format!("Server: {tag}"))),
            )
            .child(warn("This is shown once and Nook keeps no copy. Anybody who has it can be you.", &t))
            .child(button("copy-key", "Copy the key", Kind::Primary, cx).on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(whole.clone()));
                this.say("Copied. Put it in your password manager.", cx);
            })))
            .into_any_element()
    }

    /// Asks where the backup goes, and writes it there.
    pub fn save_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.linking.busy {
            return;
        }
        self.linking.busy = true;
        self.error = None;
        cx.notify();
        let password = self.field_a.read(cx).text().to_string();
        let made = cx.background_executor().spawn(async move { link::backup_file(&password, &now_iso()) });
        cx.spawn_in(window, async move |this, cx| {
            let done: Result<bool, String> = async {
                let (name, text) = made.await?;
                let folder = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_default();
                let asked = cx.update(|_, cx| cx.prompt_for_new_path(&folder, Some(&name))).map_err(|e| e.to_string())?;
                let Ok(Ok(Some(path))) = asked.await else { return Ok(false) };
                std::fs::write(&path, text).map_err(|e| format!("The file could not be saved: {e}"))?;
                Ok(true)
            }
            .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.linking.busy = false;
                match done {
                    Ok(true) => {
                        store().set(SAVED_KEY, &now_iso());
                        if this.dialog == Some(Dialog::SaveBackup) {
                            this.close_dialog(window, cx);
                        }
                        this.say("Backup saved. Keep the file private.", cx);
                    }
                    Ok(false) => {}
                    Err(why) => this.error = Some(why),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_that_ran_out_is_told_apart() {
        assert_eq!(news_words(LinkState::Gone, false).0, "The code ran out");
        assert_eq!(news_words(LinkState::Gone, true).0, "No word from the other device");
        assert_eq!(news_words(LinkState::Linked, true).0, "Linked");
    }

    #[test]
    fn logging_out_names_the_ways_back() {
        assert!(log_out_words(false, false).contains("you lose this account"));
        assert!(log_out_words(true, true).contains("backup file or your recovery key"));
        assert!(!log_out_words(false, true).contains("backup"));
    }

    #[test]
    fn a_link_fits_in_a_qr_code() {
        assert!(qr("https://nookchat.app/#link=ABCDEFGHJKMN@a-rather-long-name.for-a-server.example.org:8443").is_some());
    }

    #[test]
    fn days_read_plainly() {
        assert!(day("2026-12-14T12:00:00.000Z").ends_with("December 2026"));
        assert_eq!(day("nonsense"), "");
    }
}
