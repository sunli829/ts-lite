//! Regular expressions (C6b): the `RegExp` intrinsics, backed by the
//! self-hosted `tsl-regex` engine (full ECMAScript syntax & semantics,
//! pure-Rust backtracking VM + optional Cranelift native JIT).
//!
//! A compiled expression is identified by a handle (a number) into the
//! heap's table; equal sources and flags share one. The `RegExp` class of
//! the prelude (`prelude/regexp.ts`) keeps the handle and does the rest
//! (`lastIndex`, building match arrays, `split`, replacement functions).

use std::collections::HashMap;

use tsl_regex::{is_ascii_fast, Flags, Match, Regex, MAX_FAST_SLOTS};

use crate::{
    array::{array_set, array_set_unchecked, ElemLayout},
    string::{StrBuilder, Units, MAX_LENGTH, MIN_SLICE_LENGTH},
    Heap, Raw, RuntimeError, NULL, UNDEFINED,
};

/// The compiled regular expressions of a heap.
#[derive(Default)]
pub(crate) struct Regexes {
    compiled: Vec<Regex>,
    index: HashMap<(Vec<u16>, Vec<u16>), u32>,
    /// Cached ASCII check for the last one-byte string matched (valid while
    /// the collector has not run, so the object address cannot be reused).
    ascii: Option<(Raw, usize, u64, bool)>,
}

fn syntax_error(message: String) -> RuntimeError {
    let mut e = RuntimeError::new(crate::ErrorKind::Error, message);
    e.name = "SyntaxError".into();
    e
}

