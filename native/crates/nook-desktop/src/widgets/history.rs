//! What was changed in a text box, to take back and to do again. What others change in a shared
//! note meanwhile stays: the places here move along with it.

use std::ops::Range;

/// The most steps kept.
const MOST: usize = 500;

#[derive(Clone, Debug, PartialEq)]
struct Step {
    at: usize,
    removed: String,
    inserted: String,
    /// What was selected before, from where it was made to the cursor.
    before: (usize, usize),
}

#[derive(Default)]
pub struct History {
    done: Vec<Step>,
    undone: Vec<Step>,
    /// The next change is a step of its own.
    apart: bool,
}

/// A change to make to the text, and what is selected after it.
#[derive(Debug, PartialEq)]
pub struct Change {
    pub range: Range<usize>,
    pub text: String,
    pub select: (usize, usize),
}

impl History {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn can_undo(&self) -> bool {
        !self.done.is_empty()
    }

    /// The cursor moved by itself: what is typed next is a new step.
    pub fn pause(&mut self) {
        self.apart = true;
    }

    /// Takes down a change. `again` is one that writes over the last, as an accent being composed.
    pub fn add(&mut self, at: usize, removed: &str, inserted: &str, before: (usize, usize), again: bool) {
        if removed.is_empty() && inserted.is_empty() {
            return;
        }
        self.undone.clear();
        let apart = std::mem::take(&mut self.apart);
        if let Some(last) = self.done.last_mut() {
            if again && last.at == at && last.inserted == removed {
                last.inserted = inserted.to_string();
                return;
            }
            // Typing goes a word at a time, and so does rubbing out.
            let typed = last.removed.is_empty() && removed.is_empty() && last.at + last.inserted.len() == at;
            let new_word = last.inserted.ends_with(char::is_whitespace) && !inserted.starts_with(char::is_whitespace);
            if !apart && typed && !new_word && !inserted.contains('\n') && inserted.chars().count() == 1 {
                last.inserted.push_str(inserted);
                return;
            }
            let rubbed = last.inserted.is_empty() && inserted.is_empty() && removed.chars().count() == 1;
            let new_word = last.removed.starts_with(char::is_whitespace) && !removed.ends_with(char::is_whitespace);
            if !apart && rubbed && at + removed.len() == last.at && !new_word {
                last.removed.insert_str(0, removed);
                last.at = at;
                return;
            }
            if !apart && rubbed && at == last.at {
                last.removed.push_str(removed);
                return;
            }
        }
        self.done.push(Step { at, removed: removed.to_string(), inserted: inserted.to_string(), before });
        if self.done.len() > MOST {
            self.done.remove(0);
        }
    }

    pub fn undo(&mut self) -> Option<Change> {
        let step = self.done.pop()?;
        let change = Change { range: step.at..step.at + step.inserted.len(), text: step.removed.clone(), select: step.before };
        self.undone.push(step);
        self.apart = true;
        Some(change)
    }

    pub fn redo(&mut self) -> Option<Change> {
        let step = self.undone.pop()?;
        let end = step.at + step.inserted.len();
        let change = Change { range: step.at..step.at + step.removed.len(), text: step.inserted.clone(), select: (end, end) };
        self.done.push(step);
        self.apart = true;
        Some(change)
    }

    /// Somebody else replaced `range` with `added` bytes. Steps beside it move along; one that
    /// wrote what they changed, and those before it, cannot be taken back any more.
    pub fn others_changed(&mut self, mut range: Range<usize>, added: usize) {
        self.undone.clear();
        self.apart = true;
        let mut keep = self.done.len();
        while keep > 0 {
            let step = &mut self.done[keep - 1];
            let end = step.at + step.inserted.len();
            if range.start >= end {
                // After it. Further back in time the step was not made yet.
                range = range.start - step.inserted.len() + step.removed.len()..range.end - step.inserted.len() + step.removed.len();
            } else if range.end <= step.at {
                let moved = |o: usize| if o >= range.end { o - range.len() + added } else { o.min(range.start) };
                step.at = moved(step.at);
                step.before = (moved(step.before.0), moved(step.before.1));
            } else {
                break;
            }
            keep -= 1;
        }
        self.done.drain(..keep);
    }
}

