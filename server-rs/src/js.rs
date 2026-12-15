//! The parts of JavaScript the wire format leans on.
//!
//! An event's id is the SHA-256 of `JSON.stringify` of its fields, and every client must get the
//! same bytes for it. So this writes JSON the way a browser does: its number format, its string
//! escapes, and its order of object keys (index-like keys first, in numeric order). The string
//! helpers measure in UTF-16 units, as `String.prototype.slice` does, since limits in the log are
//! counted that way.

use serde_json::{Map, Value};

/// `JSON.parse(bytes.toString('utf8'))`, or nothing when it is not JSON. Bytes that are not UTF-8
/// become U+FFFD, and so does half of a surrogate pair, which Rust's strings cannot hold.
pub fn parse(bytes: &[u8]) -> Option<Value> {
    let text = String::from_utf8_lossy(bytes);
    match serde_json::from_str(&text) {
        Ok(value) => Some(value),
        Err(_) if text.contains("\\u") => serde_json::from_str(&mend_halves(&text)).ok(),
        Err(_) => None,
    }
}

/// Writes `\ufffd` for every escape that is one half of a surrogate pair on its own.
fn mend_halves(text: &str) -> String {
    let bytes = text.as_bytes();
    let unit = |at: usize| -> Option<u16> {
        (bytes.get(at) == Some(&b'\\') && bytes.get(at + 1) == Some(&b'u'))
            .then(|| bytes.get(at + 2..at + 6))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u16::from_str_radix(h, 16).ok())
    };
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != b'\\' {
            at += 1;
            continue;
        }
        match unit(at) {
            Some(0xd800..=0xdbff) if matches!(unit(at + 6), Some(0xdc00..=0xdfff)) => at += 12,
            Some(0xd800..=0xdfff) => {
                out.push_str(&text[from..at]);
                out.push_str("\\ufffd");
                at += 6;
                from = at;
            }
            Some(_) => at += 6,
            None => at += 2,
        }
    }
    out.push_str(&text[from.min(text.len())..]);
    out
}

/// `JSON.stringify(value)` for a value that came from `JSON.parse`.
pub fn stringify(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value);
    out
}

pub fn stringify_map(map: &Map<String, Value>) -> String {
    let mut out = String::new();
    write_object(&mut out, map);
    out
}

fn write_value(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(n) => out.push_str(&number_text(n.as_f64().unwrap_or(f64::NAN), true)),
        Value::String(s) => write_string(out, s),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value(out, item);
            }
            out.push(']');
        }
        Value::Object(map) => write_object(out, map),
    }
}

/// An array index, as JavaScript sees a property key: such keys come first, in numeric order.
fn index_key(key: &str) -> Option<u32> {
    if key.is_empty() || key.len() > 10 || (key.len() > 1 && key.starts_with('0')) {
        return None;
    }
    if !key.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u64 = key.parse().ok()?;
    if n < u32::MAX as u64 {
        Some(n as u32)
    } else {
        None
    }
}

fn write_object(out: &mut String, map: &Map<String, Value>) {
    out.push('{');
    let mut first = true;
    let mut entry = |out: &mut String, key: &str, value: &Value| {
        if !first {
            out.push(',');
        }
        first = false;
        write_string(out, key);
        out.push(':');
        write_value(out, value);
    };
    let mut indexed: Vec<(u32, &String, &Value)> = Vec::new();
    for (key, value) in map {
        if let Some(n) = index_key(key) {
            indexed.push((n, key, value));
        }
    }
    if indexed.is_empty() {
        for (key, value) in map {
            entry(out, key, value);
        }
    } else {
        indexed.sort_by_key(|(n, _, _)| *n);
        for (_, key, value) in &indexed {
            entry(out, key, value);
        }
        for (key, value) in map {
            if index_key(key).is_none() {
                entry(out, key, value);
            }
        }
    }
    out.push('}');
}

fn write_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// A number as JavaScript writes it. In JSON, one that is not finite is `null`.
pub fn number_text(n: f64, json: bool) -> String {
    if !n.is_finite() {
        return if json {
            "null".into()
        } else if n.is_nan() {
            "NaN".into()
        } else if n > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        };
    }
    if n == 0.0 {
        return "0".into();
    }
    let mut buffer = ryu_js::Buffer::new();
    buffer.format(n).to_string()
}

/// `String(value ?? '')`.
pub fn string_of(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(v) => to_js_string(v),
    }
}

