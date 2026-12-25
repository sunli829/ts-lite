//! Edits of a source text, and the way back from the edited text's places.

use oxc_sourcemap::{SourceMap, SourceMapBuilder};

/// Replacements of parts of a text, which do not overlap.
#[derive(Debug, Default)]
pub(crate) struct Edits {
    /// Start and end in the source, and what goes there.
    list: Vec<(u32, u32, String)>,
}

impl Edits {
    pub(crate) fn replace(&mut self, start: u32, end: u32, text: impl Into<String>) {
        self.list.push((start, end, text.into()));
    }

    /// Puts `text` before the source's character at `at` (after what was
    /// put there before).
    pub(crate) fn insert(&mut self, at: u32, text: impl Into<String>) {
        self.replace(at, at, text);
    }

    pub(crate) fn sort(&mut self) {
        // (Stable: insertions at one place stay in order.)
        self.list.sort_by_key(|e| (e.0, e.1));
        debug_assert!(
            self.list.windows(2).all(|w| w[0].1 <= w[1].0),
            "overlapping edits"
        );
    }

    pub(crate) fn apply(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len() + 256);
        let mut at = 0;
        for (start, end, new) in &self.list {
            out.push_str(&text[at..*start as usize]);
            out.push_str(new);
            at = *end as usize;
        }
        out.push_str(&text[at..]);
        out
    }

    /// Where the edited text's offset `at` comes from: in a replacement,
    /// the start of what it replaces.
    pub(crate) fn source_offset(&self, at: u32) -> u32 {
        // How much longer the text got so far.
        let mut grown = 0i64;
        for (start, end, new) in &self.list {
            let begin = i64::from(*start) + grown;
            if i64::from(at) < begin {
                break;
            }
            if i64::from(at) < begin + new.len() as i64 {
                return *start;
            }
            grown += new.len() as i64 - i64::from(end - start);
        }
        (i64::from(at) - grown) as u32
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The map from `edited` to `text`, the source of `path`: each word's
    /// and line's start. (Tools that put maps together take the place of
    /// the last mapping before theirs.)
    pub(crate) fn map(&self, path: &str, text: &str, edited: &str) -> String {
        let to = Lines::new(text);
        let mut out = SourceMapBuilder::default();
        let source = out.add_source_and_content(path, text);
        let (mut line, mut column) = (0, 0);
        let mut before = '\n';
        for (i, c) in edited.char_indices() {
            let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
            if before == '\n' || !c.is_whitespace() && !(word(c) && word(before)) {
                let (l, col) = to.position(text, self.source_offset(i as u32));
                out.add_token(line, column, l, col, Some(source), None);
            }
            before = c;
            if c == '\n' {
                line += 1;
                column = 0;
            } else {
                column += c.len_utf16() as u32;
            }
        }
        out.into_sourcemap().to_json_string()
    }

    /// `map` (from `edited`) as a map from `text`, the source of `path`.
    pub(crate) fn source_map(
        &self,
        path: &str,
        text: &str,
        edited: &str,
        map: &SourceMap<'_>,
    ) -> String {
        if self.list.is_empty() {
            return map.to_json_string();
        }
        let from = Lines::new(edited);
        let to = Lines::new(text);
        let mut out = SourceMapBuilder::default();
        let source = out.add_source_and_content(path, text);
        for token in map.get_tokens() {
            let at = from.offset(edited, token.get_src_line(), token.get_src_col());
            let (line, column) = to.position(text, self.source_offset(at));
            let name = token
                .get_name_id()
                .and_then(|id| map.get_name(id))
                .map(|name| out.add_name(name));
            out.add_token(
                token.get_dst_line(),
                token.get_dst_col(),
                line,
                column,
                Some(source),
                name,
            );
        }
        out.into_sourcemap().to_json_string()
    }
}

/// The lines of a text, for places as source maps give them: the line and
/// the UTF-16 units before it there.
struct Lines(Vec<u32>);

impl Lines {
    fn new(text: &str) -> Self {
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(i, _)| i as u32 + 1));
        Self(starts)
    }

    fn offset(&self, text: &str, line: u32, column: u32) -> u32 {
        let Some(&start) = self.0.get(line as usize) else {
            return text.len() as u32;
        };
        let mut units = 0;
        for (i, c) in text[start as usize..].char_indices() {
            if units >= column || c == '\n' {
                return start + i as u32;
            }
            units += c.len_utf16() as u32;
        }
        text.len() as u32
    }

    fn position(&self, text: &str, offset: u32) -> (u32, u32) {
        let line = self.0.partition_point(|&s| s <= offset) - 1;
        let before = &text[self.0[line] as usize..text.floor_char_boundary(offset as usize)];
        (line as u32, before.encode_utf16().count() as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::Edits;

    #[test]
    fn offsets_go_back() {
        let mut e = Edits::default();
        e.insert(8, "()");
        e.replace(2, 4, "xyz");
        e.insert(8, "!");
        e.sort();
        let text = "0123456789";
        let out = e.apply(text);
        assert_eq!(out, "01xyz4567()!89");
        for (i, c) in out.char_indices() {
            let back = e.source_offset(i as u32) as usize;
            match c {
                '0'..='9' => assert_eq!(text.as_bytes()[back], c as u8),
                'x' | 'y' | 'z' => assert_eq!(back, 2),
                _ => assert_eq!(back, 8),
            }
        }
        assert_eq!(e.source_offset(out.len() as u32), 10);
    }
}
