//! Value-level mapped expressions, which are not JavaScript.

use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_span::SourceType;

use crate::{parse_options, source_type};

/// Rewrites `text`, the file at `path`, for oxc to parse. Value-level mapped
/// expressions `{ [P in keyof x]: e }` are not JavaScript, so oxc rejects them.
/// Each `keyof` that causes a syntax error right after `[P in` is replaced by
/// `void ` (same length, so spans stay put), which parses as `P in void x`; the
/// lowerer turns that back into a mapped expression by the recorded offsets. A
/// rewrite is kept only if it moves the first error forward, so mapped types
/// and unrelated errors are untouched.
pub fn mapped_rewrites(path: &str, text: &str) -> (String, Vec<u32>) {
    let source_type = source_type(path);
    let mut src = text.to_string();
    let mut offsets = Vec::new();
    if !text.contains("keyof") {
        return (src, offsets);
    }
    let mut err = first_error(&src, source_type);
    while let Some(off) = err {
        let Some(kp) = keyof_before(&src, off as usize, &offsets) else {
            break;
        };
        let mut next = src.clone();
        next.replace_range(kp..kp + 5, "void ");
        let next_err = first_error(&next, source_type);
        if next_err.is_some_and(|e| e <= off) {
            break;
        }
        src = next;
        offsets.push(kp as u32);
        err = next_err;
    }
    (src, offsets)
}

/// The offset of the first syntax error oxc reports for `src`.
fn first_error(src: &str, source_type: SourceType) -> Option<u32> {
    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, src, source_type)
        .with_options(parse_options())
        .parse();
    ret.diagnostics
        .iter()
        .map(|e| e.labels.first().map_or(0, |l| l.offset()))
        .min()
}

/// The last `keyof` before `limit` that follows `[ident in`.
fn keyof_before(src: &str, limit: usize, done: &[u32]) -> Option<usize> {
    let b = src.as_bytes();
    let mut best = None;
    let mut from = 0;
    while let Some(i) = src[from..].find("keyof") {
        let kp = from + i;
        from = kp + 5;
        if kp >= limit {
            break;
        }
        if done.contains(&(kp as u32))
            || b.get(kp + 5)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
        {
            continue;
        }
        // Walk back over `in`, the parameter name and `[`.
        let mut j = kp;
        let skip_ws = |j: &mut usize| {
            while *j > 0 && b[*j - 1].is_ascii_whitespace() {
                *j -= 1;
            }
        };
        skip_ws(&mut j);
        if j < 2 || &b[j - 2..j] != b"in" {
            continue;
        }
        j -= 2;
        let name_end = j;
        skip_ws(&mut j);
        if j == name_end {
            continue;
        }
        let e = j;
        while j > 0 && (b[j - 1].is_ascii_alphanumeric() || b[j - 1] == b'_' || b[j - 1] == b'$') {
            j -= 1;
        }
        if j == e {
            continue;
        }
        skip_ws(&mut j);
        if j == 0 || b[j - 1] != b'[' {
            continue;
        }
        best = Some(kp);
    }
    best
}