/// The code points of `u` (unpaired surrogates preserved as-is).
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
        let engine_flags = Flags {
            icase: seen.contains('i'),
            multiline: seen.contains('m'),
            dot_all: seen.contains('s'),
            unicode: seen.contains('u'),
            unicode_sets: seen.contains('v'),
        };
        let points = if engine_flags.is_unicode() {
            code_points(src)
        } else {
            // In non-unicode mode, patterns operate on raw UTF-16 code units.
            src.iter().map(|u| u as u32).collect()
        };
        let re = Regex::from_unicode(&points, engine_flags).map_err(|e| {
            syntax_error(format!(
                "Invalid regular expression: /{source_text}/{flags_text}: {e}"
            ))
        })?;
        let h = self.regexes.compiled.len() as u32;
        self.regexes.compiled.push(re);
        self.regexes.index.insert(key, h);
        Ok(h as f64)
    }

    fn compiled(&self, handle: f64) -> Result<&Regex, RuntimeError> {
        self.regexes
            .compiled
            .get(handle as usize)
            .ok_or_else(|| RuntimeError::new(crate::ErrorKind::InternalError, "bad regex handle"))
    }

    fn is_one_byte_ascii(&mut self, text: Raw, b: &[u8]) -> bool {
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

    /// Finds the first match of `re` in `text` at or after `start`.
    fn find(re: &Regex, text: Units<'_>, start: usize, sticky: bool, ascii: bool) -> Option<Match> {
        if start > text.len() {
            return None;
        }
        match text {
            Units::One(b) if ascii => re.find_ascii(b, start, sticky),
            Units::One(b) => re.find_latin1(b, start, sticky),
            Units::Two(t) => {
                if re.is_unicode() {
                    re.find_utf16(t, start, sticky)
                } else {
                    re.find_ucs2(t, start, sticky)
                }
            }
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
        // SAFETY: string argument of an intrinsic (no GC runs while `t` is
        // live).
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
                let n = re.num_slots();
                if n <= MAX_FAST_SLOTS {
                    let mut slots = [usize::MAX; MAX_FAST_SLOTS];
                    if !re.find_into_ascii(b, start, false, &mut slots) {
                        return Ok(self.alloc_array(layout, 0));
                    }
                    let arr = self.alloc_array(layout, n as u32);
                    for (i, &v) in slots[..n].iter().enumerate() {
                        let f = if v == usize::MAX { -1.0f64 } else { v as f64 };
                        // SAFETY: `arr` was just allocated with `n` elements.
                        unsafe { array_set_unchecked(arr, i as u32, f.to_bits()) };
                    }
                    return Ok(arr);
                }
            }
        }
        let ascii = match t {
            Units::One(b) => self.is_one_byte_ascii(text, b),
            Units::Two(_) => false,
        };
        let found = Self::find(self.compiled(handle)?, t, start, false, ascii);
        let Some(m) = found else {
            return Ok(self.alloc_array(layout, 0));
        };
        let n = (m.captures.len() + 1) * 2;
        let arr = self.alloc_array(layout, n as u32);
        // SAFETY: `arr` was just allocated with `n` elements.
        unsafe {
            array_set_unchecked(arr, 0, (m.range.start as f64).to_bits());
            array_set_unchecked(arr, 1, (m.range.end as f64).to_bits());
            for (i, cap) in m.captures.iter().enumerate() {
                let (s, e) = match cap {
                    Some(r) => (r.start as f64, r.end as f64),
                    None => (-1.0, -1.0),
                };
                array_set_unchecked(arr, ((i + 1) * 2) as u32, s.to_bits());
                array_set_unchecked(arr, ((i + 1) * 2 + 1) as u32, e.to_bits());
            }
        }
        Ok(arr)
    }

    /// `RegexExecParts(handle, text, start, sticky, outSpan)`: fused match
    /// execution that returns `(string | undefined)[] | null` directly and
    /// writes `[matchStart, matchEnd]` into `outSpan` (`i32[]`). Returns `NULL`
    /// with zero GC allocations when there is no match.
    pub fn regex_exec_parts(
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

        // Fast zero-alloc ASCII path (runs JIT when compiled, else pure-Rust
        // VM).
        if let Units::One(b) = t {
            if is_ascii_fast(b) {
                let re = self.compiled(handle)?;
                let n_slots = re.num_slots();
                if n_slots <= MAX_FAST_SLOTS {
                    let mut slots = [usize::MAX; MAX_FAST_SLOTS];
                    if !re.find_into_ascii(b, start, sticky, &mut slots) {
                        return Ok(NULL);
                    }
                    let n_groups = n_slots / 2;
                    // SAFETY: `out_span` is a live `i32[]` of length 2 passed
                    // from prelude.
                    unsafe {
                        array_set_unchecked(out_span, 0, slots[0] as u32 as Raw);
                        array_set_unchecked(out_span, 1, slots[1] as u32 as Raw);
                    }
                    let total_len = b.len();
                    let b_ptr = b.as_ptr();
                    let mut vals = [UNDEFINED; MAX_FAST_SLOTS / 2];
                    for g in 0..n_groups {
                        let s = slots[g * 2];
                        let e = slots[g * 2 + 1];
                        vals[g] = if s == usize::MAX {
                            UNDEFINED
                        } else if s == 0 && e == total_len {
                            text
                        } else {
                            let piece_len = e - s;
                            if piece_len < MIN_SLICE_LENGTH {
                                // SAFETY: `text` is a live one-byte sequential
                                // string and `s <= e <= total_len`; no GC runs
                                // inside this intrinsic.
                                let slice =
                                    unsafe { std::slice::from_raw_parts(b_ptr.add(s), piece_len) };
                                self.alloc_units(Units::One(slice))
                            } else {
                                // SAFETY: `text` is live and `s <= e <=
                                // total_len`.
                                unsafe { self.substring(text, s, e) }
                            }
                        };
                    }
                    return Ok(self.alloc_ref_array_from_slice(&vals[..n_groups]));
                }
            }
        }

        // General path (Latin-1, UTF-16, UCS-2, or > 15 capture groups).
        let ascii = match t {
            Units::One(b) => is_ascii_fast(b),
            Units::Two(_) => false,
        };
        let Some(m) = Self::find(self.compiled(handle)?, t, start, sticky, ascii) else {
            return Ok(NULL);
        };
        // SAFETY: `out_span` is a live `i32[]`.
        unsafe {
            array_set(out_span, 0, m.range.start as u32 as Raw);
            array_set(out_span, 1, m.range.end as u32 as Raw);
        }
        let mut vals = Vec::with_capacity(m.captures.len() + 1);
        // SAFETY: `text` is live and `m.range` is within bounds.
        vals.push(unsafe { self.substring(text, m.range.start, m.range.end) });
        for cap in &m.captures {
            let val = match cap {
                Some(r) => unsafe { self.substring(text, r.start, r.end) },
                None => UNDEFINED,
            };
            vals.push(val);
        }
        Ok(self.alloc_ref_array_from_slice(&vals))
    }

    /// `RegexNames(handle)`: the name of each capture group (`""` if
    /// unnamed), as a `string[]`, group 1 first; empty array when no group is
    /// named.
    pub(crate) fn regex_names(&mut self, handle: f64) -> Result<Raw, RuntimeError> {
        let group_names = self.compiled(handle)?.group_names();
        if !group_names.iter().any(Option::is_some) {
            return Ok(self.alloc_ref_array_from_slice(&[]));
        }
        let names: Vec<String> = group_names
            .iter()
            .map(|n| n.clone().unwrap_or_default())
            .collect();
        let mut vals = Vec::with_capacity(names.len());
        for n in &names {
            vals.push(self.alloc_str(n));
        }
        Ok(self.alloc_ref_array_from_slice(&vals))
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
        let unicode = re.is_unicode();
        let names = re.group_names();
        let mut out = StrBuilder::new();
        let mut last = 0;
        let mut at = if mode >= 2.0 {
            (mode - 2.0) as usize
        } else {
            0
        };
        let mut replaced = false;
        while let Some(m) = Self::find(re, Units::Two(&t), at, sticky, false) {
            let (s, e) = (m.range.start, m.range.end);
            out.push_units(Units::Two(&t[last..s]));
            substitute(&mut out, &t, &m, names, &rep);
            last = e;
            replaced = true;
            if !global {
                break;
            }
            // An empty match advances by one position (one code point in
            // `u`/`v` mode).
            at = if e == s {
                let step = if unicode && e + 1 < t.len() && is_pair(t[e], t[e + 1]) {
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
fn substitute(out: &mut StrBuilder, t: &[u16], m: &Match, names: &[Option<String>], rep: &[u16]) {
    let (s, e) = (m.range.start, m.range.end);
    let num_groups = m.captures.len();
    let has_names = names.iter().any(Option::is_some);
    let group = |out: &mut StrBuilder, n: usize| {
        if let Some(Some(r)) = m.captures.get(n - 1) {
            out.push_units(Units::Two(&t[r.start..r.end]));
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
                    if n >= 1 && n <= num_groups {
                        group(out, n);
                        i += 3;
                        continue;
                    }
                }
                if d1 >= 1 && d1 <= num_groups {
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
                        // Support ES2025 duplicate named capture groups by
                        // picking the participating group with this name (if
                        // any).
                        if let Some((idx, _)) = names.iter().enumerate().find(|(idx, x)| {
                            x.as_deref() == Some(name.as_str())
                                && m.captures.get(*idx).is_some_and(Option::is_some)
                        }) {
                            group(out, idx + 1);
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
