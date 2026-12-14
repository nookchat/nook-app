//! Chat text to styled runs, as the web client's formatText reads it: headings, code fences,
//! quotes and lists by line; bold, italic, strikes, code, spoilers, links and mentions within one.
//! Nothing a person types becomes anything but text.

use std::ops::Range;

use nook_core::log::Authority;
use nook_core::words::{find_mentions, EVERYONE};
use once_cell::sync::Lazy;
use regex::Regex;

#[derive(Debug, Clone, PartialEq)]
pub enum Mark {
    Bold,
    Italic,
    Strike,
    Code,
    /// The spoiler's place in the message, counted in reading order.
    Spoiler(usize),
    Link(String),
    Mention {
        key: String,
        mine: bool,
        /// The colour of their level, or nothing.
        colour: String,
    },
}

/// Text with marks over byte ranges of it. Marks may overlap: bold inside a link.
#[derive(Debug, Clone, Default)]
pub struct Rich {
    pub text: String,
    pub marks: Vec<(Range<usize>, Mark)>,
}

#[derive(Debug, Clone)]
pub enum Block {
    Para(Rich),
    Heading(u8, Rich),
    Code { language: String, text: String },
    Quote(Vec<Rich>),
    List { ordered: bool, items: Vec<Rich> },
}

static URL_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r#"\bhttps?://[^\s<>"']+"#).unwrap());
static NAMED_LINK_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r#"\[([^\]\n]+)\]\((https?://[^\s)<>"']+)\)"#).unwrap());
static HEADING_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(#{1,3})\s+(.+?)\s*#*\s*$").unwrap());
static QUOTE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^>\s?").unwrap());
static BULLET_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*[-*+]\s+").unwrap());
static NUMBER_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*\d+[.)]\s+").unwrap());
static LINE_MARK_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*(#{1,6}\s+|>\s?|[-*+]\s+|\d{1,9}[.)]\s+)").unwrap());
static SPOILER_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\|\|[\s\S]+?\|\|").unwrap());

const ESCAPABLE: &str = "*_~`|\\";

pub struct Reader<'a> {
    pub names: &'a [(String, String)],
    pub me: &'a str,
    /// Who is on which level, for the colours of names mentioned.
    pub auth: Option<&'a Authority>,
}

