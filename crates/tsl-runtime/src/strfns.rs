//! String and number functions of the standard library (S2), called
//! through [`Heap::intrinsic`] by the interpreter and native code.
//!
//! Strings are sequences of UTF-16 code units (see [`crate::string`]);
//! lengths and indices count units, as in JavaScript.

use tsl_hir::Intrinsic;

use crate::{
    array::{ElemLayout, PRIM_REF},
    num, str_ref,
    string::MAX_LENGTH,
    Heap, Raw, RuntimeError, StrBuilder, Units,
};

/// Where `console.log` / `console.error` write (host data of the VM; when
/// absent, standard output / standard error).
pub struct Console(pub ConsoleFn);

/// Writes one line; the flag is set for `console.error` / `console.warn`.
pub type ConsoleFn = Box<dyn FnMut(bool, &str)>;

fn f(raw: Raw) -> f64 {
    f64::from_bits(raw)
}

fn ret_f(x: f64) -> Raw {
    x.to_bits()
}

/// ECMAScript `ToIntegerOrInfinity` (absent arguments are passed as NaN).
fn integer(x: f64) -> f64 {
    if x.is_nan() {
        0.0
    } else {
        x.trunc()
    }
}

/// An index clamped to `0..=len` (negative values count from the end when
/// `from_end`).
fn clamp_index(x: f64, len: usize, from_end: bool) -> usize {
    let x = integer(x);
    let x = if from_end && x < 0.0 {
        len as f64 + x
    } else {
        x
    };
    x.clamp(0.0, len as f64) as usize
}

/// [`clamp_index`] of an optional argument (`default` when absent).
fn opt(x: f64, default: usize, len: usize, from_end: bool) -> usize {
    if x.is_nan() {
        default
    } else {
        clamp_index(x, len, from_end)
    }
}

/// The unit index `x` names, if in bounds (negative values count from the
/// end when `from_end`).
fn unit_index(x: f64, len: usize, from_end: bool) -> Option<usize> {
    let x = integer(x);
    let i = if from_end && x < 0.0 {
        len as f64 + x
    } else {
        x
    };
    (i >= 0.0 && i < len as f64).then_some(i as usize)
}

/// A 64-bit mix (splitmix64's finalizer), folded to `i32`.
fn mix(mut x: u64) -> Raw {
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    (x as u32 & 0x7fff_ffff) as Raw
}

fn hash_num(x: f64) -> Raw {
    // -0 and +0 are equal; all NaNs are the same key.
    let x = if x == 0.0 {
        0.0
    } else if x.is_nan() {
        f64::NAN
    } else {
        x
    };
    mix(x.to_bits())
}

/// ECMAScript `WhiteSpace` and `LineTerminator` (all in the BMP).
fn is_space(u: u16) -> bool {
    matches!(
        u,
        0x09..=0x0D
            | 0x20
            | 0xA0
            | 0x1680
            | 0x2000..=0x200A
            | 0x2028
            | 0x2029
            | 0x202F
            | 0x205F
            | 0x3000
            | 0xFEFF
    )
}

/// The range of `u` without leading (`start`) and trailing (`end`) white
/// space.
fn trim_range(u: Units<'_>, start: bool, end: bool) -> (usize, usize) {
    let (mut a, mut b) = (0, u.len());
    while start && a < b && is_space(u.at(a)) {
        a += 1;
    }
    while end && b > a && is_space(u.at(b - 1)) {
        b -= 1;
    }
    (a, b)
}

/// Runs `f` on the ASCII text after leading white space, up to the first
/// non-ASCII unit (zero allocation for one-byte strings).
#[inline]
fn with_numeric_prefix<R>(u: Units<'_>, f: impl FnOnce(&str) -> R) -> R {
    if let Units::One(b) = u {
        let mut a = 0;
        let len = b.len();
        while a < len && is_space(b[a] as u16) {
            a += 1;
        }
        let mut end = a;
        while end < len && b[end] < 0x80 {
            end += 1;
        }
        // SAFETY: all bytes in `b[a..end]` are `< 0x80` (valid UTF-8).
        return f(unsafe { std::str::from_utf8_unchecked(&b[a..end]) });
    }
    let (a, b) = trim_range(u, true, false);
    let s: String = u
        .slice(a, b)
        .iter()
        .take_while(|&c| c < 0x80)
        .map(|c| c as u8 as char)
        .collect();
    f(&s)
}

