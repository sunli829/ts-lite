//! Regular expressions (C6b): the `RegExp` intrinsics, on the `regress`
//! engine (ECMAScript syntax and semantics, matching UTF-16 code units).
//!
//! A compiled expression is identified by a handle (a number) into the
//! heap's table; equal sources and flags share one. The `RegExp` class of
//! the prelude (`prelude/regexp.ts`) keeps the handle and does the rest
//! (`lastIndex`, building match arrays, `split`, replacement functions).

use std::collections::HashMap;

use crate::{
    array::{array_set, ElemLayout, PRIM_REF},
    regex_fast::{is_ascii_fast, FastRegex, MAX_SLOTS},
    string::{StrBuilder, Units, MAX_LENGTH},
    Heap, Raw, RuntimeError, NULL, UNDEFINED,
};

/// The compiled regular expressions of a heap.
#[derive(Default)]
pub(crate) struct Regexes {
    compiled: Vec<Compiled>,
    index: HashMap<(Vec<u16>, Vec<u16>), u32>,
    /// The last one-byte string matched: whether it is ASCII (valid while
    /// the collector has not run, so that the object is the same).
    ascii: Option<(Raw, usize, u64, bool)>,
}

struct Compiled {
    re: regress::Regex,
    fast: Option<FastRegex>,
    /// Matching by code point (`u` / `v`) rather than by code unit.
    unicode: bool,
    /// The name of each capture group (`None` if unnamed), group 1 first.
    names: Vec<Option<String>>,
}

fn syntax_error(message: String) -> RuntimeError {
    let mut e = RuntimeError::new(crate::ErrorKind::Error, message);
    e.name = "SyntaxError".into();
    e
}

/// The code points of `u` (unpaired surrogates as they are).
fn code_points(u: Units<'_>) -> Vec<u32> {
    let mut out = Vec::with_capacity(u.len());
    let mut i = 0;
    while i < u.len() {
        let (c, n) = u.code_point_at(i);
        out.push(c);
        i += n;
    }
    out
}

fn to_vec(u: Units<'_>) -> Vec<u16> {
    u.iter().collect()
}

/// The capture group names of `pattern`, in order (`None` if unnamed).
fn group_names(pattern: &[u32]) -> Vec<Option<String>> {
    let mut names = Vec::new();
    let mut i = 0;
    let mut in_class = false;
    let ch = |i: usize| pattern.get(i).copied().and_then(char::from_u32);
    while i < pattern.len() {
        match ch(i) {
            Some('\\') => i += 1,
            Some('[') if !in_class => in_class = true,
            Some(']') if in_class => in_class = false,
            Some('(') if !in_class => {
                if ch(i + 1) == Some('?') {
                    if ch(i + 2) == Some('<') && !matches!(ch(i + 3), Some('=' | '!')) {
                        let mut name = String::new();
                        let mut j = i + 3;
                        while let Some(c) = ch(j).filter(|&c| c != '>') {
                            name.push(c);
                            j += 1;
                        }
                        names.push(Some(name));
                    }
                } else {
                    names.push(None);
                }
            }
            _ => {}
        }
        i += 1;
    }
    names
}

impl Heap {
    /// `RegexCompile(source, flags)`: the handle of the compiled expression
    /// (a `SyntaxError` for an invalid one).
    pub(crate) fn regex_compile(&mut self, source: Raw, flags: Raw) -> Result<f64, RuntimeError> {
        // SAFETY: string arguments of an intrinsic.
        let (src, fl) = unsafe { (self.units(source), self.units(flags)) };
        let key = (to_vec(src), to_vec(fl));
        if let Some(&h) = self.regexes.index.get(&key) {
            return Ok(h as f64);
        }
        let flags_text = fl.to_string_lossy();
        let source_text = src.to_string_lossy();
        let mut seen = String::new();
        for c in flags_text.chars() {
            if !"dgimsuyv".contains(c) || seen.contains(c) {
                return Err(syntax_error(format!(
                    "Invalid flags supplied to RegExp constructor '{flags_text}'"
                )));
            }
            seen.push(c);
        }
        if seen.contains('u') && seen.contains('v') {
            return Err(syntax_error(format!(
                "Invalid flags supplied to RegExp constructor '{flags_text}'"
            )));
        }
        let engine_flags = regress::Flags {
            icase: seen.contains('i'),
            multiline: seen.contains('m'),
            dot_all: seen.contains('s'),
            unicode: seen.contains('u'),
            unicode_sets: seen.contains('v'),
            no_opt: false,
        };
        let points = code_points(src);
        let re =
            regress::Regex::from_unicode(points.iter().copied(), engine_flags).map_err(|e| {
                syntax_error(format!(
                    "Invalid regular expression: /{source_text}/{flags_text}: {e}"
                ))
            })?;
        let unicode = engine_flags.unicode || engine_flags.unicode_sets;
        let fast = FastRegex::compile(
            &source_text,
            engine_flags.icase,
            engine_flags.multiline,
            engine_flags.dot_all,
            unicode,
        );
        let h = self.regexes.compiled.len() as u32;
        self.regexes.compiled.push(Compiled {
            re,
            fast,
            unicode,
            names: group_names(&points),
        });
        self.regexes.index.insert(key, h);
        Ok(h as f64)
    }

