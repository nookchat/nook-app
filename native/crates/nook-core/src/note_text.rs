//! The text of each note, folded from its changes.
//!
//! One change is `text`, the whole text, or `edits`, hunks against the version `base`. A change
//! made from a version that is no longer the newest is merged with what came between, so two
//! people writing at once both keep what they wrote. A whole text with no base, as older apps
//! write, takes the place of what was there.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use serde_json::Value;

use crate::text_merge::{apply_hunks, clean_hunks, merge_text, u16s, U16};

#[derive(Debug, Clone)]
pub struct TextStep {
    pub id: String,
    pub base: Option<String>,
    pub text: Option<String>,
    pub edits: Option<Value>,
}

/// The newest versions kept, for changes made from one of them.
const KEEP: usize = 32;
const MOST_HUNKS: usize = 2000;

#[derive(Default)]
struct Chain {
    ids: Vec<String>,
    version: String,
    text: U16,
    /// The texts of recent versions, oldest first.
    kept: IndexMap<String, U16>,
}

/// The fold of the steps so far is kept, so a step added at the end costs one step, not the whole
/// history. A step that lands before the end, or a base older than the versions kept, folds the
/// note again from its first step.
pub struct NoteTexts {
    chains: HashMap<String, Chain>,
    /// The longest a text may be, in UTF-16 units.
    most: usize,
}

impl NoteTexts {
    pub fn new(most: usize) -> Self {
        Self { chains: HashMap::new(), most }
    }

    /// The text and the version it is at: the id of the last step that changed it, or ''.
    pub fn fold(&mut self, note: &str, steps: &[TextStep]) -> (String, String) {
        let had = self.chains.remove(note);
        let mut chain = had.filter(|c| extends(&c.ids, steps));
        if let Some(mut c) = chain.take() {
            let mut ok = true;
            for step in &steps[c.ids.len()..] {
                if !self.step(&mut c, step, None, None) {
                    ok = false;
                    break;
                }
            }
            if ok {
                chain = Some(c);
            }
        }
        let chain = chain.unwrap_or_else(|| self.full(steps));
        let out = (String::from_utf16_lossy(&chain.text), chain.version.clone());
        self.chains.insert(note.to_string(), chain);
        out
    }

    /// Forgets the notes that are not in this list.
    pub fn keep_only(&mut self, notes: &HashSet<String>) {
        self.chains.retain(|id, _| notes.contains(id));
    }

    fn full(&self, steps: &[TextStep]) -> Chain {
        // Every base a step names, so the versions they need are there however old.
        let needed: HashSet<String> = steps.iter().filter_map(|s| s.base.clone()).filter(|b| !b.is_empty()).collect();
        let mut chain = Chain::default();
        let mut older: HashMap<String, U16> = HashMap::new();
        for s in steps {
            self.step(&mut chain, s, Some(&mut older), Some(&needed));
        }
        chain
    }

    /// Folds one step in. False when its base is a version no longer kept: then only the whole
    /// fold can tell what it changed.
    fn step(&self, chain: &mut Chain, s: &TextStep, older: Option<&mut HashMap<String, U16>>, needed: Option<&HashSet<String>>) -> bool {
        chain.ids.push(s.id.clone());
        let named = s.base.as_deref().filter(|b| !b.is_empty());
        let base: Option<U16> = named.and_then(|b| {
            if b == chain.version {
                Some(chain.text.clone())
            } else {
                chain.kept.get(b).cloned().or_else(|| older.as_ref().and_then(|o| o.get(b).cloned()))
            }
        });
        if let Some(b) = named {
            if base.is_none() && older.is_none() && chain.ids.iter().any(|id| id == b) {
                return false;
            }
        }
        let mut next: Option<U16> = None;
        if let Some(edits) = &s.edits {
            let Some(base) = &base else { return true };
            next = clean_hunks(edits, base.len(), MOST_HUNKS).and_then(|hunks| apply_hunks(base, &hunks));
        } else if let Some(text) = &s.text {
            next = Some(u16s(text));
        }
        let Some(mut next) = next else { return true };
        if let Some(base) = &base {
            if named != Some(chain.version.as_str()) {
                next = merge_text(base, &chain.text, &next);
            }
        }
        next.truncate(self.most);
        chain.version = s.id.clone();
        chain.text = next;
        chain.kept.insert(s.id.clone(), chain.text.clone());
        if chain.kept.len() > KEEP {
            if let Some((oldest, text)) = chain.kept.shift_remove_index(0) {
                if let (Some(older), Some(needed)) = (older, needed) {
                    if needed.contains(&oldest) {
                        older.insert(oldest, text);
                    }
                }
            }
        }
        true
    }
}

fn extends(ids: &[String], steps: &[TextStep]) -> bool {
    ids.len() <= steps.len() && ids.iter().zip(steps).all(|(id, step)| *id == step.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_merge::{diff_text, hunks_json};

    fn whole(id: &str, text: &str) -> TextStep {
        TextStep { id: id.into(), base: None, text: Some(text.into()), edits: None }
    }

    fn edit(id: &str, base: &str, was: &str, now: &str) -> TextStep {
        TextStep { id: id.into(), base: Some(base.into()), text: None, edits: Some(hunks_json(&diff_text(&u16s(was), &u16s(now)))) }
    }

    #[test]
    fn two_edits_from_one_version_both_stand() {
        let mut texts = NoteTexts::new(46_000);
        let steps = vec![whole("a", "one two three"), edit("b", "a", "one two three", "one 2 three"), edit("c", "a", "one two three", "one two 3")];
        assert_eq!(texts.fold("n", &steps), ("one 2 3".to_string(), "c".to_string()));
        // The same answer when the steps come one at a time.
        let mut slow = NoteTexts::new(46_000);
        slow.fold("n", &steps[..1]);
        slow.fold("n", &steps[..2]);
        assert_eq!(slow.fold("n", &steps), ("one 2 3".to_string(), "c".to_string()));
    }
}
