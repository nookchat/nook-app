//! Picking what to share: a menu by the button with a live picture of each screen and window,
//! not Windows' own picker in a window of its own.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gpui::{anchored, deferred, div, img, prelude::*, px, AnyElement, Context, FontWeight, ImageSource, ObjectFit, Pixels, Point, SharedString, Window};
use nook_core::space::Space;
use nook_media::sources::{Choice, Target};

use crate::app::NookApp;
use crate::theme::theme;
use crate::widgets::icon;

/// How often the pictures in the menu are taken again while it is open.
const REFRESH: Duration = Duration::from_millis(1500);

/// The menu shows windows, not screens. As it was last left, for the next time it opens.
static WINDOWS: AtomicBool = AtomicBool::new(false);

pub struct ShareMenu {
    space: Arc<Space>,
    /// Where the menu opens: by the button that opened it.
    at: Point<Pixels>,
    /// Opens upward, for a button low in the window.
    up: bool,
    /// None until the first look is done.
    choices: Option<Vec<Choice>>,
    /// Which menu this is, so an old menu's looks stop when it closes.
    generation: u64,
}

fn key(target: &Target) -> String {
    match target {
        Target::Screen(h) => format!("share-screen-{h}"),
        Target::Window(h) => format!("share-window-{h}"),
    }
}

impl NookApp {
    /// Stops your share, or opens the menu to start one by where the mouse is.
    pub fn toggle_share(&mut self, space: Arc<Space>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(voice) = nook_media::voice::voice_of(&space.room.id) else { return };
        if voice.screens.sharing() {
            voice.screens.stop_sharing();
            cx.notify();
            return;
        }
        if self.share_menu.is_some() {
            self.close_share_menu(window, cx);
            return;
        }
        let at = window.mouse_position();
        let up = at.y > window.viewport_size().height / 2.;
        self.share_generation += 1;
        let generation = self.share_generation;
        self.share_menu = Some(ShareMenu { space, at, up, choices: None, generation });
        // Look now, and again now and then, so each picture stays live while the menu is open.
        cx.spawn(async move |this, cx| loop {
            let found = cx.background_executor().spawn(async { nook_media::sources::list() }).await;
            let open = this
                .update(cx, |this, cx| match this.share_menu.as_mut() {
                    Some(menu) if menu.generation == generation => {
                        menu.choices = Some(found);
                        cx.notify();
                        true
                    }
                    _ => false,
                })
                .unwrap_or(false);
            if !open {
                break;
            }
            cx.background_executor().timer(REFRESH).await;
        })
        .detach();
        cx.notify();
    }