    fn compiled(&self, handle: f64) -> Result<&Compiled, RuntimeError> {
        self.regexes
            .compiled
            .get(handle as usize)
            .ok_or_else(|| RuntimeError::new(crate::ErrorKind::InternalError, "bad regex handle"))
    }

    /// The first match of `re` in `text` at or after `start`: the start and
    /// end of the match and of each group (`None` for groups that did not
    /// participate), in code units.
    fn find(
        re: &Compiled,
        text: Units<'_>,
        start: usize,
        ascii: bool,
    ) -> Option<Vec<Option<(usize, usize)>>> {
        if start > text.len() {
            return None;
        }
        let m = match text {
            // Two-byte strings are matched in place.
            Units::Two(t) => Self::find_units(re, t, start)?,
            // ASCII text: byte positions are code unit positions.
            Units::One(b) if ascii => {
                // SAFETY: ASCII bytes are valid UTF-8.
                let s = unsafe { std::str::from_utf8_unchecked(b) };
                re.re.find_from(s, start).next()?
            }
            Units::One(b) => {
                let t: Vec<u16> = b.iter().map(|&c| c as u16).collect();
                Self::find_units(re, &t, start)?
            }
        };
        let mut out = vec![Some((m.range.start, m.range.end))];
        out.extend(
            m.captures
                .iter()
                .map(|c| c.as_ref().map(|r| (r.start, r.end))),
        );
        Some(out)
    }

    fn find_units(re: &Compiled, t: &[u16], start: usize) -> Option<regress::Match> {
        if re.unicode {
            re.re.find_from_utf16(t, start).next()
        } else {
            re.re.find_from_ucs2(t, start).next()
        }
    }

    /// `RegexExec(handle, text, start)`: the first match at or after
    /// `start` as a `number[]` of start / end pairs (the match, then each
    /// group; -1 for groups that did not participate), empty if none.
    pub(crate) fn regex_exec(
        &mut self,
        handle: f64,
        text: Raw,
        start: f64,
    ) -> Result<Raw, RuntimeError> {
        // SAFETY: a string argument of an intrinsic (no allocation happens
        // while the units are used).
        let t = unsafe { self.units(text) };
        let start = if start.is_nan() || start < 0.0 {
            0
        } else {
            start as usize
        };
        let layout = ElemLayout {
            size: 8,
            is_ref: false,
            prim: 0,
        };
        if let Units::One(b) = t {
            if is_ascii_fast(b) {
                let re = self.compiled(handle)?;
                if let Some(ref fast) = re.fast {
                    let mut slots = [usize::MAX; MAX_SLOTS];
                    if !fast.find_into(b, start, false, &mut slots) {
                        return Ok(self.alloc_array(layout, 0));
                    }
                    let n = fast.slots;
                    let arr = self.alloc_array(layout, n as u32);
                    for (i, &v) in slots[..n].iter().enumerate() {
                        let f = if v == usize::MAX { -1.0f64 } else { v as f64 };
                        // SAFETY: `arr` was just allocated with `n` elements.
                        unsafe { array_set(arr, i as i64, f.to_bits()) };
                    }
                    return Ok(arr);
                }
            }
        }
        let ascii = match t {
            Units::One(b) => {
                let pauses = self.gc.stats().pauses;
                match self.regexes.ascii {
                    Some((r, n, p, a)) if r == text && n == b.len() && p == pauses => a,
                    _ => {
                        let a = is_ascii_fast(b);
                        self.regexes.ascii = Some((text, b.len(), pauses, a));
                        a
                    }
                }
            }
            Units::Two(_) => false,
        };
        let found = Self::find(self.compiled(handle)?, t, start, ascii);
        let flat: Vec<f64> = found
            .iter()
            .flatten()
            .flat_map(|g| match g {
                Some((s, e)) => [*s as f64, *e as f64],
                None => [-1.0, -1.0],
            })
            .collect();
        let arr = self.alloc_array(layout, flat.len() as u32);
        for (i, x) in flat.iter().enumerate() {
            // SAFETY: `arr` was just allocated with this many elements.
            unsafe { array_set(arr, i as i64, x.to_bits()) };
        }
        Ok(arr)
    }

