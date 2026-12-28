//! Streaming literal KMP search, including matches across piece boundaries,
//! single-pass match indexing, and per-line match highlights.
use crate::{EditorError, TextBuffer};
use std::ops::Range;

/// Result of a single-pass search locating the chosen match plus 1-based match count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchResult {
    /// Byte offset of the selected match.
    pub offset: usize,
    /// 1-based index of the selected match among all matches.
    pub index: usize,
    /// Total number of matches in the buffer.
    pub total: usize,
}

fn prefix_table(needle: &[u8]) -> Vec<usize> {
    let mut prefix = vec![0; needle.len()];
    let mut matched = 0;
    for index in 1..needle.len() {
        while matched > 0 && needle[index] != needle[matched] {
            matched = prefix[matched - 1];
        }
        if needle[index] == needle[matched] {
            matched += 1;
        }
        prefix[index] = matched;
    }
    prefix
}

fn matches<'a>(buffer: &'a TextBuffer, pattern: &'a str) -> impl Iterator<Item = usize> + 'a {
    let needle = pattern.as_bytes();
    let prefix = prefix_table(needle);
    let mut matched = 0;
    buffer
        .chunks()
        .flat_map(str::bytes)
        .enumerate()
        .filter_map(move |(index, byte)| {
            while matched > 0 && byte != needle[matched] {
                matched = prefix[matched - 1];
            }
            if byte == needle[matched] {
                matched += 1;
            }
            if matched == needle.len() {
                matched = prefix[matched - 1];
                Some(index + 1 - needle.len())
            } else {
                None
            }
        })
}

/// Find the next or previous match in a single pass, returning offset and `[index/total]`.
pub(crate) fn find(
    buffer: &TextBuffer,
    pattern: &str,
    cursor: usize,
    backward: bool,
    count: u32,
) -> Result<SearchResult, EditorError> {
    if pattern.is_empty() {
        return Err(EditorError::NoSearch);
    }
    if pattern.contains(['\r', '\n']) {
        return Err(EditorError::Unsupported(
            "multi-line literal search is not implemented",
        ));
    }
    // Single-pass scan collecting match offsets (bounded so huge binary-like files stay safe).
    const MAX_STORED: usize = 100_000;
    let mut all = Vec::new();
    let mut total = 0usize;
    let mut before = 0usize;
    let mut through = 0usize;
    for position in matches(buffer, pattern) {
        total += 1;
        if position < cursor {
            before += 1;
        }
        if position <= cursor {
            through += 1;
        }
        if all.len() < MAX_STORED {
            all.push(position);
        }
    }
    if total == 0 {
        return Err(EditorError::SearchNotFound(pattern.into()));
    }
    let steps = count.saturating_sub(1) as usize % total;
    let index = if backward {
        (before + total - 1 + total - steps) % total
    } else {
        (through + steps) % total
    };
    let offset = if let Some(&pos) = all.get(index) {
        pos
    } else {
        matches(buffer, pattern)
            .nth(index)
            .ok_or_else(|| EditorError::SearchNotFound(pattern.into()))?
    };
    Ok(SearchResult {
        offset,
        index: index + 1,
        total,
    })
}

/// Byte ranges of literal matches inside a single line (for viewport highlighting).
pub fn line_matches(line: &str, pattern: &str, case_insensitive: bool) -> Vec<Range<usize>> {
    if pattern.is_empty() || pattern.contains(['\r', '\n']) {
        return Vec::new();
    }
    let mut out = Vec::new();
    if case_insensitive {
        let hay = line.to_ascii_lowercase();
        let ndl = pattern.to_ascii_lowercase();
        let mut from = 0;
        while from + ndl.len() <= hay.len() {
            if let Some(pos) = hay[from..].find(&ndl) {
                let start = from + pos;
                let end = start + ndl.len();
                if line.is_char_boundary(start) && line.is_char_boundary(end) {
                    out.push(start..end);
                }
                from = start + ndl.len().max(1);
            } else {
                break;
            }
        }
    } else {
        let mut from = 0;
        while from + pattern.len() <= line.len() {
            if let Some(pos) = line[from..].find(pattern) {
                let start = from + pos;
                let end = start + pattern.len();
                out.push(start..end);
                from = start + pattern.len().max(1);
            } else {
                break;
            }
        }
    }
    out
}

/// Find all non-overlapping byte ranges matching `pattern` in `text`.
pub fn replace_in_text(
    text: &str,
    pattern: &str,
    replacement: &str,
    global: bool,
) -> (String, usize) {
    if pattern.is_empty() {
        return (text.to_string(), 0);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut count = 0usize;
    while let Some(pos) = rest.find(pattern) {
        out.push_str(&rest[..pos]);
        out.push_str(replacement);
        rest = &rest[pos + pattern.len()..];
        count += 1;
        if !global {
            break;
        }
    }
    out.push_str(rest);
    (out, count)
}