    pub fn close_share_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.share_menu = None;
        self.share_thumbs.keep_only(&[], window);
        cx.notify();
    }

    fn share_this(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.share_menu.take() else { return };
        self.share_thumbs.keep_only(&[], window);
        let Some(voice) = nook_media::voice::voice_of(&menu.space.room.id) else { return };
        let channel = nook_core::space::VoiceLink::channel(&*voice);
        voice.keep_limits();
        let screens = voice.screens.clone();
        let starting = cx.background_executor().spawn(async move { screens.share_target(channel, Some(target)) });
        cx.spawn(async move |this, cx| {
            let result = starting.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(err) = result {
                    this.say(err, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn render_share_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.share_menu.as_ref()?;
        let t = theme(cx);
        let (at, up) = (menu.at, menu.up);
        let choices = menu.choices.clone();
        if let Some(choices) = &choices {
            let ids: Vec<String> = choices.iter().map(|c| key(&c.target)).collect();
            self.share_thumbs.keep_only(&ids, window);
        }

        let card = |this: &mut NookApp, choice: &Choice, wide: bool, window: &mut Window, cx: &mut Context<NookApp>| -> AnyElement {
            let id = key(&choice.target);
            let picture = this.share_thumbs.image(&id, choice.thumb.clone(), window);
            let target = choice.target;
            let (w, h) = if wide { (246., 138.) } else { (160., 90.) };
            let shown: AnyElement = match picture {
                Some(image) => img(ImageSource::Render(image)).absolute().top_0().left_0().size_full().object_fit(ObjectFit::Contain).into_any_element(),
                None => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(if wide { "monitor" } else { "window" }, 22., gpui::white().opacity(0.45)))
                    .into_any_element(),
            };
            div()
                .id(SharedString::from(id))
                .w(px(w + 12.))
                .p(px(6.))
                .rounded(px(12.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(t.text_primary.opacity(0.06)))
                .child(
                    div()
                        .relative()
                        .w(px(w))
                        .h(px(h))
                        .rounded(px(8.))
                        .overflow_hidden()
                        .bg(gpui::black())
                        .border_1()
                        .border_color(t.border)
                        .child(shown),
                )
                .child(
                    div()
                        .px(px(2.))
                        .flex()
                        .flex_col()
                        .child(div().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_primary).child(choice.name.clone()))
                        .child(div().truncate().text_size(px(11.)).text_color(t.text_muted).child(choice.detail.clone())),
                )
                .on_click(cx.listener(move |this, _, window, cx| this.share_this(target, window, cx)))
                .into_any_element()
        };

        let windows_shown = WINDOWS.load(Ordering::Relaxed);
        let counted = |windows: bool| choices.as_ref().map(|all| all.iter().filter(|c| matches!(c.target, Target::Window(_)) == windows).count());
        let mut toggle = div().flex_none().mx(px(16.)).mb(px(10.)).p(px(3.)).flex().gap(px(3.)).rounded(px(11.)).bg(t.surface_2);
        for (id, words, glyph, windows) in [("share-screens", "Screens", "monitor", false), ("share-windows", "Windows", "window", true)] {
            let on = windows == windows_shown;
            toggle = toggle.child(
                div()
                    .id(id)
                    .flex_1()
                    .h(px(34.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(7.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(on, |d| d.bg(t.surface_1).text_color(t.text_primary).shadow_sm())
                    .when(!on, |d| d.text_color(t.text_secondary).hover(|s| s.text_color(t.text_primary)))
                    .child(icon(glyph, 15., if on { t.accent_text } else { t.text_secondary }))
                    .child(words)
                    .children(counted(windows).map(|n| div().text_size(px(12.)).text_color(t.text_muted).child(n.to_string())))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        WINDOWS.store(windows, Ordering::Relaxed);
                        cx.notify();
                    })),
            );
        }

        let mut body = div().flex().flex_col().gap(px(4.));
        match &choices {
            None => body = body.child(div().h(px(160.)).flex().items_center().justify_center().text_color(t.text_muted).text_size(px(13.)).child("Looking for screens and windows…")),
            Some(all) => {
                let shown: Vec<&Choice> = all.iter().filter(|c| matches!(c.target, Target::Window(_)) == windows_shown).collect();
                if shown.is_empty() {
                    let words = if windows_shown { "No windows are open to share." } else { "No screens were found." };
                    body = body.child(div().h(px(160.)).flex().items_center().justify_center().text_color(t.text_muted).text_size(px(13.)).child(words));
                }
                // Two screens side by side are big; more go small, so they fit one row.
                let wide = !windows_shown && shown.len() <= 2;
                let mut row = div().flex().flex_wrap();
                for c in shown {
                    row = row.child(card(self, c, wide, window, cx));
                }
                body = body.child(row);
            }
        }

        let most_h = window.viewport_size().height - px(80.);
        let panel = div()
            .id("share-menu")
            .occlude()
            .w(px(540.))
            // One height for both, so the toggle stays under the mouse.
            .h(most_h.min(px(440.)))
            .flex()
            .flex_col()
            .rounded(px(16.))
            .bg(t.surface_1)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_share_menu(window, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(16.))
                    .pt(px(14.))
                    .pb(px(8.))
                    .child(icon("monitor", 16., t.accent_text))
                    .child(div().flex_1().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_primary).child("Share your screen"))
                    .child(
                        div()
                            .id("share-menu-close")
                            .size(px(28.))
                            .rounded(px(8.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(t.text_primary.opacity(0.06)))
                            .child(icon("close", 14., t.text_secondary))
                            .on_click(cx.listener(|this, _, window, cx| this.close_share_menu(window, cx))),
                    ),
            )
            .child(toggle)
            .child(div().id(if windows_shown { "share-menu-windows" } else { "share-menu-screens" }).flex_1().min_h_0().overflow_y_scroll().px(px(10.)).pb(px(12.)).child(body));

        Some(
            deferred(
                anchored()
                    .position(at)
                    .anchor(if up { gpui::Anchor::BottomLeft } else { gpui::Anchor::TopLeft })
                    .snap_to_window_with_margin(px(12.))
                    .child(panel),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }
}
