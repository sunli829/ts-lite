//! TSDoc / JSDoc comment parser and lightweight Markdown-to-HTML renderer with
//! TypeScript syntax highlighting.

use std::collections::HashMap;

use crate::model::{DocComment, DocTagParam};

/// Parses the inner content of a `/** ... */` block comment (without the outer
/// `/**` and `*/`, or with them — both are accepted).
pub fn parse_tsdoc(raw: &str) -> DocComment {
    let trimmed = raw.trim();
    let inner = trimmed
        .strip_prefix("/**")
        .unwrap_or(trimmed)
        .strip_suffix("*/")
        .unwrap_or(trimmed);

    // Normalize lines: strip leading whitespace + optional single `*` +
    // optional single space.
    let mut lines: Vec<String> = Vec::new();
    for line in inner.lines() {
        let l = line.trim_start();
        let cleaned = if let Some(rest) = l.strip_prefix('*') {
            rest.strip_prefix(' ').unwrap_or(rest)
        } else {
            l
        };
        lines.push(cleaned.trim_end().to_string());
    }
    while lines.first().is_some_and(|l| l.is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }

    let mut doc = DocComment::default();

    #[derive(Clone)]
    enum Section {
        Summary,
        Remarks,
        Param(String),
        Template(String),
        Returns,
        Throws,
        Example,
        Deprecated,
        Default,
        See,
        Since,
        Ignore,
    }

    let mut section = Section::Summary;
    let mut buf: Vec<String> = Vec::new();
    let mut in_fence = false;

    let flush = |doc: &mut DocComment, section: &Section, buf: &mut Vec<String>| {
        while buf.first().is_some_and(|l| l.is_empty()) {
            buf.remove(0);
        }
        while buf.last().is_some_and(|l| l.is_empty()) {
            buf.pop();
        }
        let text = buf.join("\n");
        buf.clear();
        match section {
            Section::Summary => {
                if !text.is_empty() {
                    if !doc.summary.is_empty() {
                        doc.summary.push_str("\n\n");
                    }
                    doc.summary.push_str(&text);
                }
            }
            Section::Remarks => {
                if !text.is_empty() {
                    doc.remarks.push(text);
                }
            }
            Section::Param(name) => {
                if !name.is_empty() {
                    doc.params.push(DocTagParam {
                        name: name.clone(),
                        description: text,
                    });
                }
            }
            Section::Template(name) => {
                if !name.is_empty() {
                    doc.type_params.push(DocTagParam {
                        name: name.clone(),
                        description: text,
                    });
                }
            }
            Section::Returns => {
                if !text.is_empty() {
                    doc.returns = Some(text);
                }
            }
            Section::Throws => {
                if !text.is_empty() {
                    doc.throws.push(text);
                }
            }
            Section::Example => {
                if !text.is_empty() {
                    doc.examples.push(text);
                }
            }
            Section::Deprecated => {
                doc.deprecated = Some(text);
            }
            Section::Default => {
                if !text.is_empty() {
                    doc.default_value = Some(text);
                }
            }
            Section::See => {
                if !text.is_empty() {
                    doc.see_also.push(text);
                }
            }
            Section::Since => {
                if !text.is_empty() {
                    doc.since = Some(text);
                }
            }
            Section::Ignore => {}
        }
    };

    for line in &lines {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            buf.push(line.clone());
            continue;
        }
        if !in_fence && line.starts_with('@') {
            let (tag, rest) = split_tag(line);
            match tag {
                "@module" | "@packageDocumentation" => {
                    flush(&mut doc, &section, &mut buf);
                    doc.is_module = true;
                    section = Section::Summary;
                    let r = rest.trim();
                    if !r.is_empty() {
                        buf.push(r.to_string());
                    }
                }
                "@remarks" => {
                    flush(&mut doc, &section, &mut buf);
                    section = Section::Remarks;
                    let r = rest.trim();
                    if !r.is_empty() {
                        buf.push(r.to_string());
                    }
                }
                "@param" | "@arg" | "@argument" => {
                    flush(&mut doc, &section, &mut buf);
                    let (name, desc) = parse_param_rest(rest);
                    section = Section::Param(name);
                    if !desc.is_empty() {
                        buf.push(desc);
                    }
                }
                "@template" | "@typeParam" | "@typeparam" => {
                    flush(&mut doc, &section, &mut buf);
                    let (name, desc) = parse_param_rest(rest);
                    section = Section::Template(name);
                    if !desc.is_empty() {
                        buf.push(desc);
                    }
                }
                "@returns" | "@return" => {
                    flush(&mut doc, &section, &mut buf);
                    section = Section::Returns;
                    let r = strip_leading_brace_type(rest).trim();
                    if !r.is_empty() {
                        buf.push(r.to_string());
                    }
                }
                "@throws" | "@exception" => {
                    flush(&mut doc, &section, &mut buf);
                    section = Section::Throws;
                    let r = rest.trim();
                    if !r.is_empty() {
                        buf.push(r.to_string());
                    }
                }
                "@example" => {
                    flush(&mut doc, &section, &mut buf);
                    section = Section::Example;
                    let r = rest.trim();
                    if !r.is_empty() {
                        buf.push(r.to_string());
                    }
                }
                "@deprecated" => {
                    flush(&mut doc, &section, &mut buf);
                    section = Section::Deprecated;
                    let r = rest.trim();
                    if !r.is_empty() {
                        buf.push(r.to_string());
                    }
                }
                "@default" | "@defaultValue" => {
                    flush(&mut doc, &section, &mut buf);
                    section = Section::Default;
                    let r = rest.trim();
                    if !r.is_empty() {
                        buf.push(r.to_string());
                    }
                }
                "@see" => {
                    flush(&mut doc, &section, &mut buf);
                    section = Section::See;
                    let r = rest.trim();
                    if !r.is_empty() {
                        buf.push(r.to_string());
                    }
                }
                "@since" => {
                    flush(&mut doc, &section, &mut buf);
                    section = Section::Since;
                    let r = rest.trim();
                    if !r.is_empty() {
                        buf.push(r.to_string());
                    }
                }
                "@internal" | "@private" => {
                    flush(&mut doc, &section, &mut buf);
                    doc.is_internal = true;
                    section = Section::Ignore;
                }
                "@public" | "@readonly" | "@override" | "@virtual" | "@sealed" => {
                    // Recognized modifier tags; do not swallow following
                    // paragraphs.
                }
                _ => {
                    buf.push(line.clone());
                }
            }
        } else {
            buf.push(line.clone());
        }
    }
    flush(&mut doc, &section, &mut buf);
    doc
}

