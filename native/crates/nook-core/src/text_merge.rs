//! Text that two people change at once. A change is a list of hunks against the text it started
//! from: (from, to, text) puts text in place of base[from..to]. Places are UTF-16 offsets, as the
//! web client counts them, and a hunk never cuts a surrogate pair in two.

use serde_json::{json, Value};

pub type U16 = Vec<u16>;

#[derive(Debug, Clone, PartialEq)]
pub struct Hunk {
    pub from: usize,
    pub to: usize,
    pub text: U16,
}

/// More work than this, in steps of the diff, and the changed middle is one hunk.
const MAX_DIFF_WORK: usize = 4_000_000;
/// Hunks this close are one, so a word changed for another is not a scatter of letters.
const JOIN_GAP: usize = 2;

pub fn u16s(s: &str) -> U16 {
    s.encode_utf16().collect()
}

pub fn text_of(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

fn is_high(c: u16) -> bool {
    (0xd800..=0xdbff).contains(&c)
}

fn is_low(c: u16) -> bool {
    (0xdc00..=0xdfff).contains(&c)
}

/// Code points, each as its UTF-16 units: what `Array.from(string)` gives.
fn tokens(units: &[u16]) -> Vec<&[u16]> {
    let mut out = Vec::with_capacity(units.len());
    let mut i = 0;
    while i < units.len() {
        let len = if is_high(units[i]) && i + 1 < units.len() && is_low(units[i + 1]) { 2 } else { 1 };
        out.push(&units[i..i + len]);
        i += len;
    }
    out
}

/// The hunks that turn a into b, in order, none touching another.
pub fn diff_text(a: &[u16], b: &[u16]) -> Vec<Hunk> {
    if a == b {
        return vec![];
    }
    let max = a.len().min(b.len());
    let mut start = 0;
    while start < max && a[start] == b[start] {
        start += 1;
    }
    if start > 0 && is_high(a[start - 1]) {
        start -= 1;
    }
    let mut end_a = a.len();
    let mut end_b = b.len();
    while end_a > start && end_b > start && a[end_a - 1] == b[end_b - 1] {
        end_a -= 1;
        end_b -= 1;
    }
    if end_a < a.len() && is_low(a[end_a]) {
        end_a += 1;
        end_b += 1;
    }
    let whole = || vec![Hunk { from: start, to: end_a, text: b[start..end_b].to_vec() }];
    if end_a == start || end_b == start {
        return whole();
    }
    let ta = tokens(&a[start..end_a]);
    let tb = tokens(&b[start..end_b]);
    let Some(runs) = matches(&ta, &tb) else { return whole() };
    // Where each token starts, in UTF-16 units from the start of the middle.
    let at = |tokens: &[&[u16]]| -> Vec<usize> {
        let mut out = Vec::with_capacity(tokens.len() + 1);
        out.push(0);
        for t in tokens {
            out.push(out[out.len() - 1] + t.len());
        }
        out
    };
    let off_a = at(&ta);
    let off_b = at(&tb);
    let mid_b = &b[start..end_b];
    let mut hunks: Vec<Hunk> = Vec::new();
    let mut pa = 0;
    let mut pb = 0;
    let push = |hunks: &mut Vec<Hunk>, pa: usize, pb: usize, to_a: usize, to_b: usize| {
        if to_a == pa && to_b == pb {
            return;
        }
        let from = start + off_a[pa];
        let to = start + off_a[to_a];
        let text = &mid_b[off_b[pb]..off_b[to_b]];
        if let Some(last) = hunks.last_mut() {
            if from - last.to <= JOIN_GAP {
                last.text.extend_from_slice(&a[last.to..from]);
                last.text.extend_from_slice(text);
                last.to = to;
                return;
            }
        }
        hunks.push(Hunk { from, to, text: text.to_vec() });
    };
    for (x, y, len) in runs {
        push(&mut hunks, pa, pb, x, y);
        pa = x + len;
        pb = y + len;
    }
    push(&mut hunks, pa, pb, ta.len(), tb.len());
    hunks
}

/// The runs the two have in common, (x, y, length), in order: Myers' diff. None when it would take
/// too long, as for two texts with nothing in common.
fn matches(a: &[&[u16]], b: &[&[u16]]) -> Option<Vec<(usize, usize, usize)>> {
    let n = a.len() as isize;
    let m = b.len() as isize;
    let most = n + m;
    let off = most + 1;
    let mut v = vec![0i32; (2 * most + 3) as usize];
    let mut trace: Vec<Vec<i32>> = Vec::new();
    let mut end: isize = -1;
    let mut d: isize = 0;
    while d <= most {
        if (d as usize) * ((n + m) as usize) > MAX_DIFF_WORK {
            return None;
        }
        let mut k = -d;
        while k <= d {
            let mut x = if k == -d || (k != d && v[(off + k - 1) as usize] < v[(off + k + 1) as usize]) {
                v[(off + k + 1) as usize] as isize
            } else {
                v[(off + k - 1) as usize] as isize + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[(off + k) as usize] = x as i32;
            if x >= n && y >= m {
                end = d;
                break;
            }
            k += 2;
        }
        trace.push(v[(off - d) as usize..(off + d + 1) as usize].to_vec());
        if end >= 0 {
            break;
        }
        d += 1;
    }
    let mut runs: Vec<(usize, usize, usize)> = Vec::new();
    let mut x = n;
    let mut y = m;
    let mut d = end;
    while d > 0 {
        let prev = &trace[(d - 1) as usize];
        let k = x - y;
        let down = k == -d || (k != d && prev[(k - 1 + d - 1) as usize] < prev[(k + 1 + d - 1) as usize]);
        let pk = if down { k + 1 } else { k - 1 };
        let px = prev[(pk + d - 1) as usize] as isize;
        let py = px - pk;
        let sx = if down { px } else { px + 1 };
        let sy = if down { py + 1 } else { py };
        if x > sx {
            runs.push((sx as usize, sy as usize, (x - sx) as usize));
        }
        x = px;
        y = py;
        d -= 1;
    }
    if x > 0 {
        runs.push((0, 0, x as usize));
    }
    runs.reverse();
    Some(runs)
}

/// The text with the hunks put in. None when they do not fit it.
pub fn apply_hunks(base: &[u16], hunks: &[Hunk]) -> Option<U16> {
    let mut out = Vec::with_capacity(base.len());
    let mut pos = 0;
    for h in hunks {
        if h.from < pos || h.to < h.from || h.to > base.len() {
            return None;
        }
        out.extend_from_slice(&base[pos..h.from]);
        out.extend_from_slice(&h.text);
        pos = h.to;
    }
    out.extend_from_slice(&base[pos..]);
    Some(out)
}

/// Hunks as they came over the wire, or None when they are not hunks for a text this long.
pub fn clean_hunks(raw: &Value, length: usize, most: usize) -> Option<Vec<Hunk>> {
    let items = raw.as_array()?;
    if items.len() > most {
        return None;
    }
    let mut out = Vec::with_capacity(items.len());
    let mut pos = 0usize;
    let whole = |v: &Value| -> Option<f64> {
        let n = v.as_f64()?;
        if v.is_number() && n.fract() == 0.0 {
            Some(n)
        } else {
            None
        }
    };
    for h in items {
        let h = h.as_array()?;
        if h.len() != 3 {
            return None;
        }
        let from = whole(&h[0])?;
        let to = whole(&h[1])?;
        let text = h[2].as_str()?;
        if from < pos as f64 || to < from || to > length as f64 {
            return None;
        }
        out.push(Hunk { from: from as usize, to: to as usize, text: u16s(text) });
        pos = to as usize;
    }
    Some(out)
}

pub fn hunks_json(hunks: &[Hunk]) -> Value {
    Value::Array(hunks.iter().map(|h| json!([h.from, h.to, text_of(&h.text)])).collect())
}

/// Both changes to base in one text: `ours` was there first, `theirs` came after it. Changes in
/// different places both go in. Where they meet, what either took out stays out, and what either
/// wrote goes in, ours first, so nobody's typing is lost. The same three texts always give the
/// same result, on every device.
pub fn merge_text(base: &[u16], ours: &[u16], theirs: &[u16]) -> U16 {
    if ours == theirs || theirs == base {
        return ours.to_vec();
    }
    if ours == base {
        return theirs.to_vec();
    }
    let mut all: Vec<(Hunk, u8)> = diff_text(base, ours).into_iter().map(|h| (h, 0u8)).collect();
    all.extend(diff_text(base, theirs).into_iter().map(|h| (h, 1u8)));
    all.sort_by(|x, y| {
        x.0.from
            .cmp(&y.0.from)
            .then((x.0.to - x.0.from).cmp(&(y.0.to - y.0.from)))
            .then(x.1.cmp(&y.1))
    });
    let mut out: U16 = Vec::new();
    let mut pos = 0;
    let mut i = 0;
    while i < all.len() {
        let mut group = vec![&all[i]];
        let from = all[i].0.from;
        let mut to = all[i].0.to;
        i += 1;
        while i < all.len() {
            let f = all[i].0.from;
            let t = all[i].0.to;
            // Overlapping, or both writing at the very same place.
            if !(f < to || (f == to && from == to && f == t)) {
                break;
            }
            group.push(&all[i]);
            to = to.max(t);
            i += 1;
        }
        out.extend_from_slice(&base[pos..from]);
        pos = to;
        let mine: Vec<&Hunk> = group.iter().filter(|g| g.1 == 0).map(|g| &g.0).collect();
        let yours: Vec<&Hunk> = group.iter().filter(|g| g.1 == 1).map(|g| &g.0).collect();
        let a = region(base, from, to, &mine);
        if yours.is_empty() {
            out.extend(a);
            continue;
        }
        let b = region(base, from, to, &yours);
        if mine.is_empty() || a == b {
            out.extend(b);
            continue;
        }
        let both: Vec<&Hunk> = mine.iter().chain(yours.iter()).copied().collect();
        out.extend(union(base, from, to, &both));
    }
    out.extend_from_slice(&base[pos..]);
    out
}

fn region(base: &[u16], from: usize, to: usize, hunks: &[&Hunk]) -> U16 {
    let mut out = Vec::new();
    let mut pos = from;
    for h in hunks {
        out.extend_from_slice(&base[pos..h.from]);
        out.extend_from_slice(&h.text);
        pos = h.to;
    }
    out.extend_from_slice(&base[pos..to]);
    out
}

/// base[from..to] with what any hunk took out gone, and what each wrote at its start.
fn union(base: &[u16], from: usize, to: usize, hunks: &[&Hunk]) -> U16 {
    let mut gone = vec![false; to - from];
    for h in hunks {
        for g in &mut gone[h.from - from..h.to - from] {
            *g = true;
        }
    }
    let mut out = Vec::new();
    for p in from..=to {
        for h in hunks {
            if h.from == p {
                out.extend_from_slice(&h.text);
            }
        }
        if p < to && !gone[p - from] {
            out.push(base[p]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merged(base: &str, ours: &str, theirs: &str) -> String {
        text_of(&merge_text(&u16s(base), &u16s(ours), &u16s(theirs)))
    }

    #[test]
    fn a_diff_applies_back() {
        for (a, b) in [("hello world", "hello brave new world"), ("abc", ""), ("", "abc"), ("a😀b", "a😁b"), ("the quick fox", "a quick red fox jumps")] {
            let hunks = diff_text(&u16s(a), &u16s(b));
            assert_eq!(text_of(&apply_hunks(&u16s(a), &hunks).unwrap()), b, "{a} -> {b}");
        }
    }

    #[test]
    fn both_keep_what_they_wrote() {
        assert_eq!(merged("one two three", "one 2 three", "one two 3"), "one 2 3");
        assert_eq!(merged("abc", "abcX", "abcY"), "abcXY");
        assert_eq!(merged("abc", "abc", "abd"), "abd");
        assert_eq!(merged("abc", "abd", "abc"), "abd");
    }

    #[test]
    fn hunks_are_checked() {
        assert!(clean_hunks(&json!([[0, 1, "x"]]), 3, 10).is_some());
        assert!(clean_hunks(&json!([[2, 1, "x"]]), 3, 10).is_none());
        assert!(clean_hunks(&json!([[0, 9, "x"]]), 3, 10).is_none());
        assert!(clean_hunks(&json!([[0.5, 1, "x"]]), 3, 10).is_none());
    }
}
