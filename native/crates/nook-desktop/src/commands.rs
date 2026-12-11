//! Lines that start with a slash, as the other apps read them, and making a poll.

use std::sync::Arc;

use gpui::{Context, Window};
use nook_core::space::Space;

use crate::app::{Dialog, NookApp};

/// "Tea or coffee? tea, coffee, neither": the question up to its question mark, then the answers.
pub fn split_poll(line: &str) -> (String, Vec<String>) {
    match line.find('?') {
        Some(mark) => (line[..=mark].trim().to_string(), answers(&line[mark + 1..])),
        None => (line.trim().to_string(), vec![]),
    }
}

pub fn answers(raw: &str) -> Vec<String> {
    raw.split(',').map(|o| o.trim().to_string()).filter(|o| !o.is_empty()).collect()
}

impl NookApp {
    /// A line that starts with a slash. True when it was a command and is done with.
    pub fn run_command(&mut self, line: &str, space: &Arc<Space>, channel: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(body) = line.strip_prefix('/') else { return false };
        let (word, arg) = match body.split_once(' ') {
            Some((w, a)) => (w.to_lowercase(), a.trim().to_string()),
            None => (body.to_lowercase(), String::new()),
        };
        let direct = channel.starts_with('@');
        match word.as_str() {
            "poll" if !direct => {
                let (question, options) = split_poll(&arg);
                if !question.is_empty() && options.len() >= 2 {
                    space.write(|c| c.ask_poll(&question, &options, channel));
                } else {
                    self.open_poll(&question, window, cx);
                }
            }
            "shrug" => {
                // Escaped so the markdown keeps the arm and the underscores.
                let text = format!("{arg} \u{af}\\\\\\_(\u{30c4})\\_/\u{af}").trim().to_string();
                self.say_line(space, channel, &text, cx);
            }
            "nick" => {
                let name: String = arg.chars().take(32).collect();
                if name.is_empty() {
                    self.say("Say what to call you: /nick your name", cx);
                } else {
                    nook_core::me::save_display_name(&name);
                    for space in nook_core::registry::all() {
                        space.announce_profile();
                    }
                }
            }
            "gif" => {
                self.toggle_gifs(window, cx);
                if !arg.is_empty() {
                    self.gif_search.update(cx, |f, cx| f.set_text(arg.clone(), cx));
                    self.find_gifs(cx);
                }
            }
            "sound" => {
                if arg.is_empty() {
                    self.open_side(crate::side::Side::Board, window, cx);
                } else {
                    let sounds = space.chat.lock().log.board_sounds();
                    match sounds.iter().find(|s| s.label.eq_ignore_ascii_case(&arg)) {
                        Some(s) => {
                            let id = s.id.clone();
                            self.play_sound(&id, cx);
                        }
                        None => {
                            let names: Vec<String> = sounds.iter().map(|s| s.label.clone()).collect();
                            self.say(format!("No sound called {arg}. There is: {}", names.join(", ")), cx);
                        }
                    }
                }
            }
            _ => return false,
        }
        self.composer.update(cx, |c, cx| c.clear(cx));
        cx.notify();
        true
    }

    fn say_line(&mut self, space: &Arc<Space>, channel: &str, text: &str, cx: &mut Context<Self>) {
        if let Some(to) = channel.strip_prefix('@') {
            if space.write(|c| c.say_direct(to, text, &[])).is_none() {
                self.say("They can't get direct messages here yet.", cx);
            }
        } else if {
            let chat = space.chat.lock();
            chat.log.may_talk(&chat.me, channel)
        } {
            space.write(|c| c.say(text, channel, None, false, false, &[]));
        } else {
            self.say("You can't write in this channel.", cx);
        }
    }

    /// The poll dialog, with the question already there when one was typed.
    pub fn open_poll(&mut self, question: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_dialog(Dialog::Poll, window, cx);
        if !question.is_empty() {
            self.field_a.update(cx, |f, cx| f.set_text(question.to_string(), cx));
        }
    }

    pub fn submit_poll(&mut self, question: &str, raw: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(space) = self.space() else { return };
        let channel = self.channel_in(&space);
        let options = answers(raw);
        if question.trim().is_empty() {
            self.error = Some("What is the question?".into());
            return cx.notify();
        }
        if options.len() < 2 {
            self.error = Some("A poll needs at least two answers, separated by commas.".into());
            return cx.notify();
        }
        let may = {
            let chat = space.chat.lock();
            chat.log.may_talk(&chat.me, &channel)
        };
        if !may || channel.starts_with('@') {
            self.error = Some("You can't ask a poll here.".into());
            return cx.notify();
        }
        space.write(|c| c.ask_poll(question.trim(), &options, &channel));
        self.close_dialog(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_poll_on_one_line() {
        let (q, o) = split_poll("Tea or coffee? tea, coffee , neither,");
        assert_eq!(q, "Tea or coffee?");
        assert_eq!(o, vec!["tea", "coffee", "neither"]);
        let (q, o) = split_poll("Lunch");
        assert_eq!(q, "Lunch");
        assert!(o.is_empty());
    }
}
