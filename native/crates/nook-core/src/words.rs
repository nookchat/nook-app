//! Names, and the people a message is addressed to.

use std::collections::HashMap;

use crate::js;

const MAX_NAME_LENGTH: usize = 24;

pub fn clean_name(raw: &str) -> String {
    let flat: String = raw.chars().map(|c| if matches!(c, '\r' | '\n' | '\t') { ' ' } else { c }).collect();
    js::take16(js::trim(&js::squash_spaces(&flat)), MAX_NAME_LENGTH).to_string()
}

pub const EVERYONE: &str = "*";

const EVERYONE_WORDS: [&str; 3] = ["everyone", "here", "all"];

#[derive(Debug, Clone, PartialEq)]
pub struct Mention {
    /// Where the @ is, in bytes.
    pub at: usize,
    /// In bytes, with the @.
    pub length: usize,
    pub key: String,
    pub label: String,
}

/// How many bytes of `text` spell `word`, whatever the case, or None when it starts otherwise.
fn starts_with_folded(text: &str, word: &str) -> Option<usize> {
    let mut rest = text.char_indices();
    let mut end = 0;
    for want in word.chars().flat_map(char::to_lowercase) {
        // One letter of the text can fold to several; names with such letters only match exactly.
        let (at, got) = rest.next()?;
        let mut folded = got.to_lowercase();
        if folded.next() != Some(want) || folded.next().is_some() {
            return None;
        }
        end = at + got.len_utf8();
    }
    Some(end)
}

/// Names sorted longest first, so "@Sam Two" is never read as "@Sam" plus the word "Two".
pub fn known_names(names: &HashMap<String, String>) -> Vec<(String, String)> {
    let mut known: Vec<(String, String)> = names.iter().filter(|(_, name)| !name.is_empty()).map(|(k, n)| (k.clone(), n.clone())).collect();
    known.sort_by(|a, b| js::len16(&b.1).cmp(&js::len16(&a.1)).then_with(|| a.0.cmp(&b.0)));
    known
}

pub fn find_mentions(text: &str, known: &[(String, String)]) -> Vec<Mention> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(found) = text[from..].find('@') {
        let i = from + found;
        from = i + 1;
        if let Some(before) = text[..i].chars().next_back() {
            if before.is_ascii_alphanumeric() || matches!(before, '_' | '@' | '.') {
                continue;
            }
        }
        let rest = &text[i + 1..];
        let mut hit: Option<Mention> = None;
        for word in EVERYONE_WORDS {
            if let Some(len) = starts_with_folded(rest, word) {
                hit = Some(Mention { at: i, length: len + 1, key: EVERYONE.to_string(), label: word.to_string() });
                break;
            }
        }
        if hit.is_none() {
            for (key, name) in known {
                if let Some(len) = starts_with_folded(rest, name) {
                    hit = Some(Mention { at: i, length: len + 1, key: key.clone(), label: name.clone() });
                    break;
                }
            }
        }
        if let Some(hit) = hit {
            from = i + hit.length;
            out.push(hit);
        }
    }
    out
}

pub fn mentions_me(text: &str, known: &[(String, String)], me: &str) -> bool {
    text.contains('@') && find_mentions(text, known).iter().any(|m| m.key == me || m.key == EVERYONE)
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpoilerRange {
    pub at: usize,
    /// Includes both `||` pairs.
    pub length: usize,
    pub text: String,
}

/// Complete `||spoiler||` pairs in the text.
pub fn find_spoilers(text: &str) -> Vec<SpoilerRange> {
    let mut out = Vec::new();
    let mut at = text.find("||");
    while let Some(open) = at {
        let Some(close) = text[open + 2..].find("||").map(|c| c + open + 2) else { break };
        if close > open + 2 {
            out.push(SpoilerRange { at: open, length: close + 2 - open, text: text[open + 2..close].to_string() });
        }
        at = text[close + 2..].find("||").map(|c| c + close + 2);
    }
    out
}

const ADJECTIVES: [&str; 25] = [
    "Anonymous", "Beige", "Caffeinated", "Chunky", "Curious", "Dial-up", "Dusty", "Restless", "Rogue", "Sleepy", "Static", "Suspicious", "Turbo", "Unplugged", "Wireless",
    "Analogue", "Crispy", "Humble", "Nocturnal", "Spare", "Loud", "Silent", "Overclocked", "Defragmented", "Buffering",
];

const NOUNS: [&str; 25] = [
    "Modem", "Monitor", "Floppy", "Pixel", "Cursor", "Toaster", "Trackball", "Screensaver", "Mousepad", "Zip Disk", "Minesweeper", "Solitaire", "Dial Tone", "Scanline",
    "Phosphor", "Lurker", "Gremlin", "Visitor", "Tube", "Sysadmin", "Paperclip", "Hourglass", "Taskbar", "Cartridge", "Joystick",
];

pub fn silly_name() -> String {
    use rand::seq::SliceRandom;
    let mut rng = rand::thread_rng();
    format!("{} {}", ADJECTIVES.choose(&mut rng).unwrap(), NOUNS.choose(&mut rng).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentions_are_found() {
        let names: HashMap<String, String> = [("a".to_string(), "Sam".to_string()), ("b".to_string(), "Sam Two".to_string())].into();
        let known = known_names(&names);
        let found = find_mentions("hi @sam two and @Sam, not mail@sam.com, @everyone", &known);
        let keys: Vec<&str> = found.iter().map(|m| m.key.as_str()).collect();
        assert_eq!(keys, ["b", "a", "*"]);
        assert_eq!(found[0].at, 3);
        assert_eq!(found[0].length, 8);
        assert!(mentions_me("yo @here", &known, "zzz"));
    }

    #[test]
    fn spoilers_are_found() {
        let found = find_spoilers("a ||b|| c |||| ||d");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].text, "b");
    }
}
