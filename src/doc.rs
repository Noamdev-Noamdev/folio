//! Open documents and small text helpers (char/byte/line conversions, edit tracking).

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::spell::SpellLang;

static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A snippet placeholder that Tab jumps through (char ranges into the text).
#[derive(Clone, Debug, Default)]
pub struct SnippetSession {
    pub stops: Vec<Range<usize>>,
    pub current: usize,
}

pub struct Document {
    pub id: u64,
    /// Name shown (and suggested on save) for an untitled document.
    pub untitled_name: String,
    pub path: Option<PathBuf>,
    pub text: String,
    /// Text as of the last frame; used to compute edit deltas.
    prev_text: String,
    /// Text as last saved / loaded from disk.
    saved_text: String,
    /// Increments on every edit.
    pub version: u64,
    pub disk_mtime: Option<SystemTime>,
    /// Detected or chosen spell language. `None` = automatic.
    pub lang_override: Option<SpellLang>,
    /// Misspelled char ranges (kept in sync with edits by shifting).
    pub spell_errors: Vec<Range<usize>>,
    pub spell_version: u64,
    /// Char range to select on next frame.
    pub pending_select: Option<Range<usize>>,
    /// Scroll so that this char index is visible on the next frame.
    pub pending_scroll: Option<usize>,
    pub request_focus: bool,
    pub snippet: Option<SnippetSession>,
    /// Current cursor (char index), updated by the editor every frame.
    pub cursor: usize,
    pub selection: Range<usize>,
    pub external_change: bool,
    pub word_count: usize,
    /// Line (0-based) to highlight briefly, e.g. after a Ctrl+click in the PDF.
    pub flash_line: Option<(usize, std::time::Instant)>,
}

impl Document {
    pub fn new_untitled(text: String) -> Self {
        Self {
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            untitled_name: "untitled.tex".to_owned(),
            path: None,
            prev_text: text.clone(),
            saved_text: String::new(),
            text,
            version: 1,
            disk_mtime: None,
            lang_override: None,
            spell_errors: Vec::new(),
            spell_version: 0,
            pending_select: None,
            pending_scroll: None,
            request_focus: true,
            snippet: None,
            cursor: 0,
            selection: 0..0,
            external_change: false,
            word_count: 0,
            flash_line: None,
        }
    }

    pub fn open(path: &Path) -> std::io::Result<Self> {
        let bytes = std::fs::read(path)?;
        let text = decode(bytes);
        let mut d = Self::new_untitled(text.clone());
        d.saved_text = text;
        d.path = Some(path.to_path_buf());
        d.disk_mtime = mtime(path);
        d.request_focus = true;
        Ok(d)
    }

    pub fn save(&mut self) -> std::io::Result<()> {
        if let Some(p) = &self.path {
            std::fs::write(p, self.text.as_bytes())?;
            self.saved_text = self.text.clone();
            self.disk_mtime = mtime(p);
            self.external_change = false;
        }
        Ok(())
    }

    pub fn reload_from_disk(&mut self) -> std::io::Result<()> {
        if let Some(p) = self.path.clone() {
            let text = decode(std::fs::read(&p)?);
            self.text = text.clone();
            self.saved_text = text;
            self.disk_mtime = mtime(&p);
            self.external_change = false;
            self.after_edit();
        }
        Ok(())
    }

    pub fn is_dirty(&self) -> bool {
        self.path.is_none() && !self.text.is_empty() || self.text != self.saved_text
    }

    pub fn title(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.untitled_name.clone())
    }

    /// Call after the text may have changed. Returns true if it did.
    pub fn after_edit(&mut self) -> bool {
        if self.text == self.prev_text {
            return false;
        }
        let (start, removed, inserted) = edit_delta(&self.prev_text, &self.text);
        shift_ranges(&mut self.spell_errors, start, removed, inserted, true);
        if let Some(s) = &mut self.snippet {
            shift_ranges(&mut s.stops, start, removed, inserted, false);
        }
        self.prev_text = self.text.clone();
        self.version += 1;
        true
    }

    pub fn dir(&self) -> Option<PathBuf> {
        self.path.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf()))
    }

    /// Replace a char range and select/cursor the given char range afterwards.
    pub fn replace_chars(&mut self, range: Range<usize>, with: &str) {
        let b0 = char_to_byte(&self.text, range.start);
        let b1 = char_to_byte(&self.text, range.end);
        self.text.replace_range(b0..b1, with);
    }

    pub fn line_of_char(&self, ci: usize) -> usize {
        let b = char_to_byte(&self.text, ci);
        self.text[..b].bytes().filter(|&c| c == b'\n').count()
    }

    pub fn col_of_char(&self, ci: usize) -> usize {
        let b = char_to_byte(&self.text, ci);
        let ls = self.text[..b].rfind('\n').map_or(0, |i| i + 1);
        self.text[ls..b].chars().count()
    }

    /// Char index of the start of 0-based `line`.
    pub fn char_of_line(&self, line: usize) -> usize {
        let mut b = 0;
        for _ in 0..line {
            match self.text[b..].find('\n') {
                Some(i) => b += i + 1,
                None => break,
            }
        }
        byte_to_char(&self.text, b)
    }
}

