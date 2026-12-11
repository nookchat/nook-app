//! tldraw's records, as the web app's whiteboards keep them (tldraw 5.5): read into shapes to
//! draw, and written so the web app's tldraw takes them. A record tldraw does not accept is left
//! out on the web, so what is written here has every prop its schema asks for, and no others.

use std::collections::HashMap;

use serde_json::{json, Map, Value};

pub const COLOURS: [&str; 13] = ["black", "grey", "light-violet", "violet", "blue", "light-blue", "yellow", "orange", "green", "light-green", "light-red", "red", "white"];
pub const SIZES: [&str; 4] = ["s", "m", "l", "xl"];
pub const DEFAULT_PAGE: &str = "page:page";

/// One colour of tldraw's theme: lines, light fills, sticky notes and the highlighter.
#[derive(Clone, Copy, Debug)]
pub struct Paint {
    pub solid: u32,
    pub semi: u32,
    pub note: u32,
    pub note_text: u32,
    pub highlight: u32,
}

pub fn paint(colour: &str, dark: bool) -> Paint {
    let p = |solid, semi, note, note_text, highlight| Paint { solid, semi, note, note_text, highlight };
    if dark {
        match colour {
            "blue" => p(0x4f72fc, 0x262d40, 0x2a3f98, 0xf2f2f2, 0x0079d2),
            "green" => p(0x099268, 0x253231, 0x014429, 0xf2f2f2, 0x009774),
            "grey" => p(0x9398b0, 0x33373c, 0x56595f, 0xf2f2f2, 0x9cb4cb),
            "light-blue" => p(0x4dabf7, 0x2a3642, 0x1f5495, 0xf2f2f2, 0x00bdc8),
            "light-green" => p(0x40c057, 0x2a3830, 0x21581d, 0xf2f2f2, 0x00a000),
            "light-red" => p(0xff8787, 0x3c2b2b, 0x7a3333, 0xf2f2f2, 0xdb005b),
            "light-violet" => p(0xe599f7, 0x383442, 0x762f8e, 0xf2f2f2, 0xc400c7),
            "orange" => p(0xf76707, 0x3b2e27, 0x7c3905, 0xf2f2f2, 0xd07a00),
            "red" => p(0xe03131, 0x382726, 0x7e201f, 0xf2f2f2, 0xde002c),
            "violet" => p(0xae3ec9, 0x342938, 0x5f1c70, 0xf2f2f2, 0x9e00ee),
            "yellow" => p(0xffc034, 0x3b352b, 0x8a5e1c, 0xf2f2f2, 0xd2b700),
            "white" => p(0xf3f3f3, 0xf5f5f5, 0xeaeaea, 0x1d1d1d, 0xffffff),
            _ => p(0xf2f2f2, 0x2c3036, 0x2c2c2c, 0xf2f2f2, 0xd2b700),
        }
    } else {
        match colour {
            "blue" => p(0x4465e9, 0xdce1f8, 0x8aa3ff, 0x1d1d1d, 0x10acff),
            "green" => p(0x099268, 0xd3e9e3, 0x6fc896, 0x1d1d1d, 0x00ffc8),
            "grey" => p(0x9fa8b2, 0xeceef0, 0xc0cad3, 0x1d1d1d, 0xcbe7f1),
            "light-blue" => p(0x4ba1f1, 0xddedfa, 0x9bc4fd, 0x1d1d1d, 0x00f4ff),
            "light-green" => p(0x4cb05e, 0xdbf0e0, 0x98d08a, 0x1d1d1d, 0x65f641),
            "light-red" => p(0xf87777, 0xf4dadb, 0xf7a5a1, 0x1d1d1d, 0xff7fa3),
            "light-violet" => p(0xe085f4, 0xf5eafa, 0xdfb0f9, 0x1d1d1d, 0xff88ff),
            "orange" => p(0xe16919, 0xf8e2d4, 0xfaa475, 0x1d1d1d, 0xffa500),
            "red" => p(0xe03131, 0xf4dadb, 0xfc8282, 0x1d1d1d, 0xff636e),
            "violet" => p(0xae3ec9, 0xecdcf2, 0xdb91fd, 0x1d1d1d, 0xc77cff),
            "yellow" => p(0xf1ac4b, 0xf9f0e6, 0xfed49a, 0x1d1d1d, 0xfddd00),
            "white" => p(0xffffff, 0xf5f5f5, 0xffffff, 0x1d1d1d, 0xffffff),
            _ => p(0x1d1d1d, 0xe8e8e8, 0xfce19c, 0x1d1d1d, 0xfddd00),
        }
    }
}

/// tldraw's own background for a light fill ("semi").
pub fn background(dark: bool) -> u32 {
    if dark {
        0x010403
    } else {
        0xfcfffe
    }
}

pub fn stroke_size(size: &str) -> f32 {
    match size {
        "s" => 1.0,
        "l" => 2.5,
        "xl" => 5.0,
        _ => 1.75,
    }
}

pub fn font_size(size: &str) -> f32 {
    16.0 * match size {
        "s" => 1.125,
        "l" => 2.25,
        "xl" => 2.75,
        _ => 1.5,
    }
}

pub fn label_size(size: &str) -> f32 {
    16.0 * match size {
        "s" => 1.125,
        "l" => 1.625,
        "xl" => 2.0,
        _ => 1.375,
    }
}

pub const NOTE_SIDE: f32 = 200.0;