fn split_tag(line: &str) -> (&str, &str) {
    match line.find(char::is_whitespace) {
        Some(i) => (&line[..i], &line[i..]),
        None => (line, ""),
    }
}

/// Strips optional JSDoc `{Type}` prefix from a tag body.
fn strip_leading_brace_type(s: &str) -> &str {
    let s = s.trim_start();
    if let Some(rest) = s.strip_prefix('{') {
        let mut depth = 1usize;
        for (i, ch) in rest.char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return &rest[i + 1..];
                    }
                }
                _ => {}
            }
        }
    }
    s
}

/// Parses `@param {Type}? name - description` or `@param [name=default]
/// description`.
fn parse_param_rest(rest: &str) -> (String, String) {
    let s = strip_leading_brace_type(rest).trim_start();
    if s.is_empty() {
        return (String::new(), String::new());
    }
    let (raw_name, tail) = if let Some(inner) = s.strip_prefix('[') {
        match inner.find(']') {
            Some(end) => {
                let inside = &inner[..end];
                let name = inside.split('=').next().unwrap_or(inside).trim();
                (name, &inner[end + 1..])
            }
            None => split_tag(s),
        }
    } else {
        split_tag(s)
    };
    let tail = tail.trim_start();
    let desc = tail
        .strip_prefix('-')
        .or_else(|| tail.strip_prefix('—'))
        .map(str::trim_start)
        .unwrap_or(tail);
    (
        raw_name.trim_start_matches("...").to_string(),
        desc.to_string(),
    )
}

