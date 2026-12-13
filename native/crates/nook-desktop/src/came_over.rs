//! Coming from the old Nook, the app built on Electron: the account is found, brought over, and
//! shown to its owner, who hears that the old app can go and the login stays.

use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, Window};
use nook_core::import::{Found, CAME_OVER_KEY, NO_ADOPT_KEY};
use nook_core::{book, me, registry, store::store};

use crate::app::NookApp;
use crate::settings::note;
use crate::theme::{theme, Theme, DISPLAY};
use crate::widgets::{avatar, button, icon, space_face, Kind};

/// How many faces of spaces the card shows before it counts the rest.
const FACES: usize = 6;

/// The account came over, and its owner has not been told yet.
pub fn untold() -> bool {
    store().get(CAME_OVER_KEY).is_some()
}

pub fn told() {
    store().remove(CAME_OVER_KEY);
}

/// This person did not want the old app's account here.
pub fn turned_down() -> bool {
    store().get(NO_ADOPT_KEY).is_some()
}

/// The old app is still installed. Its installer gives no choice of folder. On a Mac the two
/// share the name Nook.app, so there is no telling.
pub fn old_app_installed() -> bool {
    cfg!(windows) && dirs::data_local_dir().is_some_and(|d| d.join("Programs").join("nook-desktop").join("Nook.exe").is_file())
}

/// Windows' list of installed apps, where the old one is uninstalled.
fn open_installed_apps() {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer.exe").arg("ms-settings:appsfeatures").spawn();
}

fn spaces_words(count: usize, listed: bool) -> String {
    match (count, listed) {
        (0, false) => "Looking for them…".into(),
        (0, true) => "They show up here once your server answers.".into(),
        (1, _) => "1 space".into(),
        (n, _) => format!("{n} spaces"),
    }
}

fn card(t: &Theme) -> gpui::Div {
    div()
        .w(px(500.))
        .my_auto()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(20.))
        .p(px(32.))
        .rounded(px(20.))
        .bg(t.surface_1)
        .border_1()
        .border_color(t.border)
        .shadow_lg()
}

/// The card in the middle of the window, or scrolled when the window is too short for it.
fn page(id: &'static str, card: impl IntoElement, t: &Theme) -> AnyElement {
    div().id(id).size_full().flex().flex_col().items_center().p(px(24.)).overflow_y_scroll().bg(t.surface_0).child(card).into_any_element()
}

/// A face, with a tick on it once that is who they are, the words under it, and what they mean.
fn head(face: AnyElement, done: bool, pill: &'static str, title: String, words: &'static str, t: &Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .text_center()
        .gap(px(12.))
        .child(
            div().relative().child(face).children(done.then(|| {
                div()
                    .absolute()
                    .right(px(-4.))
                    .bottom(px(-4.))
                    .size(px(32.))
                    .rounded(px(16.))
                    .bg(t.surface_1)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().size(px(24.)).rounded(px(12.)).bg(t.good()).flex().items_center().justify_center().child(icon("check", 14., t.surface_1)))
            })),
        )
        .child(div().px(px(10.)).py(px(3.)).rounded(px(12.)).bg(t.good().opacity(0.14)).text_color(t.good()).text_size(px(12.5)).line_height(px(18.)).font_weight(FontWeight::SEMIBOLD).child(pill))
        .child(div().w_full().font_family(DISPLAY).font_weight(FontWeight::BOLD).text_size(px(30.)).line_height(px(36.)).child(title))
        .child(div().max_w(px(400.)).text_color(t.text_secondary).child(words))
}