// ---- Points, as tldraw packs them: base64 of a float32 first point, then float16 steps ----

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64_decode(s: &str) -> Vec<u8> {
    let mut table = [255u8; 128];
    for (i, c) in B64.iter().enumerate() {
        table[*c as usize] = i as u8;
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        if c == b'=' {
            break;
        }
        let Some(&v) = table.get(c as usize) else { continue };
        if v == 255 {
            continue;
        }
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

fn b64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

fn f16_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = (h >> 10) & 0x1f;
    let frac = (h & 0x3ff) as f32;
    sign * match exp {
        0 => frac / 1024.0 * 2f32.powi(-14),
        31 => {
            if frac == 0.0 {
                f32::INFINITY
            } else {
                f32::NAN
            }
        }
        e => (1.0 + frac / 1024.0) * 2f32.powi(e as i32 - 15),
    }
}

fn f32_to_f16(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let a = v.abs();
    if a.is_nan() {
        return sign | 0x7e00;
    }
    if a >= 65520.0 {
        return sign | 0x7c00;
    }
    if a < 2f32.powi(-14) {
        // Subnormal: steps of 2^-24.
        return sign | (a / 2f32.powi(-24)).round() as u16;
    }
    let exp = a.log2().floor() as i32;
    let mut mant = ((a / 2f32.powi(exp) - 1.0) * 1024.0).round() as u32;
    let mut e = exp + 15;
    if mant == 1024 {
        mant = 0;
        e += 1;
    }
    sign | ((e as u16) << 10) | mant as u16
}

/// The points of one segment of a pen line, as (x, y).
pub fn decode_points(path: &str, dim: u8) -> Vec<(f32, f32)> {
    let bytes = b64_decode(path);
    let f32_at = |o: usize| bytes.get(o..o + 4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).unwrap_or(0.0);
    let f16_at = |o: usize| bytes.get(o..o + 2).map(|b| f16_to_f32(u16::from_le_bytes([b[0], b[1]]))).unwrap_or(0.0);
    let (first, step) = if dim == 2 { (8, 4) } else { (12, 6) };
    if bytes.len() < first {
        return Vec::new();
    }
    let (mut x, mut y) = (f32_at(0), f32_at(4));
    let mut out = vec![(x, y)];
    let mut o = first;
    while o + step <= bytes.len() {
        x += f16_at(o);
        y += f16_at(o + 2);
        out.push((x, y));
        o += step;
    }
    out
}

/// Packs points as tldraw does, pressure 0.5 (no pen). Each step is from where the last one
/// lands once read back, so rounding does not add up along a long line.
pub fn encode_points(points: &[(f32, f32)]) -> String {
    let Some(&(x0, y0)) = points.first() else { return String::new() };
    let mut bytes = Vec::with_capacity(12 + points.len() * 6);
    bytes.extend_from_slice(&x0.to_le_bytes());
    bytes.extend_from_slice(&y0.to_le_bytes());
    bytes.extend_from_slice(&0.5f32.to_le_bytes());
    let (mut x, mut y) = (x0, y0);
    for &(px, py) in &points[1..] {
        let dx = f32_to_f16(px - x);
        let dy = f32_to_f16(py - y);
        x += f16_to_f32(dx);
        y += f16_to_f32(dy);
        bytes.extend_from_slice(&dx.to_le_bytes());
        bytes.extend_from_slice(&dy.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
    }
    b64_encode(&bytes)
}

// ---- Words ----

/// The words of tldraw's rich text, one line per paragraph.
pub fn rich_text_words(rich: &Value) -> String {
    fn walk(node: &Value, out: &mut String) {
        match node.get("type").and_then(Value::as_str) {
            Some("text") => out.push_str(node.get("text").and_then(Value::as_str).unwrap_or("")),
            Some("hardBreak") => out.push('\n'),
            _ => {}
        }
        if let Some(children) = node.get("content").and_then(Value::as_array) {
            for child in children {
                walk(child, out);
            }
        }
    }
    let mut lines = Vec::new();
    for block in rich.get("content").and_then(Value::as_array).into_iter().flatten() {
        let mut line = String::new();
        walk(block, &mut line);
        lines.push(line);
    }
    lines.join("\n")
}

pub fn rich_text(words: &str) -> Value {
    let content: Vec<Value> = words.split('\n').map(|line| if line.is_empty() { json!({ "type": "paragraph" }) } else { json!({ "type": "paragraph", "content": [{ "type": "text", "text": line }] }) }).collect();
    json!({ "type": "doc", "content": content })
}

// ---- Order: tldraw's fractional index keys ----

const DIGITS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

fn integer_len(head: u8) -> Option<usize> {
    match head {
        b'a'..=b'z' => Some((head - b'a') as usize + 2),
        b'A'..=b'Z' => Some((b'Z' - head) as usize + 2),
        _ => None,
    }
}

fn increment_integer(int: &[u8]) -> Option<Vec<u8>> {
    let (head, digits) = (int[0], &int[1..]);
    let mut digits = digits.to_vec();
    let mut carry = true;
    for d in digits.iter_mut().rev() {
        let at = DIGITS.iter().position(|c| c == d)? + 1;
        if at == DIGITS.len() {
            *d = b'0';
        } else {
            *d = DIGITS[at];
            carry = false;
            break;
        }
    }
    if !carry {
        let mut out = vec![head];
        out.extend(digits);
        return Some(out);
    }
    match head {
        b'Z' => Some(b"a0".to_vec()),
        b'z' => None,
        _ => {
            let next = head + 1;
            if next > b'a' {
                digits.push(b'0');
            } else {
                digits.pop();
            }
            let mut out = vec![next];
            out.extend(digits);
            Some(out)
        }
    }
}

/// A key after every key given, so a new shape goes on top.
pub fn index_above<'a>(keys: impl Iterator<Item = &'a str>) -> String {
    let Some(top) = keys.max() else { return "a1".into() };
    let bytes = top.as_bytes();
    let Some(len) = bytes.first().and_then(|h| integer_len(*h)).filter(|l| *l <= bytes.len()) else { return "a1".into() };
    match increment_integer(&bytes[..len]) {
        Some(next) => String::from_utf8(next).unwrap_or_else(|_| "a1".into()),
        // The very top of the integers: a fraction above it.
        None => format!("{top}V"),
    }
}

pub fn new_id(kind: &str) -> String {
    format!("{kind}:{}", nook_core::bytes::random_hex(11))
}

// ---- Shapes, read ----

#[derive(Clone, Debug)]
pub enum Kind {
    /// Pen lines and highlighter lines, in the shape's own space.
    Draw { lines: Vec<Vec<(f32, f32)>>, closed: bool, fill: String, highlight: bool },
    Geo { geo: String, w: f32, h: f32, fill: String, label: String },
    Text { words: String, w: f32, auto: bool },
    Note { words: String, h: f32 },
    Arrow { start: (f32, f32), end: (f32, f32), bend: f32, head_start: bool, head_end: bool, label: String },
    Line { points: Vec<(f32, f32)> },
    Frame { w: f32, h: f32, name: String },
    Group,
    Other,
}

#[derive(Clone, Debug)]
pub struct Shape {
    pub id: String,
    pub parent: String,
    pub index: String,
    pub x: f32,
    pub y: f32,
    pub rotation: f32,
    pub opacity: f32,
    pub colour: String,
    pub label_colour: String,
    pub size: String,
    pub dash: String,
    pub scale: f32,
    pub kind: Kind,
}

/// An arrow's end held to a shape.
#[derive(Clone, Debug)]
pub struct Binding {
    pub id: String,
    pub arrow: String,
    pub to: String,
    pub end: bool,
    pub anchor: (f32, f32),
    pub precise: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Board {
    pub pages: Vec<(String, String)>,
    pub shapes: HashMap<String, Shape>,
    pub raw: HashMap<String, Map<String, Value>>,
    pub bindings: Vec<Binding>,
}

fn num(v: &Value, key: &str) -> f32 {
    v.get(key).and_then(Value::as_f64).unwrap_or(0.0) as f32
}

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn vec2(v: Option<&Value>) -> (f32, f32) {
    v.map(|p| (num(p, "x"), num(p, "y"))).unwrap_or((0.0, 0.0))
}

fn read_shape(r: &Map<String, Value>) -> Option<Shape> {
    let v = Value::Object(r.clone());
    let props = v.get("props").cloned().unwrap_or(Value::Null);
    let kind = match r.get("type")?.as_str()? {
        t @ ("draw" | "highlight") => {
            let (sx, sy) = (props.get("scaleX").and_then(Value::as_f64).unwrap_or(1.0) as f32, props.get("scaleY").and_then(Value::as_f64).unwrap_or(1.0) as f32);
            let lines = props
                .get("segments")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|seg| {
                    let dim = seg.get("dim").and_then(Value::as_u64).unwrap_or(3) as u8;
                    let points = match seg.get("path").and_then(Value::as_str) {
                        Some(path) => decode_points(path, dim),
                        // From before tldraw packed them.
                        None => seg.get("points").and_then(Value::as_array).into_iter().flatten().map(|p| (num(p, "x"), num(p, "y"))).collect(),
                    };
                    points.into_iter().map(|(x, y)| (x * sx, y * sy)).collect::<Vec<_>>()
                })
                .collect();
            Kind::Draw { lines, closed: props.get("isClosed").and_then(Value::as_bool).unwrap_or(false), fill: text(&props, "fill"), highlight: t == "highlight" }
        }
        "geo" => Kind::Geo {
            geo: text(&props, "geo"),
            w: num(&props, "w"),
            h: num(&props, "h") + num(&props, "growY"),
            fill: text(&props, "fill"),
            label: props.get("richText").map(rich_text_words).unwrap_or_default(),
        },
        "text" => Kind::Text { words: props.get("richText").map(rich_text_words).unwrap_or_default(), w: num(&props, "w"), auto: props.get("autoSize").and_then(Value::as_bool).unwrap_or(true) },
        "note" => Kind::Note { words: props.get("richText").map(rich_text_words).unwrap_or_default(), h: NOTE_SIDE + num(&props, "growY") },
        "arrow" => Kind::Arrow {
            start: vec2(props.get("start")),
            end: vec2(props.get("end")),
            bend: num(&props, "bend"),
            head_start: props.get("arrowheadStart").and_then(Value::as_str).is_some_and(|h| h != "none"),
            head_end: props.get("arrowheadEnd").and_then(Value::as_str).is_none_or(|h| h != "none"),
            label: props.get("richText").map(rich_text_words).unwrap_or_default(),
        },
        "line" => {
            let mut points: Vec<(String, (f32, f32))> = props.get("points").and_then(Value::as_object).into_iter().flatten().map(|(_, p)| (text(p, "index"), (num(p, "x"), num(p, "y")))).collect();
            points.sort_by(|a, b| a.0.cmp(&b.0));
            Kind::Line { points: points.into_iter().map(|p| p.1).collect() }
        }
        "frame" => Kind::Frame { w: num(&props, "w"), h: num(&props, "h"), name: text(&props, "name") },
        "group" => Kind::Group,
        _ => Kind::Other,
    };
    let scale = props.get("scale").and_then(Value::as_f64).unwrap_or(1.0) as f32;
    Some(Shape {
        id: r.get("id")?.as_str()?.to_string(),
        parent: text(&v, "parentId"),
        index: text(&v, "index"),
        x: num(&v, "x"),
        y: num(&v, "y"),
        rotation: num(&v, "rotation"),
        opacity: v.get("opacity").and_then(Value::as_f64).unwrap_or(1.0) as f32,
        colour: text(&props, "color"),
        label_colour: props.get("labelColor").and_then(Value::as_str).unwrap_or("black").to_string(),
        size: props.get("size").and_then(Value::as_str).unwrap_or("m").to_string(),
        dash: props.get("dash").and_then(Value::as_str).unwrap_or("draw").to_string(),
        scale: if scale > 0.0 { scale } else { 1.0 },
        kind,
    })
}

impl Board {
    pub fn read(records: &[Map<String, Value>]) -> Self {
        let mut board = Board::default();
        for r in records {
            if r.get("gone").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let Some(id) = r.get("id").and_then(Value::as_str) else { continue };
            match r.get("typeName").and_then(Value::as_str) {
                Some("shape") => {
                    if let Some(shape) = read_shape(r) {
                        board.shapes.insert(id.to_string(), shape);
                        board.raw.insert(id.to_string(), r.clone());
                    }
                }
                Some("page") => board.pages.push((r.get("index").and_then(Value::as_str).unwrap_or("a1").to_string(), id.to_string())),
                Some("binding") if r.get("type").and_then(Value::as_str) == Some("arrow") => {
                    let v = Value::Object(r.clone());
                    let props = v.get("props").cloned().unwrap_or(Value::Null);
                    board.bindings.push(Binding {
                        id: id.to_string(),
                        arrow: text(&v, "fromId"),
                        to: text(&v, "toId"),
                        end: text(&props, "terminal") == "end",
                        anchor: props.get("normalizedAnchor").map(|a| (num(a, "x"), num(a, "y"))).unwrap_or((0.5, 0.5)),
                        precise: props.get("isPrecise").and_then(Value::as_bool).unwrap_or(false),
                    });
                    board.raw.insert(id.to_string(), r.clone());
                }
                _ => {}
            }
        }
        board.pages.sort();
        board
    }

    /// The page shown: the first, as tldraw opens a board.
    pub fn page(&self) -> String {
        self.pages.first().map(|p| p.1.clone()).unwrap_or_else(|| DEFAULT_PAGE.into())
    }

    /// The shapes on a page in drawing order: each parent's children after it, by index.
    pub fn in_order(&self, page: &str) -> Vec<&Shape> {
        let mut kids: HashMap<&str, Vec<&Shape>> = HashMap::new();
        for s in self.shapes.values() {
            kids.entry(s.parent.as_str()).or_default().push(s);
        }
        for list in kids.values_mut() {
            list.sort_by(|a, b| a.index.cmp(&b.index).then(a.id.cmp(&b.id)));
        }
        let mut out = Vec::new();
        let mut stack: Vec<&Shape> = kids.get(page).map(|l| l.iter().rev().copied().collect()).unwrap_or_default();
        while let Some(s) = stack.pop() {
            out.push(s);
            if let Some(children) = kids.get(s.id.as_str()) {
                stack.extend(children.iter().rev().copied());
            }
        }
        out
    }

    /// Where a shape's own (0, 0) is on the page, and its turn, through its parents.
    pub fn place(&self, id: &str) -> Affine {
        let mut chain = Vec::new();
        let mut at = id;
        while let Some(s) = self.shapes.get(at) {
            chain.push(s);
            if chain.len() > 64 {
                break;
            }
            at = &s.parent;
        }
        let mut t = Affine::IDENTITY;
        for s in chain.into_iter().rev() {
            t = t.then_local(s.x, s.y, s.rotation);
        }
        t
    }

    /// The box a shape takes, in its own space.
    pub fn local_box(&self, s: &Shape) -> Rect {
        match &s.kind {
            Kind::Draw { lines, .. } => Rect::around(lines.iter().flatten().copied()).grow(stroke_size(&s.size) * s.scale + 1.0),
            Kind::Geo { w, h, .. } => Rect { x: 0.0, y: 0.0, w: *w, h: *h },
            Kind::Text { words, w, .. } => {
                let size = font_size(&s.size) * s.scale;
                let lines = words.split('\n').count().max(1) as f32;
                let longest = words.split('\n').map(|l| l.chars().count()).max().unwrap_or(1) as f32;
                Rect { x: 0.0, y: 0.0, w: w.max(longest * size * 0.55), h: lines * size * 1.35 }
            }
            Kind::Note { h, .. } => Rect { x: 0.0, y: 0.0, w: NOTE_SIDE * s.scale, h: h * s.scale },
            Kind::Arrow { start, end, .. } => Rect::around([*start, *end].into_iter()).grow(8.0),
            Kind::Line { points } => Rect::around(points.iter().copied()).grow(stroke_size(&s.size) * 2.0 + 2.0),
            Kind::Frame { w, h, .. } => Rect { x: 0.0, y: 0.0, w: *w, h: *h },
            Kind::Group | Kind::Other => {
                let kids: Vec<Rect> = self.shapes.values().filter(|k| k.parent == s.id).map(|k| self.local_box(k).moved(k.x, k.y)).collect();
                kids.into_iter().reduce(|a, b| a.union(&b)).unwrap_or_default()
            }
        }
    }

    /// The box a shape takes on the page, square to it.
    pub fn page_box(&self, id: &str) -> Option<Rect> {
        let s = self.shapes.get(id)?;
        let b = self.local_box(s);
        let t = self.place(id);
        Some(Rect::around([(b.x, b.y), (b.x + b.w, b.y), (b.x, b.y + b.h), (b.x + b.w, b.y + b.h)].into_iter().map(|p| t.apply(p))))
    }

    /// An arrow's two ends on the page, held to the shapes they are bound to.
    pub fn arrow_ends(&self, s: &Shape) -> Option<((f32, f32), (f32, f32))> {
        let Kind::Arrow { start, end, .. } = &s.kind else { return None };
        let t = self.place(&s.id);
        let (mut a, mut b) = (t.apply(*start), t.apply(*end));
        let held = |end: bool| self.bindings.iter().find(|x| x.arrow == s.id && x.end == end).and_then(|x| Some((x, self.page_box(&x.to)?)));
        let target = |x: &Binding, r: &Rect| if x.precise { (r.x + r.w * x.anchor.0, r.y + r.h * x.anchor.1) } else { (r.x + r.w / 2.0, r.y + r.h / 2.0) };
        let (sa, sb) = (held(false), held(true));
        if let Some((x, r)) = &sa {
            a = target(x, r);
        }
        if let Some((x, r)) = &sb {
            b = target(x, r);
        }
        // Not into the shapes: to their edges, unless pinned to a point inside.
        if let Some((x, r)) = &sa {
            if !x.precise {
                a = r.edge_toward(a, b);
            }
        }
        if let Some((x, r)) = &sb {
            if !x.precise {
                b = r.edge_toward(b, a);
            }
        }
        Some((a, b))
    }

    /// The top shape under a point on the page, `slack` page units around.
    pub fn hit(&self, page: &str, p: (f32, f32), slack: f32) -> Option<String> {
        for s in self.in_order(page).into_iter().rev() {
            if s.id.is_empty() || matches!(s.kind, Kind::Group | Kind::Other) {
                continue;
            }
            let t = self.place(&s.id);
            let local = t.invert(p);
            let hit = match &s.kind {
                Kind::Draw { lines, closed, fill, .. } => {
                    let reach = stroke_size(&s.size) * s.scale * 2.0 + slack;
                    lines.iter().any(|l| near_polyline(l, local, reach)) || (*closed && fill != "none" && self.local_box(s).contains(local))
                }
                Kind::Line { points } => near_polyline(points, local, stroke_size(&s.size) * 2.0 + slack),
                Kind::Arrow { .. } => self.arrow_ends(s).is_some_and(|(a, b)| near_polyline(&[a, b], p, stroke_size(&s.size) * 2.0 + slack)),
                // A frame is picked by its edge and its name, so what is in it can be.
                Kind::Frame { .. } => {
                    let b = self.local_box(s);
                    b.grow(slack).contains(local) && !b.grow(-slack).contains(local) || Rect { x: 0.0, y: -24.0, w: b.w.min(200.0), h: 24.0 }.contains(local)
                }
                Kind::Geo { fill, label, .. } if fill == "none" && label.is_empty() => {
                    let b = self.local_box(s);
                    b.grow(slack).contains(local) && !b.grow(-slack - stroke_size(&s.size) * 2.0).contains(local)
                }
                _ => self.local_box(s).grow(slack).contains(local),
            };
            if hit {
                return Some(s.id.clone());
            }
        }
        // Nothing drawn there: inside a hollow box or frame picks it, the smallest first.
        self.in_order(page)
            .into_iter()
            .filter(|s| matches!(s.kind, Kind::Geo { .. } | Kind::Frame { .. }))
            .filter(|s| self.local_box(s).contains(self.place(&s.id).invert(p)))
            .min_by(|a, b| {
                let (ra, rb) = (self.local_box(a), self.local_box(b));
                (ra.w * ra.h).total_cmp(&(rb.w * rb.h))
            })
            .map(|s| s.id.clone())
    }

    /// Everything that goes with a shape when it is taken away: what is in it, and the
    /// bindings held to any of them.
    pub fn with_children(&self, ids: &[String]) -> Vec<String> {
        let mut out: Vec<String> = ids.to_vec();
        let mut i = 0;
        while i < out.len() {
            let id = out[i].clone();
            for s in self.shapes.values() {
                if s.parent == id && !out.contains(&s.id) {
                    out.push(s.id.clone());
                }
            }
            i += 1;
        }
        for b in &self.bindings {
            if (out.contains(&b.arrow) || out.contains(&b.to)) && !out.contains(&b.id) {
                out.push(b.id.clone());
            }
        }
        out
    }

    /// Everything drawn, on a page.
    pub fn extent(&self, page: &str) -> Option<Rect> {
        self.shapes.values().filter(|s| s.parent == page).filter_map(|s| self.page_box(&s.id)).reduce(|a, b| a.union(&b))
    }
}

fn near_polyline(points: &[(f32, f32)], p: (f32, f32), reach: f32) -> bool {
    if points.len() == 1 {
        return dist(points[0], p) <= reach;
    }
    points.windows(2).any(|w| seg_dist(w[0], w[1], p) <= reach)
}

fn dist(a: (f32, f32), b: (f32, f32)) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

fn seg_dist(a: (f32, f32), b: (f32, f32), p: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx * dx + dy * dy;
    if len == 0.0 {
        return dist(a, p);
    }
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len).clamp(0.0, 1.0);
    dist((a.0 + t * dx, a.1 + t * dy), p)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn around(points: impl Iterator<Item = (f32, f32)>) -> Rect {
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for (x, y) in points {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        if x0 > x1 {
            return Rect::default();
        }
        Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
    }
    pub fn grow(&self, by: f32) -> Rect {
        Rect { x: self.x - by, y: self.y - by, w: (self.w + by * 2.0).max(0.0), h: (self.h + by * 2.0).max(0.0) }
    }
    pub fn moved(&self, dx: f32, dy: f32) -> Rect {
        Rect { x: self.x + dx, y: self.y + dy, ..*self }
    }
    pub fn union(&self, o: &Rect) -> Rect {
        Rect::around([(self.x, self.y), (self.x + self.w, self.y + self.h), (o.x, o.y), (o.x + o.w, o.y + o.h)].into_iter())
    }
    pub fn contains(&self, p: (f32, f32)) -> bool {
        p.0 >= self.x && p.0 <= self.x + self.w && p.1 >= self.y && p.1 <= self.y + self.h
    }
    /// Where the line from inside point `from` toward `to` leaves this box.
    pub fn edge_toward(&self, from: (f32, f32), to: (f32, f32)) -> (f32, f32) {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        if dx == 0.0 && dy == 0.0 {
            return from;
        }
        let mut t = f32::MAX;
        if dx > 0.0 {
            t = t.min((self.x + self.w - from.0) / dx);
        } else if dx < 0.0 {
            t = t.min((self.x - from.0) / dx);
        }
        if dy > 0.0 {
            t = t.min((self.y + self.h - from.1) / dy);
        } else if dy < 0.0 {
            t = t.min((self.y - from.1) / dy);
        }
        let t = t.clamp(0.0, 1.0);
        (from.0 + dx * t, from.1 + dy * t)
    }
}

/// A move and a turn: page = (a*x + c*y + e, b*x + d*y + f).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl Affine {
    pub const IDENTITY: Affine = Affine { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    /// This, then a child placed at (x, y) in it, turned by `rotation`.
    pub fn then_local(&self, x: f32, y: f32, rotation: f32) -> Affine {
        let (s, c) = rotation.sin_cos();
        let (e, f) = self.apply((x, y));
        Affine { a: self.a * c + self.c * s, b: self.b * c + self.d * s, c: -self.a * s + self.c * c, d: -self.b * s + self.d * c, e, f }
    }
    pub fn apply(&self, p: (f32, f32)) -> (f32, f32) {
        (self.a * p.0 + self.c * p.1 + self.e, self.b * p.0 + self.d * p.1 + self.f)
    }
    pub fn invert(&self, p: (f32, f32)) -> (f32, f32) {
        let det = self.a * self.d - self.b * self.c;
        if det == 0.0 {
            return p;
        }
        let (x, y) = (p.0 - self.e, p.1 - self.f);
        ((self.d * x - self.c * y) / det, (-self.b * x + self.a * y) / det)
    }
    pub fn invert_turn(&self, v: (f32, f32)) -> (f32, f32) {
        let det = self.a * self.d - self.b * self.c;
        if det == 0.0 {
            return v;
        }
        ((self.d * v.0 - self.c * v.1) / det, (-self.b * v.0 + self.a * v.1) / det)
    }
}

// ---- Shapes, written ----

fn base(kind: &str, page: &str, index: &str, x: f32, y: f32, props: Value) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("id".into(), json!(new_id("shape")));
    m.insert("typeName".into(), json!("shape"));
    m.insert("type".into(), json!(kind));
    m.insert("x".into(), json!(x));
    m.insert("y".into(), json!(y));
    m.insert("rotation".into(), json!(0));
    m.insert("index".into(), json!(index));
    m.insert("parentId".into(), json!(page));
    m.insert("isLocked".into(), json!(false));
    m.insert("opacity".into(), json!(1));
    m.insert("meta".into(), json!({}));
    m.insert("props".into(), props);
    m
}

