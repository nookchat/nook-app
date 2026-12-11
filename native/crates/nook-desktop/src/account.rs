//! Your account: deleting it for good, and Claude in your spaces.

use std::time::Duration;

use gpui::{div, prelude::*, px, AnyElement, ClipboardItem, Context, FontWeight, Window};
use nook_core::{book, me, registry, store::store};

use crate::app::{Dialog, NookApp};
use crate::settings::note;
use crate::theme::theme;
use crate::widgets::{button, Kind};

/// The name a deleted account leaves in every space, beside what it said there.
pub const DELETED_NAME: &str = "Deleted user";
/// Kept through a delete: a fresh start must not take the deleted account back from the Electron app.
pub const NO_ADOPT_KEY: &str = "nook.no-adopt.v1";
/// How long the servers have to answer.
const SERVER_WAIT: Duration = Duration::from_secs(8);
/// How long the new name has to reach each space before the connections go.
const ANNOUNCE_WAIT: Duration = Duration::from_millis(1500);

/// Empties your record on every server you know: it held your list of spaces and your settings.
/// Your other devices see the empty record and log out. Fails when no server took it.
async fn erase_everywhere() -> Result<(), String> {
    let servers = book::known_servers();
    let tasks: Vec<_> = servers.iter().map(|server| {
        let book = book::book_for(server);
        tokio::spawn(async move { book.erase().await })
    }).collect();
    let deadline = tokio::time::Instant::now() + SERVER_WAIT;
    let mut emptied = 0;
    for task in tasks {
        if let Ok(Ok(Ok(()))) = tokio::time::timeout_at(deadline, task).await {
            emptied += 1;
        }
    }
    if !servers.is_empty() && emptied == 0 {
        return Err("No server could be reached. Check your connection and try again.".into());
    }
    Ok(())
}

