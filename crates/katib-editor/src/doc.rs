use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation as _;

/// The edited text, its selection, and the IME composition range, in UTF-8 bytes.
#[derive(Clone, Debug, Default)]
pub struct Document {
    text: String,
    /// `anchor..head` may run backwards; `head` is where the caret is drawn.
    anchor: usize,
    head: usize,
    marked: Option<Range<usize>>,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    /// Whether the next edit may merge into the last undo step.
    open_group: bool,
}

/// One undo step: `old` at `at` became `new`, with the selection before and after.
#[derive(Clone, Debug)]
struct Edit {
    at: usize,
    old: String,
    new: String,
    before: (usize, usize),
    after: (usize, usize),
}

/// Undo history is cut to this many steps.
const UNDO_LIMIT: usize = 1000;

impl Document {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn head(&self) -> usize {
        self.head
    }

    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_reversed(&self) -> bool {
        self.head < self.anchor
    }

    pub fn marked(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    /// Replace the whole text, as on a reload; clears the history.
    pub fn set_text(&mut self, text: impl Into<String>, head: usize) {
        self.text = text.into();
        self.marked = None;
        self.undo.clear();
        self.redo.clear();
        self.open_group = false;
        self.move_to(head, false);
    }

    /// Replace the whole text as one undo step, keeping earlier history (a
    /// switch back from raw mode). Only the changed middle is recorded.
    pub fn replace_all(&mut self, text: &str, head: usize) {
        if text != self.text {
            let (old, new) = (self.text.as_bytes(), text.as_bytes());
            let mut pre = old.iter().zip(new).take_while(|(a, b)| a == b).count();
            while !self.text.is_char_boundary(pre) || !text.is_char_boundary(pre) {
                pre -= 1;
            }
            let room = (old.len() - pre).min(new.len() - pre);
            let mut suf = old
                .iter()
                .rev()
                .zip(new.iter().rev())
                .take(room)
                .take_while(|(a, b)| a == b)
                .count();
            while !self.text.is_char_boundary(old.len() - suf)
                || !text.is_char_boundary(new.len() - suf)
            {
                suf -= 1;
            }
            let end = old.len() - suf;
            self.seal();
            self.replace(Some(pre..end), &text[pre..new.len() - suf]);
            self.seal();
        }
        self.move_to(head, false);
    }

    /// End the current undo step, so the next edit starts a new one.
    pub fn seal(&mut self) {
        self.open_group = false;
    }

    pub fn undo(&mut self) -> bool {
        let Some(edit) = self.undo.pop() else {
            return false;
        };
        self.text
            .replace_range(edit.at..edit.at + edit.new.len(), &edit.old);
        (self.anchor, self.head) = edit.before;
        self.marked = None;
        self.open_group = false;
        self.redo.push(edit);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(edit) = self.redo.pop() else {
            return false;
        };
        self.text
            .replace_range(edit.at..edit.at + edit.old.len(), &edit.new);
        (self.anchor, self.head) = edit.after;
        self.marked = None;
        self.open_group = false;
        self.undo.push(edit);
        true
    }

    /// Apply one edit and record it, merging typing, deleting and IME
    /// composition into the open step.
    fn splice(&mut self, range: Range<usize>, new: &str) {
        let before = (self.anchor, self.head);
        let old = self.text[range.clone()].to_owned();
        self.text.replace_range(range.clone(), new);
        self.redo.clear();
        let edit = Edit {
            at: range.start,
            old,
            new: new.to_owned(),
            before,
            after: before,
        };
        if self.open_group
            && let Some(last) = self.undo.last_mut()
            && merge(last, &edit)
        {
            return;
        }
        self.undo.push(edit);
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.open_group = true;
    }

    /// Record the selection after the last edit, for redo.
    fn settle(&mut self) {
        if let Some(last) = self.undo.last_mut() {
            last.after = (self.anchor, self.head);
        }
    }

    /// Move the caret; with `extend`, keep the anchor and select up to it.
    pub fn move_to(&mut self, offset: usize, extend: bool) {
        self.head = self.clamp(offset);
        if !extend {
            self.anchor = self.head;
        }
    }

    pub fn select(&mut self, range: Range<usize>, reversed: bool) {
        let (start, end) = (self.clamp(range.start), self.clamp(range.end));
        (self.anchor, self.head) = if reversed { (end, start) } else { (start, end) };
    }

    /// Replace `range` (default: the composition, else the selection) and put the caret after it.
    pub fn replace(&mut self, range: Option<Range<usize>>, new: &str) {
        let range = self.edit_range(range);
        self.splice(range.clone(), new);
        self.move_to(range.start + new.len(), false);
        self.marked = None;
        self.settle();
    }

    /// Replace as [`Self::replace`] and mark the new text as an IME composition.
    /// `selected` is relative to the new text, in bytes.
    pub fn replace_and_mark(
        &mut self,
        range: Option<Range<usize>>,
        new: &str,
        selected: Option<Range<usize>>,
    ) {
        let range = self.edit_range(range);
        self.splice(range.clone(), new);
        let start = range.start;
        self.marked = (!new.is_empty()).then(|| start..start + new.len());
        match selected {
            Some(sel) => self.select(
                start + sel.start.min(new.len())..start + sel.end.min(new.len()),
                false,
            ),
            None => self.move_to(start + new.len(), false),
        }
        self.settle();
    }

    pub fn unmark(&mut self) {
        self.marked = None;
    }

    /// Delete the selection, or the grapheme before the caret.
    pub fn backspace(&mut self) {
        let range = match self.selection() {
            r if r.is_empty() => self.prev_boundary(self.head)..self.head,
            r => r,
        };
        self.replace(Some(range), "");
    }

    /// Delete the selection, or the grapheme after the caret.
    pub fn delete(&mut self) {
        let range = match self.selection() {
            r if r.is_empty() => self.head..self.next_boundary(self.head),
            r => r,
        };
        self.replace(Some(range), "");
    }

    pub fn prev_boundary(&self, offset: usize) -> usize {
        self.text[..offset]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    pub fn next_boundary(&self, offset: usize) -> usize {
        self.text[offset..]
            .graphemes(true)
            .next()
            .map_or(self.text.len(), |g| offset + g.len())
    }

    /// Delete the selection, or back to the start of the word before the caret.
    pub fn delete_word_back(&mut self) {
        let range = match self.selection() {
            r if r.is_empty() => self.prev_word(self.head)..self.head,
            r => r,
        };
        self.replace(Some(range), "");
    }

    /// Delete the selection, or on to the end of the word after the caret.
    pub fn delete_word_forward(&mut self) {
        let range = match self.selection() {
            r if r.is_empty() => self.head..self.next_word(self.head),
            r => r,
        };
        self.replace(Some(range), "");
    }

    /// Break the line. In a list item, start the next item; in an empty item, end the list by
    /// removing its marker. Not inside a code fence, where `- ` is code.
    pub fn enter(&mut self) {
        let range = self.edit_range(None);
        let line = self.line_start(range.start);
        let end = self.line_end(range.start);
        let prefix = (!self.in_code_fence(line))
            .then(|| list_prefix(&self.text[line..end]))
            .flatten()
            .filter(|(len, _)| range.start >= line + len);
        match prefix {
            Some((len, _)) if range.is_empty() && self.text[line + len..end].trim().is_empty() => {
                self.replace(Some(line..end), "")
            }
            Some((_, next)) => self.replace(Some(range), &format!("\n{next}")),
            None => self.replace(Some(range), "\n"),
        }
    }

    /// Whether line start `line` is inside a fenced code block.
    fn in_code_fence(&self, line: usize) -> bool {
        let fences = self.text[..line]
            .lines()
            .filter(|l| {
                let l = l.trim_start();
                l.starts_with("```") || l.starts_with("~~~")
            })
            .count();
        fences % 2 == 1
    }

    /// The start of the word before `offset`, past any spaces and punctuation.
    pub fn prev_word(&self, offset: usize) -> usize {
        self.text[..offset]
            .split_word_bound_indices()
            .rev()
            .find(|(_, w)| is_word(w))
            .map_or(0, |(i, _)| i)
    }

    /// The end of the word after `offset`, past any spaces and punctuation.
    pub fn next_word(&self, offset: usize) -> usize {
        self.text[offset..]
            .split_word_bound_indices()
            .find(|(_, w)| is_word(w))
            .map_or(self.text.len(), |(i, w)| offset + i + w.len())
    }

    /// The word, or run of spaces or punctuation, at `offset`, for a double-click. At a word's
    /// end the word wins over what follows it.
    pub fn word_at(&self, offset: usize) -> Range<usize> {
        let mut prev: Option<(Range<usize>, bool)> = None;
        for (i, w) in self.text.split_word_bound_indices() {
            let r = i..i + w.len();
            if offset < r.end {
                return match prev {
                    Some((p, true)) if offset == r.start && !is_word(w) => p,
                    _ => r,
                };
            }
            prev = Some((r, is_word(w)));
        }
        prev.map_or(0..0, |(r, _)| r)
    }

    /// Every match of `query`, ignoring case, in order and not overlapping.
    pub fn find(&self, query: &str) -> Vec<Range<usize>> {
        let query: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
        let mut out = Vec::new();
        if query.is_empty() {
            return out;
        }
        let mut at = 0;
        while let Some(c) = self.text[at..].chars().next() {
            match match_at(&self.text[at..], &query) {
                Some(len) => {
                    out.push(at..at + len);
                    at += len;
                }
                None => at += c.len_utf8(),
            }
        }
        out
    }

    pub fn line_start(&self, offset: usize) -> usize {
        self.text[..offset].rfind('\n').map_or(0, |i| i + 1)
    }

    pub fn line_end(&self, offset: usize) -> usize {
        self.text[offset..]
            .find('\n')
            .map_or(self.text.len(), |i| offset + i)
    }

    pub fn to_utf16(&self, offset: usize) -> usize {
        self.text[..self.clamp(offset)].encode_utf16().count()
    }

    pub fn from_utf16(&self, offset: usize) -> usize {
        let mut units = 0;
        for (i, c) in self.text.char_indices() {
            if units >= offset {
                return i;
            }
            units += c.len_utf16();
        }
        self.text.len()
    }

    pub fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.to_utf16(r.start)..self.to_utf16(r.end)
    }

    pub fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.from_utf16(r.start)..self.from_utf16(r.end)
    }