    /// `RegexExecParts(handle, text, start, sticky, outSpan)`: fused match
    /// execution that returns `(string | undefined)[] | null` directly and
    /// writes `[matchStart, matchEnd]` into `outSpan` (`i32[]`). Returns `NULL`
    /// with zero GC allocations when there is no match.
    pub(crate) fn regex_exec_parts(
        &mut self,
        handle: f64,
        text: Raw,
        start: f64,
        sticky: bool,
        out_span: Raw,
    ) -> Result<Raw, RuntimeError> {
        // SAFETY: string argument of an intrinsic.
        let t = unsafe { self.units(text) };
        let start = if start.is_nan() || start < 0.0 {
            0
        } else {
            start as usize
        };
        // Fast zero-alloc ASCII path.
        if let Units::One(b) = t {
            if is_ascii_fast(b) {
                let re = self.compiled(handle)?;
                if let Some(ref fast) = re.fast {
                    let mut slots = [usize::MAX; MAX_SLOTS];
                    if !fast.find_into(b, start, sticky, &mut slots) {
                        return Ok(NULL);
                    }
                    let n_groups = fast.slots / 2;
                    // SAFETY: `out_span` is a live `i32[]` passed from prelude.
                    unsafe {
                        array_set(out_span, 0, slots[0] as u32 as Raw);
                        array_set(out_span, 1, slots[1] as u32 as Raw);
                    }
                    let layout = ElemLayout {
                        size: 8,
                        is_ref: true,
                        prim: PRIM_REF,
                    };
                    let arr = self.alloc_array(layout, n_groups as u32);
                    let total_len = b.len();
                    let b_ptr = b.as_ptr();
                    for g in 0..n_groups {
                        let s = slots[g * 2];
                        let e = slots[g * 2 + 1];
                        let val = if s == usize::MAX {
                            UNDEFINED
                        } else if s == 0 && e == total_len {
                            text
                        } else {
                            let piece_len = e - s;
                            if piece_len < crate::string::MIN_SLICE_LENGTH {
                                // SAFETY: `text` is a live one-byte sequential string and
                                // `s <= e <= total_len`; no GC runs inside this intrinsic.
                                let slice =
                                    unsafe { std::slice::from_raw_parts(b_ptr.add(s), piece_len) };
                                self.alloc_units(Units::One(slice))
                            } else {
                                // SAFETY: `text` is live and `s <= e <= total_len`.
                                unsafe { self.substring(text, s, e) }
                            }
                        };
                        // SAFETY: `arr` was just allocated with `n_groups` slots.
                        unsafe { self.array_set_shaded(arr, g as i64, val) };
                    }
                    return Ok(arr);
                }
            }
        }
        // Fallback to `regress`.
        let ascii = match t {
            Units::One(b) => is_ascii_fast(b),
            Units::Two(_) => false,
        };
        let Some(groups) = Self::find(self.compiled(handle)?, t, start, ascii) else {
            return Ok(NULL);
        };
        let (ms, me) = groups[0].expect("whole match");
        if sticky && ms != start {
            return Ok(NULL);
        }
        // SAFETY: `out_span` is a live `i32[]`.
        unsafe {
            array_set(out_span, 0, ms as u32 as Raw);
            array_set(out_span, 1, me as u32 as Raw);
        }
        let layout = ElemLayout {
            size: 8,
            is_ref: true,
            prim: PRIM_REF,
        };
        let arr = self.alloc_array(layout, groups.len() as u32);
        for (g, span) in groups.iter().enumerate() {
            let val = match *span {
                Some((s, e)) => unsafe { self.substring(text, s, e) },
                None => UNDEFINED,
            };
            // SAFETY: `arr` was just allocated with `groups.len()` slots.
            unsafe { self.array_set_shaded(arr, g as i64, val) };
        }
        Ok(arr)
    }

    /// `RegexNames(handle)`: the name of each capture group (`""` if
    /// unnamed), as a `string[]`, group 1 first.
    pub(crate) fn regex_names(&mut self, handle: f64) -> Result<Raw, RuntimeError> {
        let names: Vec<String> = self
            .compiled(handle)?
            .names
            .iter()
            .map(|n| n.clone().unwrap_or_default())
            .collect();
        let layout = ElemLayout {
            size: 8,
            is_ref: true,
            prim: PRIM_REF,
        };
        let arr = self.alloc_array(layout, names.len() as u32);
        for (i, n) in names.iter().enumerate() {
            let s = self.alloc_str(n);
            // SAFETY: `arr` was just allocated with this many elements.
            unsafe { array_set(arr, i as i64, s) };
        }
        Ok(arr)
    }

