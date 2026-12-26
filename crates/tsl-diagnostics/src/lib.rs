//! Diagnostics shared by every stage of the ts-lite compiler.
//!
//! A [`Diagnostic`] carries an error code (`TSLxxxx` for errors,
//! `TSL-Pxxxx` for performance warnings), a message, an optional primary
//! [`Span`] and optional notes / help. [`SourceMap`] owns the source files
//! and renders diagnostics in a rustc-like format.

use std::fmt::{self, Write as _};

pub mod map;
pub mod names;
pub mod timing;

/// Identifies a file inside a [`SourceMap`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct FileId(pub u32);

/// A byte range inside one source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Span {
    pub file: FileId,
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub fn new(file: FileId, start: u32, end: u32) -> Self {
        Self { file, start, end }
    }

    /// The smallest span covering both `self` and `other` (same file).
    pub fn to(self, other: Span) -> Span {
        Span {
            file: self.file,
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Error => "error",
        })
    }
}

/// One compiler message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
    pub span: Option<Span>,
    /// Text shown under the caret of the primary span.
    pub label: Option<String>,
    pub notes: Vec<String>,
    pub help: Option<String>,
}

impl Diagnostic {
    pub fn error(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            code,
            message: message.into(),
            span: None,
            label: None,
            notes: Vec::new(),
            help: None,
        }
    }

    /// A note that is only shown on request (performance level P1).
    pub fn info(code: &'static str, message: impl Into<String>) -> Self {
        let mut d = Self::warning(code, message);
        d.severity = Severity::Info;
        d
    }

    /// Whether this is a performance warning (`TSL-P...`).
    pub fn is_perf(&self) -> bool {
        self.code.starts_with("TSL-P")
    }

    pub fn warning(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            ..Self::error(code, message)
        }
    }

    pub fn with_span(mut self, span: Span) -> Self {
        self.span = Some(span);
        self
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }

    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }
}

/// An ordered collection of diagnostics.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diagnostics {
    items: Vec<Diagnostic>,
}

impl Diagnostics {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, diagnostic: Diagnostic) {
        self.items.push(diagnostic);
    }

    pub fn extend(&mut self, other: Diagnostics) {
        self.items.extend(other.items);
    }

    /// Keeps the diagnostics for which `f` holds.
    pub fn retain(&mut self, f: impl FnMut(&Diagnostic) -> bool) {
        self.items.retain(f);
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Diagnostic> {
        self.items.iter_mut()
    }

    /// Removes and returns the diagnostics after the first `len`.
    pub fn split_off(&mut self, len: usize) -> Vec<Diagnostic> {
        self.items.split_off(len.min(self.items.len()))
    }

    /// Drops the diagnostics after the first `len`.
    pub fn truncate(&mut self, len: usize) {
        self.items.truncate(len);
    }

    pub fn has_errors(&self) -> bool {
        self.items.iter().any(|d| d.severity == Severity::Error)
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Diagnostic> {
        self.items.iter()
    }

    /// Removes consecutive duplicates (after [`Diagnostics::sort`]).
    pub fn dedup(&mut self) {
        self.items.dedup();
    }

    /// Sorts by file and position so output is deterministic.
    pub fn sort(&mut self) {
        self.items
            .sort_by_key(|d| d.span.map(|s| (s.file, s.start, s.end)).unwrap_or_default());
    }
}

impl IntoIterator for Diagnostics {
    type IntoIter = std::vec::IntoIter<Diagnostic>;
    type Item = Diagnostic;

    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter()
    }
}

/// One source file and its line table.
#[derive(Debug, Clone)]
pub struct SourceFile {
    pub name: String,
    pub text: String,
    line_starts: Vec<u32>,
}