/// A pen line through these page points.
pub fn pen(page: &str, index: &str, points: &[(f32, f32)], colour: &str, size: &str, highlight: bool) -> Map<String, Value> {
    let (x0, y0) = points.first().copied().unwrap_or((0.0, 0.0));
    let local: Vec<(f32, f32)> = points.iter().map(|(x, y)| (x - x0, y - y0)).collect();
    let segments = json!([{ "type": "free", "path": encode_points(&local) }]);
    if highlight {
        return base("highlight", page, index, x0, y0, json!({ "color": colour, "size": size, "segments": segments, "isComplete": true, "isPen": false, "scale": 1, "scaleX": 1, "scaleY": 1 }));
    }
    base("draw", page, index, x0, y0, json!({ "color": colour, "fill": "none", "dash": "draw", "size": size, "segments": segments, "isComplete": true, "isClosed": false, "isPen": false, "scale": 1, "scaleX": 1, "scaleY": 1 }))
}

/// A box or an ellipse from one corner to the other.
pub fn geo(page: &str, index: &str, geo: &str, a: (f32, f32), b: (f32, f32), colour: &str, size: &str) -> Map<String, Value> {
    let r = Rect::around([a, b].into_iter());
    base(
        "geo",
        page,
        index,
        r.x,
        r.y,
        json!({
            "geo": geo, "dash": "draw", "url": "", "w": r.w.max(1.0), "h": r.h.max(1.0), "growY": 0, "scale": 1, "flipX": false, "flipY": false,
            "labelColor": "black", "color": colour, "fill": "none", "size": size, "font": "draw", "align": "middle", "verticalAlign": "middle",
            "richText": rich_text(""),
        }),
    )
}