pub fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).ok().and_then(|m| m.modified().ok())
}

fn decode(bytes: Vec<u8>) -> String {
    let bytes = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) { bytes[3..].to_vec() } else { bytes };
    match String::from_utf8(bytes) {
        Ok(s) => s.replace("\r\n", "\n"),
        // Fallback: Latin-1
        Err(e) => e.into_bytes().iter().map(|&b| b as char).collect::<String>().replace("\r\n", "\n"),
    }
}

pub fn char_to_byte(s: &str, ci: usize) -> usize {
    s.char_indices().nth(ci).map_or(s.len(), |(b, _)| b)
}

pub fn byte_to_char(s: &str, b: usize) -> usize {
    let b = b.min(s.len());
    s[..b].chars().count()
}

/// Returns (start char, removed chars, inserted chars) between two texts.
pub fn edit_delta(old: &str, new: &str) -> (usize, usize, usize) {
    let mut prefix_bytes = 0;
    let mut prefix_chars = 0;
    for (a, b) in old.chars().zip(new.chars()) {
        if a != b {
            break;
        }
        prefix_bytes += a.len_utf8();
        prefix_chars += 1;
    }
    let old_rest = &old[prefix_bytes..];
    let new_rest = &new[prefix_bytes..];
    let mut suffix_chars = 0;
    for (a, b) in old_rest.chars().rev().zip(new_rest.chars().rev()) {
        if a != b {
            break;
        }
        suffix_chars += 1;
    }
    let old_n = old_rest.chars().count();
    let new_n = new_rest.chars().count();
    let suffix = suffix_chars.min(old_n).min(new_n);
    (prefix_chars, old_n - suffix, new_n - suffix)
}

/// Shift ranges after an edit. If `drop_touched`, ranges overlapping the edit are removed,
/// otherwise they grow/shrink with it (used for snippet placeholders).
pub fn shift_ranges(ranges: &mut Vec<Range<usize>>, start: usize, removed: usize, inserted: usize, drop_touched: bool) {
    let end = start + removed;
    let delta = inserted as isize - removed as isize;
    ranges.retain_mut(|r| {
        if r.end < start {
            true
        } else if r.start > end || (r.start == end && removed > 0) {
            r.start = (r.start as isize + delta) as usize;
            r.end = (r.end as isize + delta) as usize;
            true
        } else if drop_touched {
            false
        } else {
            // Edit inside or at the edge of the range: grow/shrink the end.
            r.end = ((r.end as isize + delta).max(r.start as isize)) as usize;
            true
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_insert() {
        assert_eq!(edit_delta("hello", "helXlo"), (3, 0, 1));
        assert_eq!(edit_delta("hello", "hlo"), (1, 2, 0));
        assert_eq!(edit_delta("aaa", "aaaa"), (3, 0, 1));
        assert_eq!(edit_delta("é€x", "é€yx"), (2, 0, 1));
    }

    #[test]
    fn shift() {
        let mut r = vec![0..3, 10..14];
        shift_ranges(&mut r, 5, 0, 2, true);
        assert_eq!(r, vec![0..3, 12..16]);
        let mut r = vec![0..3, 10..14];
        shift_ranges(&mut r, 11, 1, 0, true);
        assert_eq!(r, vec![0..3]);
        // Snippet placeholder grows while typing inside it.
        let mut r = vec![5..5, 8..8];
        shift_ranges(&mut r, 5, 0, 3, false);
        assert_eq!(r, vec![5..8, 11..11]);
    }

    #[test]
    fn lines() {
        let mut d = Document::new_untitled("ab\ncd\nef".into());
        d.after_edit();
        assert_eq!(d.char_of_line(2), 6);
        assert_eq!(d.line_of_char(4), 1);
        assert_eq!(d.col_of_char(4), 1);
    }
}