/// One thing that came over.
fn row(glyph: &'static str, title: &'static str, about: String, t: &Theme) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(div().size(px(36.)).flex_none().rounded(px(10.)).bg(t.accent_soft).flex().items_center().justify_center().child(icon(glyph, 18., t.accent_text)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .text_size(px(13.5))
                .line_height(px(19.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().truncate().text_color(t.text_secondary).child(about)),
        )
}

impl NookApp {
    /// An account in the old app, and none here: whether to be the same person.
    pub fn render_found(&mut self, found: Found, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let face = avatar(&nook_core::identity::public_key_of(&found.secret), &found.name, &found.picture, 88., cx);
        let card = card(&t)
            .child(head(
                face,
                false,
                "Found on this computer",
                format!("Are you {}?", found.name),
                "The old Nook app is signed in here. Bring that account over and you keep your name, your spaces and your settings.",
                &t,
            ))
            .children(self.error.clone().map(|e| div().text_size(px(14.)).text_color(t.danger).child(e)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(button("found-yes", format!("Continue as {}", found.name), Kind::Primary, cx).w_full().on_click(cx.listener(|this, _, window, cx| this.bring_over(window, cx))))
                    .child(button("found-no", "Use a different account", Kind::Ghost, cx).w_full().on_click(cx.listener(|this, _, window, cx| {
                        this.offer_found = false;
                        this.error = None;
                        crate::widgets::input::focus(&this.welcome_name, window, cx);
                        cx.notify();
                    }))),
            );
        page("found", card, &t)
    }

    /// The account came over: who they are here, what came with them, and what may go.
    pub fn render_came_over(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let name = me::display_name();
        let face = avatar(&me::identity().pubkey, &name, &store().get("nook.avatar.v1").unwrap_or_default(), 88., cx);

        let mut spaces = registry::all();
        spaces.sort_by(|a, b| a.room.id.cmp(&b.room.id));
        let mut faces = div().flex_none().flex().gap(px(4.));
        for space in spaces.iter().take(FACES) {
            let (mut title, picture) = {
                let chat = space.chat.lock();
                (chat.log.space_name(), chat.log.space_picture())
            };
            if title.is_empty() {
                title = space.note().map(|n| n.title).unwrap_or_default();
            }
            faces = faces.child(space_face(&space.room.id, &title, &picture, 28., cx));
        }
        if spaces.len() > FACES {
            faces = faces.child(div().h(px(28.)).px(px(6.)).flex().items_center().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_muted).child(format!("+{}", spaces.len() - FACES)));
        }
        let servers = book::known_servers().iter().map(|s| nook_core::server::server_tag(s)).collect::<Vec<_>>().join(", ");
        let came = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(row("user", "Your account", "The same name, picture, login and settings.".into(), &t))
            .child(row("home", "Your spaces", spaces_words(spaces.len(), registry::listed()), &t).child(faces))
            .child(row("server", "Your servers", servers, &t));

        let installed = old_app_installed();
        let (title, words) = if installed {
            ("You can uninstall the old Nook", "This app has its own copy of your login, so you stay signed in. Just don’t choose Delete account in the old app: that deletes your account everywhere.")
        } else {
            ("You don’t need the old Nook any more", "This app has its own copy of your login. You stay signed in with the old app gone.")
        };
        let safe = div()
            .flex()
            .gap(px(12.))
            .p(px(14.))
            .rounded(px(14.))
            .bg(t.surface_2)
            .child(div().pt(px(1.)).child(icon("lock", 18., t.good())))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().text_size(px(13.)).line_height(px(19.)).text_color(t.text_secondary).child(words)),
            );

        let card = card(&t)
            .child(head(face, true, "Signed in from the old Nook app", format!("Welcome back, {name}"), "We found your account on this computer and brought it over. There is nothing to set up.", &t))
            .child(came)
            .child(safe)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(button("came-over-go", "Open Nook", Kind::Primary, cx).w_full().on_click(cx.listener(|this, _, window, cx| this.came_over_done(window, cx))))
                    .child(button("came-over-not-me", "Not you? Use a different account", Kind::Ghost, cx).w_full().on_click(cx.listener(|_, _, _, cx| crate::account::forget_here(cx)))),
            );
        page("came-over", card, &t)
    }

    /// Told, and on to the spaces.
    pub fn came_over_done(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        told();
        self.came_over = false;
        self.old_app_is_me = old_app_installed();
        crate::widgets::input::focus(&self.composer, window, cx);
        self.whats_new_after_start(cx);
        cx.notify();
    }

    /// In Settings, Profile, while the old app is still here with the same account: it may go.
    pub fn settings_old_app(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.old_app_is_me || !old_app_installed() {
            return None;
        }
        Some(
            self.section("The old Nook app", cx)
                .child(note("It is still on this computer, signed in as you. You can uninstall it: this app has its own copy of your login, so you stay signed in here. Just don’t choose Delete account in the old app: that deletes your account everywhere.", cx))
                .child(div().flex().child(button("old-app-uninstall", "Open installed apps", Kind::Secondary, cx).on_click(|_, _, _| open_installed_apps())))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaces_are_counted_plainly() {
        assert_eq!(spaces_words(0, false), "Looking for them…");
        assert_eq!(spaces_words(1, true), "1 space");
        assert_eq!(spaces_words(4, false), "4 spaces");
        assert!(spaces_words(0, true).contains("server"));
    }
}