impl Reader<'_> {
    pub fn blocks(&self, text: &str) -> Vec<Block> {
        let lines: Vec<&str> = text.split('\n').collect();
        let mut out = Vec::new();
        let mut spoiler = 0usize;
        let mut para: Option<Rich> = None;
        let mut i = 0;
        let flush = |para: &mut Option<Rich>, out: &mut Vec<Block>| {
            if let Some(p) = para.take() {
                out.push(Block::Para(p));
            }
        };
        while i < lines.len() {
            let line = lines[i];
            if let Some(c) = HEADING_RE.captures(line) {
                flush(&mut para, &mut out);
                out.push(Block::Heading(c[1].len() as u8, self.line(&c[2], &mut spoiler)));
                i += 1;
                continue;
            }
            if line.starts_with("```") {
                flush(&mut para, &mut out);
                let language: String = line[3..].trim().chars().take(20).collect();
                let mut body = Vec::new();
                i += 1;
                while i < lines.len() && !lines[i].starts_with("```") {
                    body.push(lines[i]);
                    i += 1;
                }
                i += 1;
                out.push(Block::Code { language, text: body.join("\n") });
                continue;
            }
            if QUOTE_RE.is_match(line) {
                flush(&mut para, &mut out);
                let mut rows = Vec::new();
                while i < lines.len() && QUOTE_RE.is_match(lines[i]) {
                    rows.push(self.line(&QUOTE_RE.replace(lines[i], ""), &mut spoiler));
                    i += 1;
                }
                out.push(Block::Quote(rows));
                continue;
            }
            let ordered = NUMBER_RE.is_match(line);
            if ordered || BULLET_RE.is_match(line) {
                flush(&mut para, &mut out);
                let pattern: &Regex = if ordered { &NUMBER_RE } else { &BULLET_RE };
                let mut items = Vec::new();
                while i < lines.len() && pattern.is_match(lines[i]) {
                    items.push(self.line(&pattern.replace(lines[i], ""), &mut spoiler));
                    i += 1;
                }
                out.push(Block::List { ordered, items });
                continue;
            }
            let rich = self.line(line, &mut spoiler);
            match para.as_mut() {
                Some(p) => {
                    let base = p.text.len() + 1;
                    p.text.push('\n');
                    p.text.push_str(&rich.text);
                    p.marks.extend(rich.marks.into_iter().map(|(r, m)| (r.start + base..r.end + base, m)));
                }
                None => para = Some(rich),
            }
            i += 1;
        }
        flush(&mut para, &mut out);
        out
    }

    /// One line: named links, then bare links, then the inline styles and mentions.
    pub fn line(&self, line: &str, spoiler: &mut usize) -> Rich {
        let mut out = Rich::default();
        let mut last = 0;
        for c in NAMED_LINK_RE.captures_iter(line) {
            let whole = c.get(0).unwrap();
            if whole.start() > last {
                self.links(&line[last..whole.start()], spoiler, &mut out);
            }
            let start = out.text.len();
            let label = self.line(&c[1], spoiler);
            append(&mut out, label);
            out.marks.push((start..out.text.len(), Mark::Link(c[2].to_string())));
            last = whole.end();
        }
        if last < line.len() {
            self.links(&line[last..], spoiler, &mut out);
        }
        out
    }

    fn links(&self, part: &str, spoiler: &mut usize, out: &mut Rich) {
        let mut last = 0;
        for m in URL_RE.find_iter(part) {
            if m.start() > last {
                self.inline(&part[last..m.start()], spoiler, out);
            }
            let start = out.text.len();
            out.text.push_str(m.as_str());
            out.marks.push((start..out.text.len(), Mark::Link(m.as_str().to_string())));
            last = m.end();
        }
        if last < part.len() {
            self.inline(&part[last..], spoiler, out);
        }
    }

    fn inline(&self, raw: &str, spoiler: &mut usize, out: &mut Rich) {
        let hits = if !self.names.is_empty() && raw.contains('@') { find_mentions(raw, self.names) } else { Vec::new() };
        let mut at = 0;
        for hit in hits {
            if hit.at > at {
                self.styles(&raw[at..hit.at], spoiler, out);
            }
            let start = out.text.len();
            out.text.push('@');
            out.text.push_str(&hit.label);
            let mine = hit.key == self.me || hit.key == EVERYONE;
            let colour = self.auth.map(|a| crate::mentions::colour_of(a, &hit.key).to_string()).unwrap_or_default();
            out.marks.push((start..out.text.len(), Mark::Mention { key: hit.key, mine, colour }));
            at = hit.at + hit.length;
        }
        if at < raw.len() {
            self.styles(&raw[at..], spoiler, out);
        }
    }

    fn styles(&self, chunk: &str, spoiler: &mut usize, out: &mut Rich) {
        let chars: Vec<(usize, char)> = chunk.char_indices().collect();
        let mut k = 0;
        while k < chars.len() {
            let (i, ch) = chars[k];
            let next = chars.get(k + 1).map(|c| c.1);
            if ch == '\\' && next.is_some_and(|n| ESCAPABLE.contains(n)) {
                out.text.push(next.unwrap());
                k += 2;
                continue;
            }
            if "`|~*_".contains(ch) {
                let rest = &chunk[i..];
                let before_word = k > 0 && is_word(chars[k - 1].1);
                if let Some((len, inner, mark)) = opener(rest, before_word) {
                    let start = out.text.len();
                    let mark = match mark {
                        Mark::Spoiler(_) => {
                            *spoiler += 1;
                            Mark::Spoiler(*spoiler - 1)
                        }
                        m => m,
                    };
                    if mark == Mark::Code {
                        out.text.push_str(inner);
                    } else {
                        let inside = self.line(inner, spoiler);
                        append(out, inside);
                    }
                    out.marks.push((start..out.text.len(), mark));
                    let end = i + len;
                    while k < chars.len() && chars[k].0 < end {
                        k += 1;
                    }
                    continue;
                }
            }
            out.text.push(ch);
            k += 1;
        }
    }
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// A style that opens at the start of `rest`: its whole length, what it holds, and its mark.
fn opener(rest: &str, before_word: bool) -> Option<(usize, &str, Mark)> {
    let wrapped = |open: &str, close: &str, min_inner: usize| -> Option<(usize, &str)> {
        let body = rest.strip_prefix(open)?;
        let end = body.find(close)?;
        (end >= min_inner).then(|| (open.len() + end + close.len(), &body[..end]))
    };
    if let Some((len, inner)) = wrapped("`", "`", 1).filter(|(_, s)| !s.contains('`')) {
        return Some((len, inner, Mark::Code));
    }
    if let Some((len, inner)) = wrapped("||", "||", 1) {
        return Some((len, inner, Mark::Spoiler(0)));
    }
    if let Some((len, inner)) = wrapped("~~", "~~", 1) {
        return Some((len, inner, Mark::Strike));
    }
    if rest.starts_with("**") {
        // The first ** that is not followed by another *.
        let body = &rest[2..];
        let mut from = 0;
        while let Some(at) = body[from..].find("**") {
            let at = from + at;
            if at > 0 && !body[at + 2..].starts_with('*') {
                return Some((at + 4, &body[..at], Mark::Bold));
            }
            from = at + 1;
        }
    }
    if let Some(body) = rest.strip_prefix('*') {
        if body.chars().next().is_some_and(|c| c != '*' && !c.is_whitespace()) {
            if let Some(end) = body[1..].find('*').map(|e| e + 1).or_else(|| body.find('*')) {
                return Some((end + 2, &body[..end], Mark::Italic));
            }
        }
    }
    if !before_word {
        for (open, mark) in [("__", Mark::Bold), ("_", Mark::Italic)] {
            let Some(body) = rest.strip_prefix(open) else { continue };
            if !body.chars().next().is_some_and(|c| c != '_' && !c.is_whitespace()) {
                continue;
            }
            let mut from = 1;
            while let Some(at) = body.get(from..).and_then(|s| s.find(open)) {
                let at = from + at;
                let after = body[at + open.len()..].chars().next();
                if !after.is_some_and(is_word) {
                    return Some((open.len() * 2 + at, &body[..at], mark));
                }
                from = at + 1;
            }
        }
    }
    None
}