impl SourceFile {
    pub fn new(name: impl Into<String>, text: impl Into<String>) -> Self {
        let text = text.into();
        let mut line_starts = vec![0];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(i as u32 + 1);
            }
        }
        Self {
            name: name.into(),
            text,
            line_starts,
        }
    }

    /// Zero-based line index and one-based column (in characters).
    pub fn line_col(&self, offset: u32) -> (usize, usize) {
        let line = match self.line_starts.binary_search(&offset) {
            Ok(l) => l,
            Err(l) => l - 1,
        };
        let start = self.line_starts[line] as usize;
        let end = (offset as usize).min(self.text.len());
        let col = self.text[start..end].chars().count() + 1;
        (line, col)
    }

    /// The text of a zero-based line, without the trailing newline.
    pub fn line_text(&self, line: usize) -> &str {
        let start = self.line_starts[line] as usize;
        let end = self
            .line_starts
            .get(line + 1)
            .map(|&e| e as usize)
            .unwrap_or(self.text.len());
        self.text[start..end].trim_end_matches(['\n', '\r'])
    }
}

/// Owns every source file of a compilation.
#[derive(Debug, Clone, Default)]
pub struct SourceMap {
    files: Vec<SourceFile>,
}

impl SourceMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, name: impl Into<String>, text: impl Into<String>) -> FileId {
        self.files.push(SourceFile::new(name, text));
        FileId(self.files.len() as u32 - 1)
    }

    /// Number of files.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn file(&self, id: FileId) -> &SourceFile {
        &self.files[id.0 as usize]
    }

    /// The files and their ids.
    pub fn iter(&self) -> impl Iterator<Item = (FileId, &SourceFile)> {
        (self.files.iter().enumerate()).map(|(i, f)| (FileId(i as u32), f))
    }

    /// The first file of this name.
    pub fn find(&self, name: &str) -> Option<FileId> {
        self.iter().find(|(_, f)| f.name == name).map(|(id, _)| id)
    }

    /// Renders one diagnostic in a rustc-like layout.
    pub fn render(&self, d: &Diagnostic) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "{}[{}]: {}", d.severity, d.code, d.message);
        if let Some(span) = d.span {
            let file = self.file(span.file);
            let (line, col) = file.line_col(span.start);
            let (end_line, end_col) = file.line_col(span.end.max(span.start));
            let line_no = (line + 1).to_string();
            let pad = " ".repeat(line_no.len());
            let _ = writeln!(out, "{pad}--> {}:{}:{}", file.name, line + 1, col);
            let _ = writeln!(out, "{pad} |");
            let text = file.line_text(line);
            let _ = writeln!(out, "{line_no} | {text}");
            let width = if end_line == line {
                end_col.saturating_sub(col).max(1)
            } else {
                text.chars().count().saturating_sub(col - 1).max(1)
            };
            let mut caret = format!("{pad} | {}{}", " ".repeat(col - 1), "^".repeat(width));
            if let Some(label) = &d.label {
                caret.push(' ');
                caret.push_str(label);
            }
            let _ = writeln!(out, "{caret}");
            if !d.notes.is_empty() || d.help.is_some() {
                let _ = writeln!(out, "{pad} |");
            }
            for note in &d.notes {
                let _ = writeln!(out, "{pad} = note: {note}");
            }
            if let Some(help) = &d.help {
                let _ = writeln!(out, "{pad} = help: {help}");
            }
        } else {
            for note in &d.notes {
                let _ = writeln!(out, "  = note: {note}");
            }
            if let Some(help) = &d.help {
                let _ = writeln!(out, "  = help: {help}");
            }
        }
        out
    }

    /// Renders all diagnostics, separated by blank lines.
    pub fn render_all(&self, diags: &Diagnostics) -> String {
        diags
            .iter()
            .map(|d| self.render(d))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_caret_under_span() {
        let mut sm = SourceMap::new();
        let f = sm.add("main.ts", "let a = 1;\nlet b = a + true;\n");
        let d = Diagnostic::error("TSL2001", "type mismatch")
            .with_span(Span::new(f, 19, 27))
            .with_label("here")
            .with_help("fix it");
        let text = sm.render(&d);
        assert_eq!(
            text,
            "error[TSL2001]: type mismatch\n --> main.ts:2:9\n  |\n2 | let b = a + true;\n  |         ^^^^^^^^ here\n  |\n  = help: fix it\n"
        );
    }

    #[test]
    fn line_col_handles_last_line_without_newline() {
        let f = SourceFile::new("x", "ab\ncd");
        assert_eq!(f.line_col(4), (1, 2));
        assert_eq!(f.line_text(1), "cd");
    }
}