/// `String(value)`.
pub fn to_js_string(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => number_text(n.as_f64().unwrap_or(f64::NAN), false),
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|v| match v {
                Value::Null => String::new(),
                v => to_js_string(v),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

/// `Number(value)`, with a missing value as `undefined`.
pub fn number_of(value: Option<&Value>) -> f64 {
    match value {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => string_to_number(s),
        Some(Value::Array(items)) => match items.len() {
            0 => 0.0,
            1 => match &items[0] {
                Value::Null => 0.0,
                Value::Array(_) | Value::Object(_) => string_to_number(&to_js_string(&items[0])),
                v => number_of(Some(v)),
            },
            _ => f64::NAN,
        },
        Some(Value::Object(_)) => f64::NAN,
    }
}

fn string_to_number(s: &str) -> f64 {
    let t = s.trim();
    if t.is_empty() {
        return 0.0;
    }
    let lower = t.to_ascii_lowercase();
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            return u64::from_str_radix(rest, radix).map(|n| n as f64).unwrap_or(f64::NAN);
        }
    }
    match t {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    // Rust takes "inf" and "nan", which JavaScript does not.
    if !t.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-')) {
        return f64::NAN;
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

/// `(value) || 0` after `Number()`: a number that is not one counts as nothing.
pub fn number_or_zero(value: Option<&Value>) -> f64 {
    let n = number_of(value);
    if n.is_nan() {
        0.0
    } else {
        n
    }
}

/// The length in UTF-16 units, as `string.length`.
pub fn len16(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// `s.slice(0, most)`, counted in UTF-16 units. A pair cut in two loses both halves.
pub fn take16(s: &str, most: usize) -> &str {
    let mut units = 0;
    for (at, c) in s.char_indices() {
        units += c.len_utf16();
        if units > most {
            return &s[..at];
        }
    }
    s
}

/// `s.slice(from, to)`, counted in UTF-16 units.
pub fn slice16(s: &str, from: usize, to: usize) -> &str {
    let mut units = 0;
    let mut start = s.len();
    let mut end = s.len();
    let mut found_start = false;
    for (at, c) in s.char_indices() {
        if !found_start && units >= from {
            start = at;
            found_start = true;
        }
        if units >= to {
            end = at;
            break;
        }
        units += c.len_utf16();
    }
    if !found_start {
        return "";
    }
    if end < start {
        return "";
    }
    &s[start..end]
}

/// What `\s` matches in a JavaScript regular expression.
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\u{09}'..='\u{0d}'
            | ' '
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

/// `s.trim()`.
pub fn trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// `s.replace(/\s+/g, ' ')`.
pub fn squash_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_space = false;
    for c in s.chars() {
        if is_js_space(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

/// `s.slice(0, most).trim()`.
pub fn take_trim(s: &str, most: usize) -> String {
    trim(take16(s, most)).to_string()
}

/// `s.trim().slice(0, most)`.
pub fn trim_take(s: &str, most: usize) -> String {
    take16(trim(s), most).to_string()
}

/// `s.replace(/\s+/g, ' ').trim().slice(0, most)`.
pub fn tidy(s: &str, most: usize) -> String {
    let squashed = squash_spaces(s);
    take16(trim(&squashed), most).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_as_javascript_writes_them() {
        assert_eq!(stringify(&json!(1700000000000i64)), "1700000000000");
        assert_eq!(stringify(&json!(0.1)), "0.1");
        assert_eq!(stringify(&json!(1e21)), "1e+21");
        assert_eq!(stringify(&json!(0.000001)), "0.000001");
        assert_eq!(stringify(&json!(1e-7)), "1e-7");
        assert_eq!(stringify(&json!(-0.0)), "0");
        assert_eq!(stringify(&json!(1.5)), "1.5");
        let big: Value = serde_json::from_str("12345678901234567890").unwrap();
        assert_eq!(stringify(&big), "12345678901234567000");
    }

    #[test]
    fn index_keys_come_first() {
        let v: Value = serde_json::from_str(r#"{"b":1,"10":2,"2":3,"a":4,"01":5}"#).unwrap();
        assert_eq!(stringify(&v), r#"{"2":3,"10":2,"b":1,"a":4,"01":5}"#);
    }

    #[test]
    fn strings_escape_as_json() {
        assert_eq!(stringify(&json!("a\"b\\c\n\u{1}\u{7f}é/")), "\"a\\\"b\\\\c\\n\\u0001\u{7f}é/\"");
    }

    #[test]
    fn utf16_slices() {
        assert_eq!(take16("a😀b", 1), "a");
        assert_eq!(take16("a😀b", 2), "a");
        assert_eq!(take16("a😀b", 3), "a😀");
        assert_eq!(len16("a😀b"), 4);
        assert_eq!(slice16("hello", 1, 3), "el");
    }
}