fn append(out: &mut Rich, inner: Rich) {
    let base = out.text.len();
    out.text.push_str(&inner.text);
    out.marks.extend(inner.marks.into_iter().map(|(r, m)| (r.start + base..r.end + base, m)));
}

/// Blacks out spoilers, also ones over several lines, but not in code, where || is only itself.
fn hide_spoilers(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut words = String::new();
    let mut code = false;
    for (i, raw) in text.split('\n').enumerate() {
        let start = raw.trim_start();
        if start.starts_with("```") || start.starts_with("~~~") {
            if !words.is_empty() {
                out.push(SPOILER_RE.replace_all(&words, "▮▮▮▮").into_owned());
                words.clear();
            }
            code = !code;
            out.push(format!("{}{raw}", if i > 0 { "\n" } else { "" }));
            continue;
        }
        let part = if i > 0 { format!("\n{raw}") } else { raw.to_string() };
        if code {
            out.push(part);
        } else {
            words.push_str(&part);
        }
    }
    out.push(SPOILER_RE.replace_all(&words, "▮▮▮▮").into_owned());
    out.concat()
}

/// A message on one line, as it shows over a reply: marks of lines gone, spoilers blacked out.
pub fn preview(text: &str, names: &[(String, String)], auth: Option<&Authority>) -> Rich {
    let reader = Reader { names, me: "", auth };
    let mut out = Rich::default();
    let mut code = false;
    let mut left: isize = 400;
    // Before anything is cut: half a spoiler is not seen to be one.
    let text = hide_spoilers(text);
    for raw in text.split('\n').take(12) {
        if left <= 0 {
            break;
        }
        if raw.trim_start().starts_with("```") || raw.trim_start().starts_with("~~~") {
            code = !code;
            continue;
        }
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if !out.text.is_empty() {
            out.text.push(' ');
        }
        let cut: String = line.chars().take(left as usize).collect();
        if code {
            let start = out.text.len();
            out.text.push_str(&cut);
            out.marks.push((start..out.text.len(), Mark::Code));
        } else {
            let words = LINE_MARK_RE.replace(&cut, "");
            let mut n = 0;
            let mut rich = reader.line(&words, &mut n);
            rich.marks.retain(|(_, m)| !matches!(m, Mark::Link(_)));
            append(&mut out, rich);
        }
        left -= line.chars().count() as isize;
    }
    out
}