impl NookApp {
    pub fn delete_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.deleting_account {
            return;
        }
        self.deleting_account = true;
        self.error = None;
        cx.notify();
        let erased = cx.background_executor().spawn(async { nook_core::rt::wait(erase_everywhere()) });
        cx.spawn_in(window, async move |this, cx| {
            let erased = erased.await;
            if let Err(why) = erased {
                let _ = this.update(cx, |this, cx| {
                    this.deleting_account = false;
                    this.error = Some(why);
                    cx.notify();
                });
                return;
            }
            // Each space then shows Deleted user, with no picture or cover, in place of you.
            me::save_display_name(DELETED_NAME);
            store().remove("nook.avatar.v1");
            store().remove("nook.cover.v1");
            for space in registry::all() {
                space.announce_deleted(DELETED_NAME);
            }
            cx.background_executor().timer(ANNOUNCE_WAIT).await;
            // Last, this computer forgets you, as a log out does, and starts again at the welcome.
            let _ = this.update(cx, |_, cx| {
                registry::stop_all();
                let theme = store().get(crate::theme::MODE_KEY);
                store().clear_except(&[]);
                store().set(NO_ADOPT_KEY, "1");
                if let Some(theme) = theme {
                    store().set(crate::theme::MODE_KEY, &theme);
                }
                crate::update::start_again(cx);
            });
        })
        .detach();
    }

    /// The end of the Profile page: deleting your account.
    pub fn settings_delete_account(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.section("Delete account", cx)
            .child(note("Delete your account from Nook for good, on every device and server.", cx))
            .child(div().flex().child(
                button("delete-account", if self.deleting_account { "Deleting…" } else { "Delete account" }, Kind::Danger, cx).on_click(cx.listener(|this, _, window, cx| this.open_dialog(Dialog::DeleteAccount, window, cx))),
            ))
            .into_any_element()
    }

    /// How to put Claude in your spaces, as the web app says it.
    pub fn settings_claude(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let owner = me::identity().pubkey.clone();
        let server = book::default_server();
        let update = mcp_update_command(&owner);
        let add = mcp_command(&server, &owner);
        let code = |id: &'static str, text: String, cx: &mut Context<Self>| {
            let copied = text.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().p(px(12.)).rounded(px(10.)).bg(t.surface_2).font_family("Consolas").text_size(px(12.5)).line_height(px(18.)).text_color(t.text_secondary).child(text))
                .child(div().flex().child(button(id, "Copy", Kind::Secondary, cx).on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                    this.say("Copied.", cx);
                }))))
        };
        let step = |n: u8, title: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .mt(px(8.))
                .child(div().size(px(24.)).flex_none().rounded(px(12.)).bg(t.accent).text_color(t.on_accent).text_size(px(13.)).font_weight(FontWeight::BOLD).flex().items_center().justify_center().child(n.to_string()))
                .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(title))
        };
        let first = code("copy-add", add, cx);
        let second = code("copy-ask", "Join my Nook space: <paste the invite link>".into(), cx);
        let again = code("copy-update", update, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(
                self.section("Claude in your spaces", cx)
                    .child(note("Claude can read your channels, send messages, reply and react. It joins as its own member, named Claude, with a robot beside its name, so everybody sees what it wrote. It only goes in the spaces you invite it to.", cx))
                    .child(step(1, "Add Nook to Claude"))
                    .child(note("You need Claude Code and Node.js on your computer. Paste this in a terminal:", cx))
                    .child(first)
                    .child(step(2, "Invite Claude to a space"))
                    .child(note("Open a space, choose Invite, and copy the link. Then tell Claude:", cx))
                    .child(second)
                    .child(step(3, "Ask it anything"))
                    .child(note("For example: \"Catch me up on #general\", \"Tell the crew I am 10 minutes late\", or \"React to Leo's last message with 🔥\".", cx)),
            )
            .child(
                self.section("Added Claude before?", cx)
                    .child(note("Paste this in a terminal to get the newest version. Then start a new Claude Code session. Claude shows as your AI agent, and you can change its picture from its profile.", cx))
                    .child(again),
            )
            .child(
                self.section("Good to know", cx)
                    .child(note("Claude keeps its own key in ~/.nook-mcp on your computer. Delete that folder to make it a new member.", cx))
                    .child(note("Kick Claude from a space, as you would anybody, to take it out.", cx))
                    .child(note("Its picture is yours to choose: open its profile and choose Change picture.", cx))
                    .child(note("It cannot join voice.", cx)),
            )
            .into_any_element()
    }
}

/// Where the site keeps the MCP server: one file, built with the site.
pub fn mcp_file_url() -> String {
    format!("{}nook-mcp.mjs", nook_core::room::HOME)
}

/// Gets the newest MCP server, and writes your key as its owner: Claude then shows in Nook as your
/// AI agent.
pub fn mcp_update_command(owner: &str) -> String {
    format!("mkdir -p ~/.nook-mcp && curl -fsSL {} -o ~/.nook-mcp/nook-mcp.mjs && printf '%s' {owner} > ~/.nook-mcp/owner", mcp_file_url())
}

/// The one command that puts the MCP server on this computer and adds it to Claude Code.
pub fn mcp_command(server: &str, owner: &str) -> String {
    let env = if server.is_empty() { String::new() } else { format!(" --env NOOK_SERVER={server}") };
    format!("{} && claude mcp add nook --scope user{env} -- node ~/.nook-mcp/nook-mcp.mjs", mcp_update_command(owner))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commands_read_as_the_web_app_writes_them() {
        assert_eq!(
            mcp_command("https://chat.example.com", "abc123"),
            "mkdir -p ~/.nook-mcp && curl -fsSL https://nookchat.app/nook-mcp.mjs -o ~/.nook-mcp/nook-mcp.mjs && printf '%s' abc123 > ~/.nook-mcp/owner && claude mcp add nook --scope user --env NOOK_SERVER=https://chat.example.com -- node ~/.nook-mcp/nook-mcp.mjs"
        );
        assert!(!mcp_command("", "k").contains("--env"));
    }
}