    fn edit_range(&self, range: Option<Range<usize>>) -> Range<usize> {
        let r = range
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection());
        self.clamp(r.start)..self.clamp(r.end.max(r.start))
    }

    /// Clamp to the text and down to a char boundary, so no edit splits a code point.
    fn clamp(&self, mut offset: usize) -> usize {
        offset = offset.min(self.text.len());
        while !self.text.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    }
}

/// The byte length of the start of `text` that lowercases to `query`, if one does. Compared by
/// lowercased chars, so offsets stay in `text`'s bytes even where case changes a char's length.
fn match_at(text: &str, query: &[char]) -> Option<usize> {
    let mut want = query.iter();
    for (i, c) in text.char_indices() {
        for l in c.to_lowercase() {
            if want.next() != Some(&l) {
                return None;
            }
        }
        if want.len() == 0 {
            return Some(i + c.len_utf8());
        }
    }
    None
}

fn is_word(segment: &str) -> bool {
    segment.chars().any(char::is_alphanumeric)
}

/// A list item's markup at the start of `line`: its length, and the markup the next item
/// starts with. Bullets repeat, numbers count up, a task box comes back unticked.
fn list_prefix(line: &str) -> Option<(usize, String)> {
    let spaces = |s: &str| s.len() - s.trim_start_matches([' ', '\t']).len();
    let indent = spaces(line);
    let rest = &line[indent..];
    let (marker, next) = match rest.chars().next()? {
        c @ ('-' | '*' | '+') => (1, c.to_string()),
        _ => {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            // CommonMark caps an ordered marker at 9 digits.
            if !(1..=9).contains(&digits) {
                return None;
            }
            let delim = rest[digits..]
                .chars()
                .next()
                .filter(|c| matches!(c, '.' | ')'))?;
            let n: u64 = rest[..digits].parse().ok()?;
            (digits + 1, format!("{}{delim}", n + 1))
        }
    };
    // A marker needs a space after it: `-x`, `**bold**` and `---` are not items.
    let gap = spaces(&rest[marker..]);
    if gap == 0 {
        return None;
    }
    let mut len = indent + marker + gap;
    let mut next = format!("{}{next}{}", &line[..indent], &rest[marker..marker + gap]);
    let body = &line[len..];
    if ["[ ]", "[x]", "[X]"].iter().any(|b| body.starts_with(b)) {
        let gap = spaces(&body[3..]);
        if gap > 0 || body.len() == 3 {
            len += 3 + gap;
            next.push_str("[ ] ");
        }
    }
    Some((len, next))
}