/// Escapes HTML special characters.
pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Renders Markdown (including inline formatting, lists, tables, blockquotes,
/// `{@link Target}`, and fenced TypeScript code blocks) to HTML.
pub fn render_markdown(md: &str, links: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let lines: Vec<&str> = md.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        // Fenced code block
        if let Some(rest) = trimmed.strip_prefix("```") {
            let lang = rest.trim();
            i += 1;
            let mut code = Vec::new();
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                code.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            let joined = code.join("\n");
            let highlighted = if lang.is_empty()
                || matches!(lang, "ts" | "typescript" | "js" | "javascript" | "tsl")
            {
                highlight_ts(&joined)
            } else {
                escape_html(&joined)
            };
            let lang_label = if lang.is_empty() { "ts" } else { lang };
            out.push_str("<div class=\"code-block\"><div class=\"code-block-header\"><span class=\"code-lang\">");
            out.push_str(&escape_html(lang_label));
            out.push_str("</span><button class=\"copy-btn\" type=\"button\" data-copy>Copy</button></div><pre><code>");
            out.push_str(&highlighted);
            out.push_str("</code></pre></div>\n");
            continue;
        }
        // Headings
        if let Some(h) = trimmed.strip_prefix("### ") {
            out.push_str("<h4>");
            out.push_str(&render_inline(h, links));
            out.push_str("</h4>\n");
            i += 1;
            continue;
        }
        if let Some(h) = trimmed.strip_prefix("## ") {
            out.push_str("<h3>");
            out.push_str(&render_inline(h, links));
            out.push_str("</h3>\n");
            i += 1;
            continue;
        }
        // Blockquote
        if trimmed.starts_with("> ") || trimmed == ">" {
            let mut bq = Vec::new();
            while i < lines.len() {
                let t = lines[i].trim();
                if let Some(rest) = t.strip_prefix("> ") {
                    bq.push(rest);
                    i += 1;
                } else if t == ">" {
                    bq.push("");
                    i += 1;
                } else {
                    break;
                }
            }
            out.push_str("<blockquote>");
            out.push_str(&render_markdown(&bq.join("\n"), links));
            out.push_str("</blockquote>\n");
            continue;
        }
        // Unordered list
        if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
            out.push_str("<ul>\n");
            while i < lines.len() {
                let t = lines[i].trim();
                let Some(item) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) else {
                    break;
                };
                out.push_str("<li>");
                out.push_str(&render_inline(item, links));
                out.push_str("</li>\n");
                i += 1;
            }
            out.push_str("</ul>\n");
            continue;
        }
        // Ordered list
        if is_ordered_item(trimmed) {
            out.push_str("<ol>\n");
            while i < lines.len() {
                let t = lines[i].trim();
                if let Some(item) = strip_ordered_item(t) {
                    out.push_str("<li>");
                    out.push_str(&render_inline(item, links));
                    out.push_str("</li>\n");
                    i += 1;
                } else {
                    break;
                }
            }
            out.push_str("</ol>\n");
            continue;
        }
        // Paragraph
        let mut para = Vec::new();
        while i < lines.len() {
            let t = lines[i].trim();
            if t.is_empty()
                || t.starts_with("```")
                || t.starts_with("## ")
                || t.starts_with("### ")
                || t.starts_with("- ")
                || t.starts_with("* ")
                || t.starts_with("> ")
                || is_ordered_item(t)
            {
                break;
            }
            para.push(t);
            i += 1;
        }
        out.push_str("<p>");
        out.push_str(&render_inline(&para.join(" "), links));
        out.push_str("</p>\n");
    }
    out
}

fn is_ordered_item(s: &str) -> bool {
    strip_ordered_item(s).is_some()
}

fn strip_ordered_item(s: &str) -> Option<&str> {
    let dot = s.find(". ")?;
    if dot > 0 && s[..dot].bytes().all(|b| b.is_ascii_digit()) {
        Some(&s[dot + 2..])
    } else {
        None
    }
}

