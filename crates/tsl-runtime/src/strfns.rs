//! String and number functions of the standard library (S2), called
//! through [`Heap::intrinsic`] by the interpreter and native code.
//!
//! Strings are UTF-8 and indices count bytes (as `length` and `s[i]` do);
//! an index inside a character is moved back to its start.

use tsl_hir::Intrinsic;

use crate::{
    array::{ElemLayout, PRIM_REF},
    num, str_ref, Heap, Raw, RuntimeError,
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

/// ECMAScript `ToIntegerOrInfinity` of an index, clamped to `0..=len`
/// (negative values count from the end when `from_end`).
fn clamp_index(x: f64, len: usize, from_end: bool) -> usize {
    let x = if x.is_nan() { 0.0 } else { x.trunc() };
    let x = if from_end && x < 0.0 {
        len as f64 + x
    } else {
        x
    };
    x.clamp(0.0, len as f64) as usize
}

/// The start of the character containing byte `i`.
fn boundary(s: &str, mut i: usize) -> usize {
    while i < s.len() && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// `undefined` arguments are passed as NaN; for optional end indices.
fn opt(x: f64, default: usize, len: usize, from_end: bool) -> usize {
    if x.is_nan() {
        default
    } else {
        clamp_index(x, len, from_end)
    }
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

fn hash_str(s: &str) -> Raw {
    // FNV-1a.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    mix(h)
}

fn js_whitespace(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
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

fn parse_int(s: &str, radix: f64) -> f64 {
    let s = s.trim_start_matches(js_whitespace);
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
    let s = s.trim_start_matches(js_whitespace);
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

fn pad(s: &str, len: f64, fill: &str, start: bool) -> String {
    let target = if len.is_nan() {
        0
    } else {
        len.clamp(0.0, 1e9) as usize
    };
    if target <= s.len() || fill.is_empty() {
        return s.to_string();
    }
    let need = target - s.len();
    let mut padding = String::with_capacity(need);
    while padding.len() < need {
        padding.push_str(fill);
    }
    let cut = boundary(&padding, need);
    padding.truncate(cut);
    if start {
        padding + s
    } else {
        s.to_string() + &padding
    }
}

impl Heap {
    fn str_array(&mut self, parts: Vec<String>) -> Raw {
        let layout = ElemLayout {
            size: 8,
            is_ref: true,
            prim: PRIM_REF,
        };
        let arr = self.alloc_array(layout, parts.len() as u32);
        for (i, p) in parts.into_iter().enumerate() {
            let s = self.alloc_str(p);
            // SAFETY: `arr` was just allocated with this many elements.
            unsafe { crate::array::array_set(arr, i as i64, s) };
        }
        arr
    }

    /// Runs a standard library function. Numbers are passed and returned
    /// as `f64` bits, booleans as 0 / 1, absent optional
    /// arguments as NaN (numbers) or 0 (strings).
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
        // SAFETY: guaranteed by the caller.
        let s = |i: usize| unsafe { str_ref(a[i]) };
        Ok(match op {
            I::StrCharAt => {
                let t = s(0);
                let i = f(a[1]);
                let i = if i.is_nan() { 0.0 } else { i.trunc() };
                let piece = if i >= 0.0 && (i as usize) < t.len() && t.is_char_boundary(i as usize)
                {
                    t[i as usize..]
                        .chars()
                        .next()
                        .map(String::from)
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                self.alloc_str(piece)
            }
            I::StrCharCodeAt | I::StrCodePointAt => {
                let t = s(0);
                let i = f(a[1]);
                let i = if i.is_nan() { 0.0 } else { i.trunc() };
                let r = if i < 0.0 || i as usize >= t.len() {
                    f64::NAN
                } else if op == I::StrCharCodeAt {
                    t.as_bytes()[i as usize] as f64
                } else if t.is_char_boundary(i as usize) {
                    t[i as usize..]
                        .chars()
                        .next()
                        .map_or(f64::NAN, |c| c as u32 as f64)
                } else {
                    f64::NAN
                };
                ret_f(r)
            }
            I::StrAt => {
                let t = s(0);
                let x = f(a[1]);
                let x = if x.is_nan() { 0.0 } else { x.trunc() };
                let i = if x < 0.0 { t.len() as f64 + x } else { x };
                if i < 0.0 || i as usize >= t.len() {
                    0
                } else {
                    let i = boundary(t, i as usize);
                    let c = t[i..].chars().next().map(String::from).unwrap_or_default();
                    self.alloc_str(c)
                }
            }
            I::StrIndexOf | I::StrIncludes => {
                let (t, sub) = (s(0), s(1));
                let from = boundary(t, opt(f(a[2]), 0, t.len(), false));
                let found = t[from..].find(sub).map(|p| (p + from) as i64);
                if op == I::StrIncludes {
                    found.is_some() as Raw
                } else {
                    ret_f(found.unwrap_or(-1) as f64)
                }
            }
            I::StrLastIndexOf => {
                let (t, sub) = (s(0), s(1));
                let from = opt(f(a[2]), t.len(), t.len(), false);
                let end = boundary(t, (from + sub.len()).min(t.len()));
                ret_f(t[..end].rfind(sub).map(|p| p as i64).unwrap_or(-1) as f64)
            }
            I::StrStartsWith => {
                let (t, sub) = (s(0), s(1));
                let at = boundary(t, opt(f(a[2]), 0, t.len(), false));
                t[at..].starts_with(sub) as Raw
            }
            I::StrEndsWith => {
                let (t, sub) = (s(0), s(1));
                let end = boundary(t, opt(f(a[2]), t.len(), t.len(), false));
                t[..end].ends_with(sub) as Raw
            }
            I::StrSlice => {
                let t = s(0);
                let start = boundary(t, clamp_index(f(a[1]), t.len(), true));
                let end = boundary(t, opt(f(a[2]), t.len(), t.len(), true));
                let piece = if start < end { &t[start..end] } else { "" };
                let piece = piece.to_string();
                self.alloc_str(piece)
            }
            I::StrSubstring => {
                let t = s(0);
                let x = boundary(t, clamp_index(f(a[1]), t.len(), false));
                let y = boundary(t, opt(f(a[2]), t.len(), t.len(), false));
                let piece = t[x.min(y)..x.max(y)].to_string();
                self.alloc_str(piece)
            }
            I::StrUpper => {
                let r = s(0).to_uppercase();
                self.alloc_str(r)
            }
            I::StrLower => {
                let r = s(0).to_lowercase();
                self.alloc_str(r)
            }
            I::StrTrim => {
                let r = s(0).trim_matches(js_whitespace).to_string();
                self.alloc_str(r)
            }
            I::StrTrimStart => {
                let r = s(0).trim_start_matches(js_whitespace).to_string();
                self.alloc_str(r)
            }
            I::StrTrimEnd => {
                let r = s(0).trim_end_matches(js_whitespace).to_string();
                self.alloc_str(r)
            }
            I::StrPadStart | I::StrPadEnd => {
                let fill = if a[2] == 0 { " " } else { s(2) };
                let r = pad(s(0), f(a[1]), fill, op == I::StrPadStart);
                self.alloc_str(r)
            }
            I::StrRepeat => {
                let n = f(a[1]);
                let n = if n.is_nan() { 0.0 } else { n.trunc() };
                if n < 0.0 || n.is_infinite() {
                    return Err(RuntimeError::range(format!("Invalid count value: {n}")));
                }
                let t = s(0);
                if (t.len() as f64) * n > (1u64 << 30) as f64 {
                    return Err(RuntimeError::range("Invalid string length"));
                }
                let r = t.repeat(n as usize);
                self.alloc_str(r)
            }
            I::StrSplit => {
                let t = s(0);
                let limit = f(a[2]);
                let limit = if limit.is_nan() {
                    u32::MAX as usize
                } else {
                    num::f64_to_i64(limit) as u32 as usize
                };
                let parts: Vec<String> = if a[1] == 0 {
                    vec![t.to_string()]
                } else {
                    let sep = s(1);
                    if sep.is_empty() {
                        t.chars().map(String::from).collect()
                    } else {
                        t.split(sep).map(String::from).collect()
                    }
                };
                let parts = parts.into_iter().take(limit).collect();
                self.str_array(parts)
            }
            I::StrReplace | I::StrReplaceAll => {
                let (t, from, to) = (s(0), s(1), s(2));
                let r = if op == I::StrReplace {
                    t.replacen(from, to, 1)
                } else if from.is_empty() {
                    // Between every character, and at both ends.
                    let mut out = String::from(to);
                    for c in t.chars() {
                        out.push(c);
                        out.push_str(to);
                    }
                    out
                } else {
                    t.replace(from, to)
                };
                self.alloc_str(r)
            }
            I::StrCompare => {
                let c = s(0).cmp(s(1)) as i8;
                ret_f(c as f64)
            }
            I::StrFromCode => {
                let x = f(a[0]);
                let code = if x.is_nan() {
                    0
                } else {
                    num::f64_to_i64(x) as u32
                };
                let c = char::from_u32(code).unwrap_or('\u{fffd}');
                self.alloc_str(c.to_string())
            }
            I::NumToString => {
                let r = f(a[1]);
                let radix = if r.is_nan() { 10 } else { num::f64_to_i32(r) };
                if !(2..=36).contains(&radix) {
                    return Err(RuntimeError::range(
                        "toString() radix must be between 2 and 36",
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
            I::ParseInt => ret_f(parse_int(s(0), f(a[1]))),
            I::ParseFloat => ret_f(parse_float(s(0))),
            I::HashNum => hash_num(f(a[0])),
            I::HashStr => hash_str(s(0)),
            I::HashRef => mix(a[0]),
            I::HashValue => match self.kind_of(a[0]) {
                crate::ValueKind::Null => 0,
                crate::ValueKind::Str => hash_str(s(0)),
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
            I::JsonStringify | I::JsonParse | I::AnyKeys | I::Inspect => {
                return Err(RuntimeError::new(
                    crate::ErrorKind::InternalError,
                    "a program intrinsic reached the heap",
                ));
            }
            I::DateNow => {
                let ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as f64)
                    .unwrap_or(0.0);
                ret_f(ms)
            }
            I::PerfNow => {
                static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
                let start = *START.get_or_init(std::time::Instant::now);
                ret_f(start.elapsed().as_secs_f64() * 1000.0)
            }
            I::ConsoleLog | I::ConsoleError => {
                let text = s(0);
                let err = op == I::ConsoleError;
                match console {
                    Some(c) => (c.0)(err, text),
                    None if err => eprintln!("{text}"),
                    None => println!("{text}"),
                }
                0
            }
        })
    }
}
