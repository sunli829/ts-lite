//! Performance warnings: those the source allows, and a summary of them.

use std::collections::HashMap;

use tsl_diagnostics::{Diagnostics, FileId, SourceMap};

/// Drops performance warnings allowed in the source: `// @tsl-allow CODE`
/// on the line before, or `// @tsl-allow-file CODE` anywhere in the file
/// (design doc 1.2.4).
pub fn apply_allows(sources: &SourceMap, diags: &mut Diagnostics) {
    // The `@tsl-allow-file` lines, by file.
    let mut allowed: HashMap<FileId, Vec<&str>> = HashMap::default();
    diags.retain(|d| {
        if !d.is_perf() {
            return true;
        }
        let Some(span) = d.span else { return true };
        let file = sources.file(span.file);
        let allowed = allowed.entry(span.file).or_insert_with(|| {
            let lines = file.text.lines();
            lines.filter(|l| l.contains("@tsl-allow-file")).collect()
        });
        if allowed.iter().any(|l| l.contains(d.code)) {
            return false;
        }
        let (line, _) = file.line_col(span.start);
        !(line > 0 && {
            let prev = file.line_text(line - 1);
            prev.contains("@tsl-allow ") && prev.contains(d.code)
        })
    });
}

/// A summary of the performance warnings in `file`, grouped by the
/// top-level function or method they are in (`tsl check --perf-report`).
pub fn perf_report(sources: &SourceMap, file: FileId, diags: &Diagnostics) -> String {
    let (module, _) = {
        let f = sources.file(file);
        tsl_syntax::parse_file(file, &f.name, &f.text, "", None)
    };
    let mut scopes: Vec<(String, tsl_diagnostics::Span)> = Vec::new();
    for item in &module.items {
        match item {
            tsl_syntax::ast::Item::Function(f) => scopes.push((f.name.name.clone(), f.span)),
            tsl_syntax::ast::Item::Class(c) => {
                if let Some(ctor) = &c.ctor {
                    scopes.push((format!("{}.constructor", c.name.name), ctor.span));
                }
                for m in &c.methods {
                    scopes.push((format!("{}.{}", c.name.name, m.name.name), m.span));
                }
            }
            _ => {}
        }
    }
    // (scope, P1 count, P2 count, line), in order of appearance.
    let mut groups: Vec<(String, usize, usize, usize)> = Vec::new();
    for d in diags.iter() {
        let Some(span) = d.span.filter(|s| d.is_perf() && s.file == file) else {
            continue;
        };
        let scope = scopes
            .iter()
            .find(|(_, s)| s.start <= span.start && span.end <= s.end)
            .map_or("<top level>", |(n, _)| n.as_str());
        let at = scopes
            .iter()
            .find(|(n, _)| n == scope)
            .map_or(span.start, |(_, s)| s.start);
        let line = sources.file(file).line_col(at).0 + 1;
        let i = match groups.iter().position(|g| g.0 == scope) {
            Some(i) => i,
            None => {
                groups.push((scope.to_string(), 0, 0, line));
                groups.len() - 1
            }
        };
        if d.code.starts_with("TSL-P1") {
            groups[i].1 += 1;
        } else {
            groups[i].2 += 1;
        }
    }
    let mut out = String::from(
        "performance report:
",
    );
    if groups.is_empty() {
        out.push_str(
            "  no dynamic operations
",
        );
    }
    for (scope, p1, p2, line) in groups {
        out.push_str(&format!(
            "  {scope} (line {line}): {p2} P2, {p1} P1
"
        ));
    }
    out
}