/// Error and warning codes.
///
/// * `TSL0xxx`: syntax errors and features that are planned but not implemented
///   yet.
/// * `TSL1xxx`: features ts-lite does not support by design (design doc section
///   1.2.3).
/// * `TSL2xxx`: type errors.
/// * `TSL3xxx`: other semantic errors (control flow, declarations).
pub mod codes {
    pub const SYNTAX: &str = "TSL0001";
    pub const NOT_IMPLEMENTED: &str = "TSL0900";

    pub const WITH: &str = "TSL1001";
    pub const EVAL: &str = "TSL1002";
    pub const NEW_FUNCTION: &str = "TSL1003";
    pub const ARGUMENTS: &str = "TSL1004";
    pub const DECORATOR: &str = "TSL1006";
    pub const REFLECTION: &str = "TSL1007";
    pub const IMPLICIT_ANY: &str = "TSL1008";
    pub const PROTOTYPE: &str = "TSL1010";
    /// Intersection types that cannot be merged (classes, unions).
    pub const INTERSECTION: &str = "TSL1012";
    /// What a JavaScript build cannot express.
    pub const NO_JAVASCRIPT: &str = "TSL1013";

    pub const TYPE_MISMATCH: &str = "TSL2001";
    pub const UNKNOWN_TYPE: &str = "TSL2002";
    pub const UNRESOLVED_NAME: &str = "TSL2003";
    pub const BAD_OPERANDS: &str = "TSL2004";
    pub const NOT_CALLABLE: &str = "TSL2005";
    pub const ARG_COUNT: &str = "TSL2006";
    pub const NEEDS_RETURN_TYPE: &str = "TSL2007";
    pub const MISSING_RETURN: &str = "TSL2008";
    pub const LITERAL_RANGE: &str = "TSL2009";
    pub const NO_PROPERTY: &str = "TSL2010";
    pub const NOT_INDEXABLE: &str = "TSL2011";
    pub const CANNOT_INFER: &str = "TSL2012";
    pub const NOT_ITERABLE: &str = "TSL2013";
    pub const NO_THIS: &str = "TSL2014";
    pub const ACCESS: &str = "TSL2015";
    pub const ABSTRACT: &str = "TSL2016";
    pub const OVERRIDE: &str = "TSL2017";
    pub const NOT_A_CLASS: &str = "TSL2018";
    pub const SUPER: &str = "TSL2019";
    pub const UNKNOWN_MODULE: &str = "TSL2020";
    pub const NO_EXPORT: &str = "TSL2021";
    pub const PRIVATE_MODULE: &str = "TSL2022";
    pub const GENERIC_RECURSION: &str = "TSL2023";

    pub const ASSIGN_CONST: &str = "TSL3001";
    pub const INVALID_TARGET: &str = "TSL3002";
    pub const DUPLICATE: &str = "TSL3003";
    pub const BAD_JUMP: &str = "TSL3004";
    pub const UNINITIALIZED: &str = "TSL3005";

    // Performance warnings (design doc 1.2.4).
    /// A dictionary access (P1).
    pub const PERF_DICT: &str = "TSL-P1001";
    /// Dynamic paths (design doc 11.17), each P2: a property of an `any`
    /// value read or written.
    pub const PERF_ANY_ACCESS: &str = "TSL-P2001";
    /// A call through `any`.
    pub const PERF_ANY_CALL: &str = "TSL-P2002";
    /// A property the value's type does not have, read through `as`, an
    /// intersection or `in` (from the value's dynamic area), or a checked
    /// conversion of an `any` value.
    pub const PERF_DYN_PROP: &str = "TSL-P2003";
    /// A property added, defined or deleted at run time
    /// (`Object.defineProperty`, `delete`).
    pub const PERF_DYN_DEFINE: &str = "TSL-P2004";
    /// An interface whose fields are served from dynamic areas (an object
    /// lacking them used as it).
    pub const PERF_OPEN_IFACE: &str = "TSL-P2005";
    /// An operator on `any` values.
    pub const PERF_ANY_OP: &str = "TSL-P2006";
}