pub fn arrow(page: &str, index: &str, a: (f32, f32), b: (f32, f32), colour: &str, size: &str) -> Map<String, Value> {
    base(
        "arrow",
        page,
        index,
        a.0,
        a.1,
        json!({
            "kind": "arc", "labelColor": "black", "color": colour, "fill": "none", "dash": "draw", "size": size,
            "arrowheadStart": "none", "arrowheadEnd": "arrow", "font": "draw",
            "start": { "x": 0, "y": 0 }, "end": { "x": b.0 - a.0, "y": b.1 - a.1 },
            "bend": 0, "richText": rich_text(""), "labelPosition": 0.5, "scale": 1, "elbowMidPoint": 0.5,
        }),
    )
}

pub fn words(page: &str, index: &str, at: (f32, f32), said: &str, colour: &str, size: &str) -> Map<String, Value> {
    let longest = said.split('\n').map(|l| l.chars().count()).max().unwrap_or(1) as f32;
    let w = (longest * font_size(size) * 0.55).max(8.0);
    base("text", page, index, at.0, at.1, json!({ "color": colour, "size": size, "font": "draw", "textAlign": "start", "w": w, "richText": rich_text(said), "scale": 1, "autoSize": true }))
}

pub fn note(page: &str, index: &str, at: (f32, f32), said: &str, colour: &str) -> Map<String, Value> {
    base(
        "note",
        page,
        index,
        at.0 - NOTE_SIDE / 2.0,
        at.1 - NOTE_SIDE / 2.0,
        json!({
            "color": colour, "labelColor": "black", "size": "m", "font": "draw", "fontSizeAdjustment": 0, "align": "middle", "verticalAlign": "middle",
            "growY": 0, "url": "", "richText": rich_text(said), "scale": 1, "textLastEditedBy": null,
        }),
    )
}