/// The one part in which two texts differ: its bytes in the old, and what is there in the new.
pub fn difference<'a>(old: &str, new: &'a str) -> (Range<usize>, &'a str) {
    let start: usize = old.chars().zip(new.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    let end: usize = old[start..].chars().rev().zip(new[start..].chars().rev()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    (start..old.len() - end, &new[start..new.len() - end])
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Page(String, History);

    impl Page {
        fn put(&mut self, range: Range<usize>, text: &str) {
            let removed = self.0[range.clone()].to_string();
            self.1.add(range.start, &removed, text, (range.start, range.end), false);
            self.0.replace_range(range, text);
        }
        fn type_in(&mut self, text: &str) {
            for c in text.chars() {
                let end = self.0.len();
                self.put(end..end, &c.to_string());
            }
        }
        fn others(&mut self, new: &str) {
            let (range, added) = difference(&self.0, new);
            self.1.others_changed(range, added.len());
            self.0 = new.to_string();
        }
        fn undo(&mut self) -> bool {
            let Some(c) = self.1.undo() else { return false };
            self.0.replace_range(c.range, &c.text);
            true
        }
        fn redo(&mut self) -> bool {
            let Some(c) = self.1.redo() else { return false };
            self.0.replace_range(c.range, &c.text);
            true
        }
    }

    fn page(text: &str) -> Page {
        Page(text.into(), History::default())
    }

    #[test]
    fn typing_is_taken_back_a_word_at_a_time() {
        let mut p = page("");
        p.type_in("one two\nthree");
        p.undo();
        assert_eq!(p.0, "one two\n");
        p.undo();
        assert_eq!(p.0, "one two");
        p.undo();
        assert_eq!(p.0, "one ");
        p.redo();
        p.redo();
        p.redo();
        assert_eq!(p.0, "one two\nthree");
        assert!(!p.redo());
        while p.undo() {}
        assert_eq!(p.0, "");
    }

    #[test]
    fn rubbing_out_and_pasting_come_back() {
        let mut p = page("héllo");
        for _ in 0..3 {
            let last = p.0.char_indices().last().unwrap().0;
            p.put(last..p.0.len(), "");
        }
        assert_eq!(p.0, "hé");
        p.put(0..3, "a paste\nof two lines");
        p.undo();
        assert_eq!(p.0, "hé");
        p.undo();
        assert_eq!(p.0, "héllo");
    }

    #[test]
    fn a_move_of_the_cursor_starts_a_new_step() {
        let mut p = page("");
        p.type_in("ab");
        p.1.pause();
        p.type_in("cd");
        p.undo();
        assert_eq!(p.0, "ab");
    }

    #[test]
    fn composing_is_one_step() {
        let mut h = History::default();
        h.add(0, "", "n", (0, 0), false);
        h.add(0, "n", "に", (0, 1), true);
        assert_eq!(h.undo(), Some(Change { range: 0..3, text: String::new(), select: (0, 0) }));
        assert_eq!(h.undo(), None);
    }

    #[test]
    fn what_others_write_stays() {
        let mut p = page("top\nend");
        p.put(3..3, " mine");
        p.put(0..0, "# ");
        // One before it, one after, and one between the two.
        p.others("Hi\n# top mine\nend");
        p.others("Hi\n# top mine\nend, theirs");
        p.others("Hi\n# to!p mine\nend, theirs");
        p.undo();
        assert_eq!(p.0, "Hi\nto!p mine\nend, theirs");
        p.undo();
        assert_eq!(p.0, "Hi\nto!p\nend, theirs");
        assert!(!p.undo());
    }

    #[test]
    fn what_others_wrote_over_is_not_taken_back() {
        let mut p = page("a");
        p.put(1..1, "bcd");
        p.others("abXd");
        assert!(!p.undo());
        assert_eq!(p.0, "abXd");
    }

    #[test]
    fn the_difference_is_cut_at_letters() {
        assert_eq!(difference("aéb", "aèb"), (1..3, "è"));
        assert_eq!(difference("aa", "aaa"), (2..2, "a"));
        assert_eq!(difference("same", "same"), (4..4, ""));
        assert_eq!(difference("", "new"), (0..0, "new"));
    }
}