/// `toUpperCase` / `toLowerCase`: full Unicode case mapping; unpaired
/// surrogates have no case and are kept.
fn change_case(u: Units<'_>, upper: bool) -> StrBuilder {
    let map = |s: &str| {
        if upper {
            s.to_uppercase()
        } else {
            s.to_lowercase()
        }
    };
    let mut out = StrBuilder::new();
    if let Units::One(b) = u {
        if b.is_ascii() {
            for &c in b {
                let c = if upper {
                    c.to_ascii_uppercase()
                } else {
                    c.to_ascii_lowercase()
                };
                out.push_unit(c as u16);
            }
            return out;
        }
    }
    let mut run = String::new();
    for c in char::decode_utf16(u.iter()) {
        match c {
            Ok(c) => run.push(c),
            Err(e) => {
                out.push_str(&map(&run));
                run.clear();
                out.push_unit(e.unpaired_surrogate());
            }
        }
    }
    out.push_str(&map(&run));
    out
}

/// `padStart` / `padEnd` of `u` to `target` units (more than its length)
/// with a non-empty `fill`.
fn pad(u: Units<'_>, target: usize, fill: Units<'_>, start: bool) -> StrBuilder {
    let mut out = StrBuilder::new();
    if !start {
        out.push_units(u);
    }
    let mut need = target - u.len();
    while need > 0 {
        let k = need.min(fill.len());
        out.push_units(fill.slice(0, k));
        need -= k;
    }
    if start {
        out.push_units(u);
    }
    out
}

/// Appends the replacement for a match of `len` units at `pos` of `t`
/// (ECMAScript `GetSubstitution` without captures: `$$`, `$&`, `` $` ``
/// and `$'`).
fn substitute(out: &mut StrBuilder, t: Units<'_>, pos: usize, len: usize, rep: Units<'_>) {
    let mut i = 0;
    while i < rep.len() {
        let c = rep.at(i);
        if c == b'$' as u16 && i + 1 < rep.len() {
            let part = match rep.at(i + 1) {
                0x24 => Some(Units::One(b"$")),
                0x26 => Some(t.slice(pos, pos + len)),
                0x60 => Some(t.slice(0, pos)),
                0x27 => Some(t.slice(pos + len, t.len())),
                _ => None,
            };
            if let Some(part) = part {
                out.push_units(part);
                i += 2;
                continue;
            }
        }
        out.push_unit(c);
        i += 1;
    }
}

/// `n` in `radix`, as JavaScript's `Number.prototype.toString(radix)`.
fn to_radix(x: f64, radix: u32) -> String {
    if radix == 10 || !x.is_finite() {
        return num::f64_to_string(x);
    }
    let neg = x < 0.0;
    let x = x.abs();
    let mut int = x.trunc();
    let mut frac = x - int;
    let mut digits = Vec::new();
    if int == 0.0 {
        digits.push(b'0');
    }
    while int >= 1.0 {
        let d = (int % radix as f64) as u32;
        digits.push(std::char::from_digit(d, radix).unwrap_or('0') as u8);
        int = (int / radix as f64).trunc();
    }
    digits.reverse();
    let mut out = String::from_utf8(digits).unwrap_or_default();
    if frac > 0.0 {
        out.push('.');
        // Enough digits to tell the value apart (at most 52 bits).
        let max = (52.0 / (radix as f64).log2()).ceil() as usize + 1;
        for _ in 0..max {
            frac *= radix as f64;
            let d = frac.trunc() as u32;
            out.push(std::char::from_digit(d, radix).unwrap_or('0'));
            frac -= d as f64;
            if frac == 0.0 {
                break;
            }
        }
    }
    if neg {
        out.insert(0, '-');
    }
    out
}

