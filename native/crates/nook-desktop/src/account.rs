//! Your account: deleting it for good, and Claude in your spaces.

use std::time::Duration;

use gpui::{div, prelude::*, px, AnyElement, ClipboardItem, Context, Window};
use nook_core::{book, import::NO_ADOPT_KEY, me, registry, store::store};

use crate::app::{Dialog, NookApp};
use crate::settings::note;
use crate::theme::theme;
use crate::widgets::{button, Kind};

/// The name a deleted account leaves in every space, beside what it said there.
pub const DELETED_NAME: &str = "Deleted user";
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
    // The sealed copies a recovery key opens go too.
    let vaults: Vec<_> = nook_core::vault::records().into_iter().map(|record| tokio::spawn(async move { nook_core::vault::drop_vault(&record).await })).collect();
    let deadline = tokio::time::Instant::now() + SERVER_WAIT;
    let mut emptied = 0;
    for task in tasks {
        if let Ok(Ok(Ok(()))) = tokio::time::timeout_at(deadline, task).await {
            emptied += 1;
        }
    }
    for task in vaults {
        let _ = tokio::time::timeout_at(deadline, task).await;
    }
    if !servers.is_empty() && emptied == 0 {
        return Err("No server could be reached. Check your connection and try again.".into());
    }
    Ok(())
}

/// This computer forgets you, and the app starts again at the welcome. It does not take the
/// account back from the Electron app by itself.
pub fn forget_here(cx: &mut gpui::App) {
    book::let_go();
    registry::stop_all();
    let theme = store().get(crate::theme::MODE_KEY);
    store().clear_except(&[]);
    store().set(NO_ADOPT_KEY, "1");
    if let Some(theme) = theme {
        store().set(crate::theme::MODE_KEY, &theme);
    }
    crate::update::start_again(cx);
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
                forget_here(cx);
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

    /// How to put an AI app in your spaces, by way of Nook's MCP server.
    pub fn settings_mcp(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let owner = me::identity().pubkey.clone();
        let server = book::default_server();
        let code = |id: &'static str, text: String, cx: &mut Context<Self>| {
            let copied = text.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().p(px(12.)).rounded(px(10.)).bg(t.surface_2).font_family(crate::theme::mono()).text_size(px(12.5)).line_height(px(18.)).text_color(t.text_secondary).child(text))
                .child(div().flex().child(button(id, "Copy", Kind::Secondary, cx).on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                    this.say("Copied.", cx);
                }))))
        };
        let get = code("copy-get", mcp_update_command(&owner), cx);
        let claude = code("copy-add", mcp_add_command(&server), cx);
        let other = code("copy-json", mcp_json(&server), cx);
        let ask = code("copy-ask", "Join my Nook space: <paste the invite link>".into(), cx);
        let place = if cfg!(windows) {
            "You need Node.js on your computer. Paste this in Git Bash. Paste it again later to get the newest version."
        } else {
            "You need Node.js on your computer. Paste this in a terminal. Paste it again later to get the newest version."
        };
        div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(note("Nook has an MCP server. It lets an AI app that speaks MCP, such as Claude, read your channels, send messages, reply and react. The AI joins as its own member, with a robot beside its name, and only in the spaces you invite it to.", cx))
            .child(self.section("1. Get the server", cx).child(note(place, cx)).child(get))
            .child(
                self.section("2. Add it to your AI app", cx)
                    .child(note("For Claude Code, paste this in the same place:", cx))
                    .child(claude)
                    .child(note("For any other app, put this in its MCP settings:", cx))
                    .child(other),
            )
            .child(self.section("3. Invite it to a space", cx).child(note("Open a space, choose Invite people, and copy the link. Then tell your AI:", cx)).child(ask))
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

/// Adds the server to Claude Code, once it is on this computer.
pub fn mcp_add_command(server: &str) -> String {
    let env = if server.is_empty() { String::new() } else { format!(" --env NOOK_SERVER={server}") };
    format!("claude mcp add nook --scope user{env} -- node ~/.nook-mcp/nook-mcp.mjs")
}

/// The same for any other app, as they all write it. No shell reads this, so the path is whole.
pub fn mcp_json(server: &str) -> String {
    let file = dirs::home_dir().unwrap_or_default().join(".nook-mcp").join("nook-mcp.mjs");
    let mut nook = serde_json::json!({ "command": "node", "args": [file.to_string_lossy().replace('\\', "/")] });
    if !server.is_empty() {
        nook["env"] = serde_json::json!({ "NOOK_SERVER": server });
    }
    serde_json::to_string_pretty(&serde_json::json!({ "mcpServers": { "nook": nook } })).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commands_are_the_web_apps_own_in_two_steps() {
        assert_eq!(
            format!("{} && {}", mcp_update_command("abc123"), mcp_add_command("https://chat.example.com")),
            "mkdir -p ~/.nook-mcp && curl -fsSL https://nookchat.app/nook-mcp.mjs -o ~/.nook-mcp/nook-mcp.mjs && printf '%s' abc123 > ~/.nook-mcp/owner && claude mcp add nook --scope user --env NOOK_SERVER=https://chat.example.com -- node ~/.nook-mcp/nook-mcp.mjs"
        );
        assert!(!mcp_add_command("").contains("--env"));
    }

    #[test]
    fn the_settings_for_other_apps_are_json() {
        let v: serde_json::Value = serde_json::from_str(&mcp_json("https://chat.example.com")).unwrap();
        let nook = &v["mcpServers"]["nook"];
        assert_eq!(nook["command"], "node");
        assert!(nook["args"][0].as_str().unwrap().ends_with("/.nook-mcp/nook-mcp.mjs"));
        assert_eq!(nook["env"]["NOOK_SERVER"], "https://chat.example.com");
        assert!(!mcp_json("").contains("env"));
    }
}