    /// `RegexReplace(handle, text, replacement, mode)`: replaces matches with
    /// `replacement`, whose `$$`, `$&`, `` $` ``, `$'`, `$n` / `$nn` and
    /// `$<name>` are substituted as in JavaScript.
    ///
    /// `mode`:
    /// - `0`: non-global, non-sticky (first match)
    /// - `1`: global, non-sticky (all matches)
    /// - `< 0`: global + sticky (consecutive matches from 0)
    /// - `>= 2`: single sticky match at `start = (mode - 2) as usize`
    pub(crate) fn regex_replace(
        &mut self,
        handle: f64,
        text: Raw,
        replacement: Raw,
        mode: f64,
    ) -> Result<Raw, RuntimeError> {
        // SAFETY: string arguments of an intrinsic.
        let (t, rep) = unsafe { (to_vec(self.units(text)), to_vec(self.units(replacement))) };
        let re = self.compiled(handle)?;
        let global = mode == 1.0 || mode < 0.0;
        let sticky = mode < 0.0 || mode >= 2.0;
        let mut out = StrBuilder::new();
        let mut last = 0;
        let mut at = if mode >= 2.0 {
            (mode - 2.0) as usize
        } else {
            0
        };
        let mut replaced = false;
        while let Some(groups) = Self::find(re, Units::Two(&t), at, false) {
            let (s, e) = groups[0].expect("the whole match");
            if sticky && s != at {
                break;
            }
            out.push_units(Units::Two(&t[last..s]));
            substitute(&mut out, &t, &groups, &re.names, &rep);
            last = e;
            replaced = true;
            if !global {
                break;
            }
            // An empty match advances by one position (a code point with
            // `u`).
            at = if e == s {
                let step = if re.unicode && e + 1 < t.len() && is_pair(t[e], t[e + 1]) {
                    2
                } else {
                    1
                };
                e + step
            } else {
                e
            };
        }
        if !replaced {
            return Ok(text);
        }
        out.push_units(Units::Two(&t[last.min(t.len())..]));
        if out.len() > MAX_LENGTH {
            return Err(RuntimeError::range("Invalid string length"));
        }
        Ok(self.alloc_built(&out))
    }
}

fn is_pair(a: u16, b: u16) -> bool {
    (0xD800..0xDC00).contains(&a) && (0xDC00..0xE000).contains(&b)
}

/// Appends `rep` with its `$` patterns substituted (GetSubstitution).
fn substitute(
    out: &mut StrBuilder,
    t: &[u16],
    groups: &[Option<(usize, usize)>],
    names: &[Option<String>],
    rep: &[u16],
) {
    let (s, e) = groups[0].expect("the whole match");
    let m = groups.len() - 1;
    let has_names = names.iter().any(Option::is_some);
    let group = |out: &mut StrBuilder, n: usize| {
        if let Some(Some((a, b))) = groups.get(n) {
            out.push_units(Units::Two(&t[*a..*b]));
        }
    };
    let digit = |i: usize| {
        rep.get(i).and_then(|&c| {
            (b'0' as u16..=b'9' as u16)
                .contains(&c)
                .then(|| (c - b'0' as u16) as usize)
        })
    };
    let mut i = 0;
    while i < rep.len() {
        let c = rep[i];
        if c != b'$' as u16 || i + 1 >= rep.len() {
            out.push_unit(c);
            i += 1;
            continue;
        }
        let next = rep[i + 1];
        match char::from_u32(next as u32) {
            Some('$') => {
                out.push_unit(b'$' as u16);
                i += 2;
            }
            Some('&') => {
                out.push_units(Units::Two(&t[s..e]));
                i += 2;
            }
            Some('`') => {
                out.push_units(Units::Two(&t[..s]));
                i += 2;
            }
            Some('\'') => {
                out.push_units(Units::Two(&t[e.min(t.len())..]));
                i += 2;
            }
            Some('0'..='9') => {
                let d1 = digit(i + 1).expect("a digit");
                // Two digits when they name a group, else one.
                if let Some(d2) = digit(i + 2) {
                    let n = d1 * 10 + d2;
                    if n >= 1 && n <= m {
                        group(out, n);
                        i += 3;
                        continue;
                    }
                }
                if d1 >= 1 && d1 <= m {
                    group(out, d1);
                } else {
                    out.push_unit(c);
                    out.push_unit(next);
                }
                i += 2;
            }
            Some('<') if has_names => {
                let close = rep[i + 2..].iter().position(|&c| c == b'>' as u16);
                match close {
                    Some(k) => {
                        let name = String::from_utf16_lossy(&rep[i + 2..i + 2 + k]);
                        if let Some(n) = names
                            .iter()
                            .position(|x| x.as_deref() == Some(name.as_str()))
                        {
                            group(out, n + 1);
                        }
                        i += 3 + k;
                    }
                    None => {
                        out.push_unit(c);
                        i += 1;
                    }
                }
            }
            _ => {
                out.push_unit(c);
                i += 1;
            }
        }
    }
}