/// `x.toFixed(digits)` (halves round away from zero, on the exact value).
fn to_fixed(x: f64, digits: usize) -> String {
    if !x.is_finite() || x.abs() >= 1e21 {
        return num::f64_to_string(x);
    }
    let neg = x < 0.0;
    // The exact decimal expansion, a few digits past the cut.
    let exact = format!("{:.*}", digits + 30, x.abs());
    let (int_part, frac_part) = exact.split_once('.').unwrap_or((&exact, ""));
    let mut ds: Vec<u8> = int_part
        .bytes()
        .chain(frac_part.bytes().take(digits))
        .collect();
    let round_up = frac_part.as_bytes().get(digits).is_some_and(|&d| d >= b'5');
    if round_up {
        let mut i = ds.len();
        loop {
            if i == 0 {
                ds.insert(0, b'1');
                break;
            }
            i -= 1;
            if ds[i] == b'9' {
                ds[i] = b'0';
            } else {
                ds[i] += 1;
                break;
            }
        }
    }
    let int_len = ds.len() - digits;
    let mut out = String::new();
    if neg && ds.iter().any(|&d| d != b'0') {
        out.push('-');
    }
    out.push_str(std::str::from_utf8(&ds[..int_len]).unwrap_or("0"));
    if digits > 0 {
        out.push('.');
        out.push_str(std::str::from_utf8(&ds[int_len..]).unwrap_or(""));
    }
    out
}

/// Fast `parseInt(raw, radix)` without touching `Heap` or allocating (used
/// directly by JIT code without an exit stub or safepoint).
///
/// # Safety
///
/// `raw` must be a live string.
#[inline]
pub unsafe fn parse_int_raw(raw: Raw, radix: f64) -> f64 {
    // Fast path: one-byte sequential string with radix 10 (or 0) starting with
    // ASCII digit. SAFETY: guaranteed by the caller.
    unsafe {
        if let Some(Units::One(b)) = crate::string::flat_units(raw) {
            if (radix == 10.0 || radix == 0.0)
                && !b.is_empty()
                && b[0].is_ascii_digit()
                && (radix == 10.0 || !(b[0] == b'0' && matches!(b.get(1), Some(b'x' | b'X'))))
            {
                let mut acc: u64 = 0;
                let mut i = 0;
                while i < b.len() && b[i].is_ascii_digit() {
                    if i == 15 {
                        return with_numeric_prefix(Units::One(b), |s| parse_int(s, radix));
                    }
                    acc = acc * 10 + (b[i] - b'0') as u64;
                    i += 1;
                }
                return acc as f64;
            }
        }
        crate::string::with_units(raw, |u| with_numeric_prefix(u, |s| parse_int(s, radix)))
    }
}

fn parse_int(s: &str, radix: f64) -> f64 {
    let (neg, mut s) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let mut radix = if radix.is_nan() {
        0
    } else {
        num::f64_to_i32(radix)
    };
    let hex_prefix = s.len() >= 2 && (s.starts_with("0x") || s.starts_with("0X"));
    if radix == 0 {
        radix = if hex_prefix { 16 } else { 10 };
    }
    if !(2..=36).contains(&radix) {
        return f64::NAN;
    }
    if radix == 16 && hex_prefix {
        s = &s[2..];
    }
    let mut value = 0.0f64;
    let mut any = false;
    for c in s.chars() {
        let Some(d) = c.to_digit(radix as u32) else {
            break;
        };
        value = value * radix as f64 + d as f64;
        any = true;
    }
    if !any {
        return f64::NAN;
    }
    if neg {
        -value
    } else {
        value
    }
}

fn parse_float(s: &str) -> f64 {
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    if s[i..].starts_with("Infinity") {
        return if b.first() == Some(&b'-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
    }
    let start_digits = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let mut digits = i - start_digits;
    if i < b.len() && b[i] == b'.' {
        let dot = i;
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        digits += i - dot - 1;
        if i == dot + 1 && digits == 0 {
            i = dot;
        }
    }
    if digits == 0 {
        return f64::NAN;
    }
    // An exponent only counts with digits.
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        let exp_start = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > exp_start {
            i = j;
        }
    }
    s[..i].parse::<f64>().unwrap_or(f64::NAN)
}

fn length_error() -> RuntimeError {
    RuntimeError::range("Invalid string length")
}

impl Heap {
    fn str_array(&mut self, parts: &[Raw]) -> Raw {
        let layout = ElemLayout {
            size: 8,
            is_ref: true,
            prim: PRIM_REF,
        };
        let arr = self.alloc_array(layout, parts.len() as u32);
        for (i, &p) in parts.iter().enumerate() {
            // SAFETY: `arr` was just allocated with this many elements.
            unsafe { crate::array::array_set(arr, i as i64, p) };
        }
        arr
    }