/// Renders an `@example` body: if it already contains a fenced code block,
/// renders as Markdown; otherwise wraps the whole block in a highlighted
/// TypeScript code block.
pub fn render_example(example: &str, links: &HashMap<String, String>) -> String {
    if example.contains("```") {
        render_markdown(example, links)
    } else {
        let mut out = String::new();
        out.push_str("<div class=\"code-block\"><div class=\"code-block-header\"><span class=\"code-lang\">ts</span><button class=\"copy-btn\" type=\"button\" data-copy>Copy</button></div><pre><code>");
        out.push_str(&highlight_ts(example));
        out.push_str("</code></pre></div>\n");
        out
    }
}

/// Renders inline Markdown: `` `code` ``, `**bold**`, `*italic*`,
/// `[label](url)`, and `{@link Target | label}`.
pub fn render_inline(s: &str, links: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Inline code: `...`
        if bytes[i] == b'`' {
            if let Some(end) = s[i + 1..].find('`') {
                let code = &s[i + 1..i + 1 + end];
                out.push_str("<code>");
                out.push_str(&escape_html(code));
                out.push_str("</code>");
                i += end + 2;
                continue;
            }
        }
        // TSDoc inline link: {@link Target} or {@link Target | label} or {@link
        // Target label}
        if s[i..].starts_with("{@link ") {
            if let Some(end) = s[i..].find('}') {
                let body = s[i + 7..i + end].trim();
                let (target, label) = if let Some((t, l)) = body.split_once('|') {
                    (t.trim(), l.trim())
                } else if let Some((t, l)) = body.split_once(' ') {
                    (t.trim(), l.trim())
                } else {
                    (body, body)
                };
                if let Some(href) = links.get(target) {
                    out.push_str("<a class=\"sym-link\" href=\"");
                    out.push_str(&escape_html(href));
                    out.push_str("\"><code>");
                    out.push_str(&escape_html(label));
                    out.push_str("</code></a>");
                } else if target.starts_with("http://") || target.starts_with("https://") {
                    out.push_str("<a href=\"");
                    out.push_str(&escape_html(target));
                    out.push_str("\" target=\"_blank\" rel=\"noopener\">");
                    out.push_str(&escape_html(label));
                    out.push_str("</a>");
                } else {
                    out.push_str("<code>");
                    out.push_str(&escape_html(label));
                    out.push_str("</code>");
                }
                i += end + 1;
                continue;
            }
        }
        // Markdown link: [text](url)
        if bytes[i] == b'[' {
            if let Some(close_br) = s[i + 1..].find("](") {
                let after = i + 1 + close_br + 2;
                if let Some(close_par) = s[after..].find(')') {
                    let label = &s[i + 1..i + 1 + close_br];
                    let url = &s[after..after + close_par];
                    out.push_str("<a href=\"");
                    out.push_str(&escape_html(url));
                    out.push_str("\">");
                    out.push_str(&escape_html(label));
                    out.push_str("</a>");
                    i = after + close_par + 1;
                    continue;
                }
            }
        }
        // Bold: **...**
        if s[i..].starts_with("**") {
            if let Some(end) = s[i + 2..].find("**") {
                out.push_str("<strong>");
                out.push_str(&render_inline(&s[i + 2..i + 2 + end], links));
                out.push_str("</strong>");
                i += end + 4;
                continue;
            }
        }
        // Italic: *...*
        if bytes[i] == b'*' && !s[i..].starts_with("* ") {
            if let Some(end) = s[i + 1..].find('*') {
                if end > 0 {
                    out.push_str("<em>");
                    out.push_str(&escape_html(&s[i + 1..i + 1 + end]));
                    out.push_str("</em>");
                    i += end + 2;
                    continue;
                }
            }
        }
        let ch = s[i..].chars().next().unwrap();
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
        i += ch.len_utf8();
    }
    out
}