/// Whether a message is only emoji, a few of them: drawn large.
pub fn only_emoji(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || t.chars().count() > 24 {
        return false;
    }
    let mut count = 0;
    for g in unicode_segmentation::UnicodeSegmentation::graphemes(t, true) {
        if g.trim().is_empty() {
            continue;
        }
        let c = g.chars().next().unwrap();
        let emoji = (c as u32) >= 0x1F000 || ('\u{2600}'..='\u{27BF}').contains(&c) || ('\u{2B00}'..='\u{2BFF}').contains(&c) || g.contains('\u{FE0F}');
        if !emoji {
            return false;
        }
        count += 1;
    }
    count > 0 && count <= 6
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Rich {
        let names = vec![("k1".to_string(), "Ann".to_string())];
        let r = Reader { names: &names, me: "k1", auth: None };
        let mut n = 0;
        r.line(text, &mut n)
    }

    #[test]
    fn styles() {
        let r = read("a **bold** and *it* `c` ~~s~~ ||x||");
        assert_eq!(r.text, "a bold and it c s x");
        let kinds: Vec<_> = r.marks.iter().map(|(_, m)| m.clone()).collect();
        assert_eq!(kinds, vec![Mark::Bold, Mark::Italic, Mark::Code, Mark::Strike, Mark::Spoiler(0)]);
    }

    #[test]
    fn previews_keep_spoilers_hidden() {
        let shown = |text: &str| preview(text, &[], None).text;
        assert_eq!(shown("he ||dies|| at the end"), "he ▮▮▮▮ at the end");
        assert_eq!(shown("so ||he dies\nand she too|| yes"), "so ▮▮▮▮ yes");
        let long = format!("||{}||", "he dies ".repeat(80));
        assert_eq!(shown(&long), "▮▮▮▮");
        assert!(shown("```\na || b || c\n```").contains("a || b || c"));
    }

    #[test]
    fn links_and_mentions() {
        let r = read("hi @Ann see [here](https://x.y/z) or https://a.b");
        assert_eq!(r.text, "hi @Ann see here or https://a.b");
        assert!(matches!(&r.marks[0].1, Mark::Mention { mine: true, .. }));
        assert!(r.marks.iter().any(|(_, m)| *m == Mark::Link("https://x.y/z".into())));
        assert!(r.marks.iter().any(|(_, m)| *m == Mark::Link("https://a.b".into())));
    }

    #[test]
    fn underscores_in_words_stay() {
        let r = read("snake_case_name and _it_");
        assert_eq!(r.text, "snake_case_name and it");
    }

    #[test]
    fn blocks() {
        let names = vec![];
        let r = Reader { names: &names, me: "", auth: None };
        let b = r.blocks("# Title\nline one\nline two\n> q\n- a\n- b\n```rs\nfn x()\n```");
        assert!(matches!(b[0], Block::Heading(1, _)));
        assert!(matches!(&b[1], Block::Para(p) if p.text == "line one\nline two"));
        assert!(matches!(&b[2], Block::Quote(q) if q.len() == 1));
        assert!(matches!(&b[3], Block::List { ordered: false, items } if items.len() == 2));
        assert!(matches!(&b[4], Block::Code { language, text } if language == "rs" && text == "fn x()"));
    }
}