    /// `s.split(sep, limit)` with a string separator and `limit > 0`: the
    /// pieces (an empty separator splits every code unit).
    ///
    /// # Safety
    ///
    /// `s` and `sep` must be live strings.
    unsafe fn split(&mut self, s: Raw, sep: Raw, limit: usize) -> Vec<Raw> {
        // SAFETY: guaranteed by the caller (no collection happens here).
        unsafe {
            let (t, sep) = (self.units(s), self.units(sep));
            if sep.is_empty() {
                return (0..t.len().min(limit))
                    .map(|i| self.unit_string(t.at(i)))
                    .collect();
            }
            let mut parts = Vec::new();
            let mut at = 0;
            while parts.len() < limit {
                let end = t.index_of(&sep, at);
                parts.push(self.substring(s, at, end.unwrap_or(t.len())));
                match end {
                    Some(p) => at = p + sep.len(),
                    None => break,
                }
            }
            parts
        }
    }

    /// Runs a standard library function. Numbers are passed and returned
    /// as `f64` bits, booleans as 0 / 1, an absent optional string as 0
    /// (`undefined`). Numbers are always given (the prelude's methods pass
    /// the defaults) except `split`'s limit (NaN when absent).
    ///
    /// # Safety
    ///
    /// The arguments must have the types the function takes (strings: live
    /// strings of this heap).
    pub unsafe fn intrinsic(
        &mut self,
        op: Intrinsic,
        a: &[Raw],
        console: Option<&mut Console>,
    ) -> Result<Raw, RuntimeError> {
        use Intrinsic as I;
        // SAFETY: guaranteed by the caller (no collection happens here, so
        // the units stay valid).
        unsafe {
            Ok(match op {
                I::StrCharAt => {
                    let t = self.units(a[0]);
                    match unit_index(f(a[1]), t.len(), false) {
                        Some(i) => self.unit_string(t.at(i)),
                        None => self.empty_string(),
                    }
                }
                I::StrAt => {
                    let t = self.units(a[0]);
                    match unit_index(f(a[1]), t.len(), true) {
                        Some(i) => self.unit_string(t.at(i)),
                        None => 0,
                    }
                }
                I::StrCodePointAt => {
                    let t = self.units(a[0]);
                    let r = match unit_index(f(a[1]), t.len(), false) {
                        Some(i) => t.code_point_at(i).0 as f64,
                        None => f64::NAN,
                    };
                    ret_f(r)
                }
                I::StrIndexOf | I::StrIncludes => {
                    let (t, pat) = (self.units(a[0]), self.units(a[1]));
                    let from = opt(f(a[2]), 0, t.len(), false);
                    let found = t.index_of(&pat, from);
                    if op == I::StrIncludes {
                        found.is_some() as Raw
                    } else {
                        ret_f(found.map_or(-1.0, |p| p as f64))
                    }
                }
                I::StrLastIndexOf => {
                    let (t, pat) = (self.units(a[0]), self.units(a[1]));
                    let from = opt(f(a[2]), t.len(), t.len(), false);
                    ret_f(t.last_index_of(&pat, from).map_or(-1.0, |p| p as f64))
                }
                I::StrStartsWith => {
                    let (t, pat) = (self.units(a[0]), self.units(a[1]));
                    let at = opt(f(a[2]), 0, t.len(), false);
                    t.starts_with_at(&pat, at) as Raw
                }
                I::StrEndsWith => {
                    let (t, pat) = (self.units(a[0]), self.units(a[1]));
                    let end = clamp_index(f(a[2]), t.len(), false);
                    (pat.len() <= end && t.starts_with_at(&pat, end - pat.len())) as Raw
                }
                I::StrSlice => {
                    let len = crate::str_len(a[0]);
                    let start = clamp_index(f(a[1]), len, true);
                    let end = clamp_index(f(a[2]), len, true);
                    self.substring(a[0], start, end.max(start))
                }
                I::StrSubstring => {
                    let len = crate::str_len(a[0]);
                    let x = clamp_index(f(a[1]), len, false);
                    let y = clamp_index(f(a[2]), len, false);
                    self.substring(a[0], x.min(y), x.max(y))
                }
                I::StrUpper | I::StrLower => {
                    let r = change_case(self.units(a[0]), op == I::StrUpper);
                    self.alloc_built(&r)
                }
                I::StrTrim | I::StrTrimStart | I::StrTrimEnd => {
                    let t = self.units(a[0]);
                    let (x, y) = trim_range(t, op != I::StrTrimEnd, op != I::StrTrimStart);
                    self.substring(a[0], x, y)
                }
                I::StrPadStart | I::StrPadEnd => {
                    let t = self.units(a[0]);
                    let target = integer(f(a[1]));
                    let fill = if a[2] == 0 {
                        Units::One(b" ")
                    } else {
                        self.units(a[2])
                    };
                    if target <= t.len() as f64 || fill.is_empty() {
                        a[0]
                    } else if target > MAX_LENGTH as f64 {
                        return Err(length_error());
                    } else {
                        let r = pad(t, target as usize, fill, op == I::StrPadStart);
                        self.alloc_built(&r)
                    }
                }
                I::StrRepeat => {
                    let n = integer(f(a[1]));
                    if n < 0.0 || n.is_infinite() {
                        let n = num::f64_to_string(n);
                        return Err(RuntimeError::range(format!("Invalid count value: {n}")));
                    }
                    let t = self.units(a[0]);
                    if t.len() as f64 * n > MAX_LENGTH as f64 {
                        return Err(length_error());
                    }
                    let mut out = StrBuilder::new();
                    for _ in 0..n as usize {
                        out.push_units(t);
                    }
                    self.alloc_built(&out)
                }
                I::StrSplit => {
                    let limit = f(a[2]);
                    let limit = if limit.is_nan() {
                        u32::MAX as usize
                    } else {
                        num::f64_to_i64(limit) as u32 as usize
                    };
                    let parts = if limit == 0 {
                        Vec::new()
                    } else if a[1] == 0 {
                        vec![a[0]]
                    } else {
                        self.split(a[0], a[1], limit)
                    };
                    self.str_array(&parts)
                }
                I::StrReplace | I::StrReplaceAll => {
                    let (t, pat, rep) = (self.units(a[0]), self.units(a[1]), self.units(a[2]));
                    let mut found = t.index_of(&pat, 0);
                    if found.is_none() {
                        return Ok(a[0]);
                    }
                    let mut out = StrBuilder::new();
                    let mut last = 0;
                    while let Some(p) = found {
                        out.push_units(t.slice(last, p));
                        substitute(&mut out, t, p, pat.len(), rep);
                        last = p + pat.len();
                        // An empty pattern matches between every unit.
                        found = if op == I::StrReplaceAll {
                            t.index_of(&pat, p + pat.len().max(1))
                        } else {
                            None
                        };
                    }
                    out.push_units(t.slice(last, t.len()));
                    if out.len() > MAX_LENGTH {
                        return Err(length_error());
                    }
                    self.alloc_built(&out)
                }
                I::StrCompare => {
                    let c = self.units(a[0]).cmp_units(&self.units(a[1])) as i8;
                    ret_f(c as f64)
                }
                I::StrFromCharCode => self.unit_string(num::f64_to_i32(f(a[0])) as u16),
                I::StrFromCodePoint => {
                    let x = f(a[0]);
                    if !(0.0..=0x10FFFF as f64).contains(&x) || x.trunc() != x {
                        let x = num::f64_to_string(x);
                        return Err(RuntimeError::range(format!("Invalid code point {x}")));
                    }
                    let mut out = StrBuilder::new();
                    out.push_code_point(x as u32);
                    self.alloc_built(&out)
                }
                I::NumToString => {
                    let r = f(a[1]);
                    let radix = num::f64_to_i32(r);
                    if !(2..=36).contains(&radix) {
                        return Err(RuntimeError::range(
                            "toString() radix argument must be between 2 and 36",
                        ));
                    }
                    let text = to_radix(f(a[0]), radix as u32);
                    self.alloc_str(text)
                }
                I::NumToFixed => {
                    let d = f(a[1]);
                    let d = if d.is_nan() { 0.0 } else { d.trunc() };
                    if !(0.0..=100.0).contains(&d) {
                        return Err(RuntimeError::range(
                            "toFixed() digits argument must be between 0 and 100",
                        ));
                    }
                    let text = to_fixed(f(a[0]), d as usize);
                    self.alloc_str(text)
                }
                I::ParseInt => ret_f(with_numeric_prefix(self.units(a[0]), |s| {
                    parse_int(s, f(a[1]))
                })),
                I::ParseFloat => ret_f(with_numeric_prefix(self.units(a[0]), parse_float)),
                I::HashNum => hash_num(f(a[0])),
                I::HashStr => mix(self.units(a[0]).hash()),
                I::HashRef => mix(a[0]),
                I::HashValue => match self.kind_of(a[0]) {
                    crate::ValueKind::Str => mix(self.units(a[0]).hash()),
                    crate::ValueKind::Prim(k) => {
                        let raw = *((a[0] as *const u8).add(8) as *const Raw);
                        let x = match k {
                            0 => f64::from_bits(raw),
                            1 => f32::from_bits(raw as u32) as f64,
                            2 => raw as u32 as i32 as f64,
                            3 => raw as i64 as f64,
                            4 => (raw as u8) as f64,
                            _ => return Ok(mix(raw & 1)),
                        };
                        hash_num(x)
                    }
                    _ => mix(a[0]),
                },
                I::JsonStringify
                | I::JsonParse
                | I::AnyKeys
                | I::OwnKeys
                | I::AnyHas
                | I::AnyDefine
                | I::AnyDelete
                | I::Inspect
                | I::ReflectDeepEqual => {
                    return Err(RuntimeError::new(
                        crate::ErrorKind::InternalError,
                        "a program intrinsic reached the heap",
                    ));
                }
                I::RegexCompile => ret_f(self.regex_compile(a[0], a[1])?),
                I::RegexExec => self.regex_exec(f(a[0]), a[1], f(a[2]))?,
                I::RegexExecParts => {
                    self.regex_exec_parts(f(a[0]), a[1], f(a[2]), a[3] != 0, a[4])?
                }
                I::RegexNames => self.regex_names(f(a[0]))?,
                I::RegexReplace => self.regex_replace(f(a[0]), a[1], a[2], f(a[3]))?,
                I::ArrayReserve => {
                    let cap = f(a[1]);
                    if cap.is_finite() && cap > 0.0 && cap <= u32::MAX as f64 {
                        self.array_reserve(a[0], cap as u32);
                    }
                    0
                }
                I::SetLength => {
                    self.set_length(a[0], f(a[1]))?;
                    0
                }
                I::ArrayExtra => self.array_extra(a[0]),
                I::ArraySetExtra => {
                    self.set_array_extra(a[0], a[1]);
                    a[0]
                }
                I::WeakRefNew => self.alloc_weak_ref(a[0])?,
                I::WeakRefDeref => Heap::weak_ref_deref(a[0]),
                I::EphemeronNew => self.alloc_ephemeron(a[0], a[1])?,
                I::EphemeronKey => Heap::ephemeron_key(a[0]),
                I::EphemeronVal => Heap::ephemeron_val(a[0]),
                I::EphemeronSetVal => {
                    self.ephemeron_set_val(a[0], a[1]);
                    0
                }
                I::BytesGetI8
                | I::BytesGetU8
                | I::BytesGetI16
                | I::BytesGetU16
                | I::BytesGetI32
                | I::BytesGetU32
                | I::BytesGetF32
                | I::BytesGetF64
                | I::BytesGetI64
                | I::BytesSet8
                | I::BytesSet16
                | I::BytesSet32
                | I::BytesSetF32
                | I::BytesSetF64
                | I::BytesSetI64 => crate::bytes::bytes_op(op, a)?,
                I::BytesElemSlot => crate::bytes::elem_index(f(a[0]), a[1] as u32 as i32)
                    .unwrap_or(-1) as u32 as Raw,
                I::BytesElemIndex => {
                    crate::bytes::elem_index(f(a[0]), a[1] as u32 as i32)? as u32 as Raw
                }
                I::DateNow => {
                    let ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as f64)
                        .unwrap_or(0.0);
                    ret_f(ms)
                }
                I::PerfNow => {
                    static START: std::sync::OnceLock<std::time::Instant> =
                        std::sync::OnceLock::new();
                    let start = *START.get_or_init(std::time::Instant::now);
                    ret_f(start.elapsed().as_secs_f64() * 1000.0)
                }
                I::ConsoleLog | I::ConsoleError => {
                    let text = str_ref(a[0]);
                    let err = op == I::ConsoleError;
                    // Write errors (a closed pipe) are ignored, as by
                    // Node.js's console; `println!` would panic.
                    use std::io::Write;
                    match console {
                        Some(c) => (c.0)(err, &text),
                        None if err => {
                            let _ = writeln!(std::io::stderr().lock(), "{text}");
                        }
                        None => {
                            let _ = writeln!(std::io::stdout().lock(), "{text}");
                        }
                    }
                    0
                }
            })
        }
    }
}