/// Merge `next` into `last` when it continues it: typing on, deleting
/// backwards or forwards from the same place, or replacing an IME composition.
/// Typing whitespace after a word ends the step, so undo goes a word at a time.
fn merge(last: &mut Edit, next: &Edit) -> bool {
    let typing = last.old.is_empty()
        && next.old.is_empty()
        && next.at == last.at + last.new.len()
        && !(next.new.starts_with(char::is_whitespace) && !last.new.ends_with(char::is_whitespace));
    let back = last.new.is_empty() && next.new.is_empty() && next.at + next.old.len() == last.at;
    let forward = last.new.is_empty() && next.new.is_empty() && next.at == last.at;
    let compose = next.at == last.at && next.old == last.new;
    if typing {
        last.new.push_str(&next.new);
    } else if back {
        last.at = next.at;
        last.old.insert_str(0, &next.old);
    } else if forward {
        last.old.push_str(&next.old);
    } else if compose {
        last.new.clone_from(&next.new);
    } else {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_replaces_selection() {
        let mut d = Document::new("hello world");
        d.select(0..5, false);
        d.replace(None, "bye");
        assert_eq!(d.text(), "bye world");
        assert_eq!(d.selection(), 3..3);
    }

    #[test]
    fn backspace_and_delete_take_whole_graphemes() {
        let mut d = Document::new("ae\u{301}x");
        d.move_to(4, false);
        d.backspace();
        assert_eq!(d.text(), "ax");
        d.move_to(0, false);
        d.delete();
        assert_eq!(d.text(), "x");
        d.backspace();
        assert_eq!(d.text(), "x");
    }

    #[test]
    fn ime_composition_replaces_itself_then_commits() {
        let mut d = Document::new("a");
        d.move_to(1, false);
        d.replace_and_mark(None, "k", None);
        d.replace_and_mark(None, "\u{304b}", None);
        assert_eq!(d.text(), "a\u{304b}");
        assert_eq!(d.marked(), Some(1..4));
        d.replace(None, "\u{6f22}");
        assert_eq!(d.text(), "a\u{6f22}");
        assert_eq!(d.marked(), None);
        assert_eq!(d.head(), 4);
    }

    #[test]
    fn utf16_round_trip() {
        let d = Document::new("a\u{1F600}b\u{e9}");
        assert_eq!(d.to_utf16(5), 3);
        assert_eq!(d.from_utf16(3), 5);
        for offset in [0, 1, 5, 6, 8] {
            assert_eq!(d.from_utf16(d.to_utf16(offset)), offset);
        }
    }

    #[test]
    fn offsets_inside_a_code_point_are_clamped() {
        let mut d = Document::new("\u{e9}");
        d.move_to(1, false);
        assert_eq!(d.head(), 0);
        // A range that starts inside a code point widens to include it.
        d.replace(Some(1..2), "x");
        assert_eq!(d.text(), "x");
    }

    #[test]
    fn reversed_selection() {
        let mut d = Document::new("abcdef");
        d.move_to(4, false);
        d.move_to(1, true);
        assert_eq!(d.selection(), 1..4);
        assert!(d.is_reversed());
        assert_eq!(d.head(), 1);
    }

    #[test]
    fn lines() {
        let d = Document::new("ab\ncd\n");
        assert_eq!((d.line_start(4), d.line_end(4)), (3, 5));
        assert_eq!((d.line_start(6), d.line_end(6)), (6, 6));
    }

    fn typed(d: &mut Document, s: &str) {
        for c in s.chars() {
            d.replace(None, &c.to_string());
        }
    }

    #[test]
    fn undo_goes_a_word_at_a_time() {
        let mut d = Document::new("");
        typed(&mut d, "one two");
        assert!(d.undo());
        assert_eq!(d.text(), "one");
        assert!(d.undo());
        assert_eq!(d.text(), "");
        assert!(!d.undo());
        assert!(d.redo());
        assert!(d.redo());
        assert_eq!(d.text(), "one two");
        assert_eq!(d.head(), 7);
    }

    #[test]
    fn a_caret_move_seals_the_step() {
        let mut d = Document::new("");
        typed(&mut d, "ab");
        d.seal();
        typed(&mut d, "cd");
        d.undo();
        assert_eq!(d.text(), "ab");
    }

    #[test]
    fn backspaces_merge_and_restore_the_selection() {
        let mut d = Document::new("hello");
        d.move_to(5, false);
        d.backspace();
        d.backspace();
        assert_eq!(d.text(), "hel");
        d.undo();
        assert_eq!(d.text(), "hello");
        assert_eq!(d.selection(), 5..5);
        d.select(1..4, false);
        d.replace(None, "");
        d.undo();
        assert_eq!((d.text(), d.selection()), ("hello", 1..4));
    }

    #[test]
    fn an_ime_composition_is_one_step() {
        let mut d = Document::new("a");
        d.move_to(1, false);
        d.replace_and_mark(None, "k", None);
        d.replace_and_mark(None, "\u{304b}", None);
        d.replace(None, "\u{6f22}");
        assert_eq!(d.text(), "a\u{6f22}");
        d.undo();
        assert_eq!(d.text(), "a");
    }

    #[test]
    fn an_edit_after_undo_drops_redo() {
        let mut d = Document::new("");
        typed(&mut d, "a");
        d.undo();
        typed(&mut d, "b");
        assert!(!d.redo());
        assert_eq!(d.text(), "b");
    }

    /// A document from `text` with the caret at its `|`, which is removed.
    fn at(text: &str) -> Document {
        let head = text.find('|').expect("a caret");
        let mut d = Document::new(text.replacen('|', "", 1));
        d.move_to(head, false);
        d
    }

    /// The text with `|` at the caret.
    fn shown(d: &Document) -> String {
        let mut s = d.text().to_owned();
        s.insert(d.head(), '|');
        s
    }

    fn entered(text: &str) -> String {
        let mut d = at(text);
        d.enter();
        shown(&d)
    }

    #[test]
    fn enter_continues_a_list() {
        assert_eq!(entered("- one|"), "- one\n- |");
        assert_eq!(entered("  * one|"), "  * one\n  * |");
        assert_eq!(entered("9. nine|"), "9. nine\n10. |");
        assert_eq!(entered("1) a|"), "1) a\n2) |");
        assert_eq!(entered("- [x] done|"), "- [x] done\n- [ ] |");
        // Mid-item, the rest of the line becomes the next item.
        assert_eq!(entered("- one| two"), "- one\n- | two");
    }

    #[test]
    fn enter_in_an_empty_item_ends_the_list() {
        assert_eq!(entered("- a\n- |"), "- a\n|");
        assert_eq!(entered("- a\n  - [ ] |"), "- a\n|");
        assert_eq!(entered("1. a\n2. |"), "1. a\n|");
        // A box with no space after it is still an empty item.
        assert_eq!(entered("- [ ]|"), "|");
    }

    #[test]
    fn enter_outside_an_item_breaks_the_line() {
        assert_eq!(entered("plain|"), "plain\n|");
        assert_eq!(entered("-|x"), "-\n|x");
        assert_eq!(entered("**bold**|"), "**bold**\n|");
        assert_eq!(entered("---|"), "---\n|");
        // Before the marker's end, Enter does not make an item.
        assert_eq!(entered("-| one"), "-\n| one");
        assert_eq!(entered("1234567890. x|"), "1234567890. x\n|");
        assert_eq!(entered("```\n- code|\n```"), "```\n- code\n|\n```");
        assert_eq!(entered("```\n```\n- a|"), "```\n```\n- a\n- |");
    }

    #[test]
    fn enter_replaces_the_selection_and_is_one_undo_step() {
        let mut d = Document::new("- one two");
        d.select(5..9, false);
        d.enter();
        assert_eq!(shown(&d), "- one\n- |");
        d.undo();
        assert_eq!(d.text(), "- one two");
    }

    #[test]
    fn words_skip_spaces_and_punctuation() {
        let d = Document::new("one, two  three");
        assert_eq!(d.next_word(0), 3);
        assert_eq!(d.next_word(3), 8);
        assert_eq!(d.next_word(9), 15);
        assert_eq!(d.next_word(15), 15);
        assert_eq!(d.prev_word(15), 10);
        assert_eq!(d.prev_word(10), 5);
        assert_eq!(d.prev_word(6), 5);
        assert_eq!(d.prev_word(4), 0);
        assert_eq!(d.prev_word(0), 0);
        // An apostrophe stays inside a word; other scripts are words too.
        let d = Document::new("don't caf\u{e9}");
        assert_eq!(d.next_word(0), 5);
        assert_eq!(d.next_word(5), 11);
    }

    #[test]
    fn delete_word_takes_one_word_or_the_selection() {
        let mut d = at("one two|");
        d.delete_word_back();
        assert_eq!(shown(&d), "one |");
        d.delete_word_back();
        assert_eq!(shown(&d), "|");
        // Two deletions back are one undo step.
        d.undo();
        assert_eq!(d.text(), "one two");
        let mut d = at("|one two");
        d.delete_word_forward();
        assert_eq!(shown(&d), "| two");
        let mut d = Document::new("one two");
        d.select(1..5, false);
        d.delete_word_back();
        assert_eq!(shown(&d), "o|wo");
    }

    #[test]
    // One match is a one-element list of ranges, not a range to expand.
    #[allow(clippy::single_range_in_vec_init)]
    fn find_ignores_case_and_keeps_byte_offsets() {
        let d = Document::new("Note, note, NOTE");
        assert_eq!(d.find("note"), [0..4, 6..10, 12..16]);
        assert_eq!(d.find("aa"), Vec::<Range<usize>>::new());
        assert_eq!(d.find(""), Vec::<Range<usize>>::new());
        // Matches do not overlap.
        assert_eq!(Document::new("aaa").find("aa"), [0..2]);
        // Offsets are the text's: a 2-byte char before the match, and one in it.
        assert_eq!(Document::new("\u{e9}t\u{c9}").find("t\u{e9}"), [2..5]);
        // A query cut inside a char's lowercase form does not match it.
        assert_eq!(
            Document::new("\u{130}").find("i"),
            Vec::<Range<usize>>::new()
        );
    }

    #[test]
    fn a_double_click_takes_the_word() {
        let d = Document::new("one two, three");
        assert_eq!(d.word_at(1), 0..3);
        assert_eq!(d.word_at(0), 0..3);
        // At a word's end, the word rather than the space after it.
        assert_eq!(d.word_at(3), 0..3);
        assert_eq!(d.word_at(7), 4..7);
        assert_eq!(d.word_at(8), 8..9);
        assert_eq!(d.word_at(14), 9..14);
        assert_eq!(Document::new("").word_at(0), 0..0);
    }

    #[test]
    fn replace_all_is_one_step_after_earlier_history() {
        let mut d = Document::new("");
        typed(&mut d, "caf\u{e9} one");
        d.replace_all("caf\u{e8} one two", 0);
        assert_eq!(d.head(), 0);
        assert!(d.undo());
        assert_eq!(d.text(), "caf\u{e9} one");
        assert!(d.undo());
        assert_eq!(d.text(), "caf\u{e9}");
        // Equal text records nothing.
        d.replace_all("caf\u{e9}", 1);
        assert!(d.undo());
        assert_eq!(d.text(), "");
    }
}