/// The record moved by (dx, dy) in its parent's space.
pub fn moved(raw: &Map<String, Value>, dx: f32, dy: f32) -> Map<String, Value> {
    let mut m = raw.clone();
    let x = m.get("x").and_then(Value::as_f64).unwrap_or(0.0) + dx as f64;
    let y = m.get("y").and_then(Value::as_f64).unwrap_or(0.0) + dy as f64;
    m.insert("x".into(), json!(x));
    m.insert("y".into(), json!(y));
    m
}

pub fn gone(id: &str) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("id".into(), json!(id));
    m.insert("gone".into(), json!(true));
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_pack_as_tldraw_does() {
        // What tldraw 5.5 wrote for (10, 20), (13.5, 18), (20, 30), pressure 0.5.
        let mut bytes = Vec::new();
        for f in [10f32, 20.0, 0.5] {
            bytes.extend_from_slice(&f.to_le_bytes());
        }
        for (dx, dy) in [(3.5f32, -2.0f32), (6.5, 12.0)] {
            bytes.extend_from_slice(&f32_to_f16(dx).to_le_bytes());
            bytes.extend_from_slice(&f32_to_f16(dy).to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
        }
        let path = b64_encode(&bytes);
        assert_eq!(decode_points(&path, 3), vec![(10.0, 20.0), (13.5, 18.0), (20.0, 30.0)]);
        assert_eq!(encode_points(&[(10.0, 20.0), (13.5, 18.0), (20.0, 30.0)]), path);
        // The 2D form, and padding that is not a multiple of three bytes.
        let mut two = Vec::new();
        two.extend_from_slice(&1f32.to_le_bytes());
        two.extend_from_slice(&2f32.to_le_bytes());
        two.extend_from_slice(&f32_to_f16(0.25).to_le_bytes());
        two.extend_from_slice(&f32_to_f16(-1.0).to_le_bytes());
        assert_eq!(decode_points(&b64_encode(&two), 2), vec![(1.0, 2.0), (1.25, 1.0)]);
    }

    #[test]
    fn float16_round_trips() {
        for v in [0.0f32, 1.0, -2.5, 0.001, 300.25, -65000.0, 0.333] {
            let back = f16_to_f32(f32_to_f16(v));
            assert!((back - v).abs() <= v.abs() * 0.001 + 0.0001, "{v} -> {back}");
        }
        // tldraw's bytes for 1.5 and -0.75.
        assert_eq!(f32_to_f16(1.5), 0x3e00);
        assert_eq!(f32_to_f16(-0.75), 0xba00);
    }

    #[test]
    fn a_long_line_does_not_drift() {
        let points: Vec<(f32, f32)> = (0..2000).map(|i| (i as f32 * 0.37, (i as f32 * 0.1).sin() * 50.0)).collect();
        let back = decode_points(&encode_points(&points), 3);
        let (a, b) = (points.last().unwrap(), back.last().unwrap());
        assert!((a.0 - b.0).abs() < 0.2 && (a.1 - b.1).abs() < 0.2, "{a:?} {b:?}");
    }

    #[test]
    fn index_keys_go_above() {
        assert_eq!(index_above(std::iter::empty()), "a1");
        assert_eq!(index_above(["a1", "a3"].into_iter()), "a4");
        assert_eq!(index_above(["a9"].into_iter()), "aA");
        assert_eq!(index_above(["az"].into_iter()), "b00");
        assert_eq!(index_above(["a1V", "a1"].into_iter()), "a2");
        assert_eq!(index_above(["b0z"].into_iter()), "b10");
    }

    #[test]
    fn rich_text_round_trips() {
        let r = rich_text("one\n\ntwo");
        assert_eq!(rich_text_words(&r), "one\n\ntwo");
        assert_eq!(r["content"][1], json!({ "type": "paragraph" }));
    }

    #[test]
    fn written_shapes_read_back_and_pass_the_cleaner() {
        let page = DEFAULT_PAGE;
        let made = vec![
            pen(page, "a1", &[(5.0, 5.0), (15.0, 9.0)], "blue", "m", false),
            pen(page, "a2", &[(5.0, 5.0), (15.0, 9.0)], "yellow", "l", true),
            geo(page, "a3", "rectangle", (100.0, 50.0), (40.0, 10.0), "red", "m"),
            arrow(page, "a4", (0.0, 0.0), (50.0, 0.0), "black", "s"),
            words(page, "a5", (200.0, 2.0), "hello", "black", "m"),
            note(page, "a6", (300.0, 300.0), "a note", "yellow"),
        ];
        for m in &made {
            assert!(nook_core::clean::clean_whiteboard_entry(&Value::Object(m.clone())).is_some(), "{m:?}");
        }
        let board = Board::read(&made);
        assert_eq!(board.in_order(page).len(), 6);
        let rect = board.page_box(made[2]["id"].as_str().unwrap()).unwrap();
        assert_eq!((rect.x, rect.y, rect.w, rect.h), (40.0, 10.0, 60.0, 40.0));
        assert_eq!(board.hit(page, (70.0, 10.5), 2.0).as_deref(), made[2]["id"].as_str());
        assert_eq!(board.hit(page, (70.0, 30.0), 2.0).as_deref(), made[2]["id"].as_str(), "inside an empty box, with nothing else there");
        assert_eq!(board.hit(page, (500.0, 500.0), 2.0), None);
        assert_eq!(board.hit(page, (10.0, 7.0), 2.0).as_deref(), made[1]["id"].as_str(), "the top one");
    }

    #[test]
    fn children_are_placed_through_their_parents() {
        let page = DEFAULT_PAGE;
        let mut frame = geo(page, "a1", "rectangle", (0.0, 0.0), (10.0, 10.0), "black", "m");
        frame.insert("type".into(), json!("frame"));
        frame.insert("x".into(), json!(100));
        frame.insert("y".into(), json!(100));
        frame.insert("rotation".into(), json!(std::f32::consts::FRAC_PI_2));
        frame.insert("props".into(), json!({ "w": 50, "h": 50, "name": "F", "color": "black" }));
        let fid = frame["id"].as_str().unwrap().to_string();
        let mut child = geo(&fid, "a1", "rectangle", (10.0, 0.0), (20.0, 5.0), "black", "m");
        child.insert("parentId".into(), json!(fid));
        let cid = child["id"].as_str().unwrap().to_string();
        let board = Board::read(&[frame, child]);
        let (x, y) = board.place(&cid).apply((0.0, 0.0));
        assert!((x - 100.0).abs() < 0.01 && (y - 110.0).abs() < 0.01, "{x},{y}");
        assert_eq!(board.in_order(page).iter().map(|s| s.id.clone()).collect::<Vec<_>>(), vec![fid.clone(), cid.clone()]);
        assert_eq!(board.with_children(&[fid.clone()]), vec![fid, cid]);
    }
}

#[cfg(test)]
mod check {
    use super::*;

    /// Writes one of each shape made here, for tldraw's own validator to read (NOOK_TLDRAW_OUT).
    #[test]
    fn dump_for_tldraw() {
        let Ok(out) = std::env::var("NOOK_TLDRAW_OUT") else { return };
        let page = DEFAULT_PAGE;
        let made = vec![
            pen(page, "a1", &[(5.0, 5.0), (15.0, 9.0), (30.5, -4.25)], "blue", "m", false),
            pen(page, "a2", &[(5.0, 5.0), (15.0, 9.0)], "yellow", "l", true),
            geo(page, "a3", "rectangle", (100.0, 50.0), (40.0, 10.0), "red", "m"),
            geo(page, "a4", "ellipse", (0.0, 0.0), (40.0, 10.0), "green", "xl"),
            arrow(page, "a5", (0.0, 0.0), (50.0, 0.0), "black", "s"),
            words(page, "a6", (1.0, 2.0), "hello\nthere", "black", "m"),
            note(page, "a7", (300.0, 300.0), "a note", "yellow"),
        ];
        std::fs::write(out, serde_json::to_string(&made).unwrap()).unwrap();
    }
}