const TS_KEYWORDS: &[&str] = &[
    "abstract",
    "as",
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "constructor",
    "continue",
    "declare",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "from",
    "function",
    "get",
    "if",
    "implements",
    "import",
    "in",
    "infer",
    "instanceof",
    "interface",
    "is",
    "keyof",
    "let",
    "namespace",
    "new",
    "null",
    "of",
    "out",
    "override",
    "private",
    "protected",
    "public",
    "readonly",
    "return",
    "set",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "type",
    "typeof",
    "undefined",
    "using",
    "var",
    "void",
    "while",
    "yield",
];

const TS_PRIMITIVES: &[&str] = &[
    "any", "bigint", "boolean", "f32", "f64", "i32", "i64", "never", "number", "object", "string",
    "symbol", "u8", "unknown", "void",
];

/// Lightweight, deterministic TypeScript syntax highlighter producing `<span
/// class="tok-*">`.
pub fn highlight_ts(code: &str) -> String {
    highlight_ts_with_links(code, None)
}

/// Highlights TypeScript code/signatures and optionally turns known type
/// identifiers into clickable links using `links`.
pub fn highlight_ts_with_links(code: &str, links: Option<&HashMap<String, String>>) -> String {
    let mut out = String::with_capacity(code.len() * 2);
    let b = code.as_bytes();
    let n = b.len();
    let mut i = 0;
    while i < n {
        // Line comment
        if i + 1 < n && b[i] == b'/' && b[i + 1] == b'/' {
            let start = i;
            while i < n && b[i] != b'\n' {
                i += 1;
            }
            out.push_str("<span class=\"tok-com\">");
            out.push_str(&escape_html(&code[start..i]));
            out.push_str("</span>");
            continue;
        }
        // Block comment
        if i + 1 < n && b[i] == b'/' && b[i + 1] == b'*' {
            let start = i;
            i += 2;
            while i + 1 < n && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(n);
            out.push_str("<span class=\"tok-com\">");
            out.push_str(&escape_html(&code[start..i]));
            out.push_str("</span>");
            continue;
        }
        // Strings and template literals
        if matches!(b[i], b'"' | b'\'' | b'`') {
            let q = b[i];
            let start = i;
            i += 1;
            while i < n {
                if b[i] == b'\\' && i + 1 < n {
                    i += 2;
                    continue;
                }
                if b[i] == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push_str("<span class=\"tok-str\">");
            out.push_str(&escape_html(&code[start..i]));
            out.push_str("</span>");
            continue;
        }
        // Numbers
        if b[i].is_ascii_digit() {
            let start = i;
            while i < n && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'.') {
                i += 1;
            }
            out.push_str("<span class=\"tok-num\">");
            out.push_str(&escape_html(&code[start..i]));
            out.push_str("</span>");
            continue;
        }
        // Identifiers / keywords / types
        if b[i].is_ascii_alphabetic() || b[i] == b'_' || b[i] == b'$' {
            let start = i;
            while i < n && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'$') {
                i += 1;
            }
            let word = &code[start..i];
            if TS_PRIMITIVES.contains(&word) {
                out.push_str("<span class=\"tok-prim\">");
                out.push_str(word);
                out.push_str("</span>");
            } else if TS_KEYWORDS.contains(&word) {
                out.push_str("<span class=\"tok-kw\">");
                out.push_str(word);
                out.push_str("</span>");
            } else if word.as_bytes()[0].is_ascii_uppercase() {
                if let Some(href) = links.and_then(|m| m.get(word)) {
                    out.push_str("<a class=\"tok-type sym-link\" href=\"");
                    out.push_str(&escape_html(href));
                    out.push_str("\">");
                    out.push_str(&escape_html(word));
                    out.push_str("</a>");
                } else {
                    out.push_str("<span class=\"tok-type\">");
                    out.push_str(&escape_html(word));
                    out.push_str("</span>");
                }
            } else if i < n && b[i] == b'(' {
                out.push_str("<span class=\"tok-fn\">");
                out.push_str(&escape_html(word));
                out.push_str("</span>");
            } else {
                out.push_str(&escape_html(word));
            }
            continue;
        }
        // Punctuation / other
        let ch = code[i..].chars().next().unwrap();
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
        i += ch.len_utf8();
    }
    out
}
