//! Numeric conversions and formatting.

/// Formats a `number` the way JavaScript's `Number.prototype.toString`
/// does.
pub fn f64_to_string(v: f64) -> String {
    if let Some(text) = missing_f64_text(v) {
        return text.into();
    }
    let mut buf = ryu_js::Buffer::new();
    buf.format(v).to_string()
}

/// `a === b` on `number` slots: as for doubles, except that `undefined`
/// equals `undefined` and `null` equals `null` ([`crate::UNDEFINED_F64`]).
#[inline]
pub fn f64_eq(a: f64, b: f64) -> bool {
    a == b || (a.is_nan() && a.to_bits() == b.to_bits() && missing_f64_text(a).is_some())
}

/// `"undefined"` / `"null"` for those values in a `number` slot
/// ([`crate::UNDEFINED_F64`], [`crate::NULL_F64`]).
#[inline]
pub fn missing_f64_text(v: f64) -> Option<&'static str> {
    if !v.is_nan() {
        return None;
    }
    match v.to_bits() {
        crate::UNDEFINED_F64 => Some("undefined"),
        crate::NULL_F64 => Some("null"),
        _ => None,
    }
}

const DIGITS_2: &[u8; 200] = b"0001020304050607080910111213141516171819\
2021222324252627282930313233343536373839\
4041424344454647484950515253545556575859\
6061626364656667686970717273747576777879\
8081828384858687888990919293949596979899";

/// Writes the decimal digits of `v` into `dst` (which must have at least 20
/// bytes) and returns the number of bytes written.
#[inline]
pub fn write_i64_buf(dst: &mut [u8], v: i64) -> usize {
    let mut digits = [0u8; 20];
    let mut n = v.unsigned_abs();
    let mut i = digits.len();
    while n >= 100 {
        let pair = ((n % 100) as usize) * 2;
        n /= 100;
        i -= 2;
        digits[i] = DIGITS_2[pair];
        digits[i + 1] = DIGITS_2[pair + 1];
    }
    if n >= 10 {
        let pair = (n as usize) * 2;
        i -= 2;
        digits[i] = DIGITS_2[pair];
        digits[i + 1] = DIGITS_2[pair + 1];
    } else {
        i -= 1;
        digits[i] = b'0' + n as u8;
    }
    let mut out = 0;
    if v < 0 {
        dst[0] = b'-';
        out = 1;
    }
    let len = digits.len() - i;
    dst[out..out + len].copy_from_slice(&digits[i..]);
    out + len
}

/// Appends the decimal digits of `v`.
#[inline]
pub fn push_i64(buf: &mut Vec<u8>, v: i64) {
    let mut tmp = [0u8; 21];
    let n = write_i64_buf(&mut tmp, v);
    buf.extend_from_slice(&tmp[..n]);
}

/// Appends a `number` formatted as by [`f64_to_string`].
pub fn push_f64(buf: &mut Vec<u8>, v: f64) {
    // Integers below 2^53 print as their digits (`-0` as "0").
    if v.fract() == 0.0 && v.abs() < 9_007_199_254_740_992.0 {
        push_i64(buf, v as i64);
    } else if let Some(text) = missing_f64_text(v) {
        buf.extend_from_slice(text.as_bytes());
    } else {
        let mut b = ryu_js::Buffer::new();
        buf.extend_from_slice(b.format(v).as_bytes());
    }
}

/// An element index from a `number`: -1 (out of bounds) unless it is an
/// integer in the `i32` range (a non-integer key is not an element in
/// JavaScript either).
#[inline]
pub fn f64_to_index(x: f64) -> i32 {
    if x.fract() == 0.0 && (i32::MIN as f64..=i32::MAX as f64).contains(&x) {
        x as i32
    } else {
        -1
    }
}

/// Formats an `f32` with the shortest representation that round-trips.
pub fn f32_to_string(v: f32) -> String {
    if v.is_nan() {
        "NaN".to_string()
    } else if v.is_infinite() {
        if v > 0.0 { "Infinity" } else { "-Infinity" }.to_string()
    } else if v == 0.0 {
        "0".to_string()
    } else {
        format!("{v}")
    }
}

/// `ToInt32`: truncates toward zero and wraps modulo 2^32; NaN and
/// infinities give 0.
pub fn f64_to_i32(v: f64) -> i32 {
    if !v.is_finite() {
        return 0;
    }
    let t = v.trunc();
    if t >= i32::MIN as f64 && t <= i32::MAX as f64 {
        return t as i32;
    }
    t.rem_euclid(4_294_967_296.0) as u32 as i32
}

/// Truncates toward zero and wraps modulo 2^64; NaN and infinities give 0.
pub fn f64_to_i64(v: f64) -> i64 {
    if !v.is_finite() {
        return 0;
    }
    let t = v.trunc();
    // 2^63 is exactly representable; values in [-2^63, 2^63) convert.
    if (-9.223_372_036_854_776e18..9.223_372_036_854_776e18).contains(&t) {
        return t as i64;
    }
    let m = t.rem_euclid(18_446_744_073_709_551_616.0);
    m as u64 as i64
}

/// `**` with JavaScript semantics (which differ from `powf` for a few
/// special cases).
pub fn js_pow(base: f64, exp: f64) -> f64 {
    if exp.is_nan() || (base.abs() == 1.0 && exp.is_infinite()) {
        return f64::NAN;
    }
    base.powf(exp)
}

fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{9}' | '\u{a}' | '\u{b}' | '\u{c}' | '\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// `Number(string)`: the string must be a numeric literal, possibly
/// surrounded by whitespace; anything else gives NaN.
pub fn str_to_f64(s: &str) -> f64 {
    let s = s.trim_matches(is_js_whitespace);
    if s.is_empty() {
        return 0.0;
    }
    let radix = |p: &str, r: u32| -> f64 {
        if p.is_empty() || !p.chars().all(|c| c.is_digit(r)) {
            return f64::NAN;
        }
        p.chars()
            .fold(0.0, |acc, c| acc * r as f64 + c.to_digit(r).unwrap() as f64)
    };
    if let Some(p) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return radix(p, 16);
    }
    if let Some(p) = s.strip_prefix("0o").or_else(|| s.strip_prefix("0O")) {
        return radix(p, 8);
    }
    if let Some(p) = s.strip_prefix("0b").or_else(|| s.strip_prefix("0B")) {
        return radix(p, 2);
    }
    let (sign, body) = match s.as_bytes()[0] {
        b'+' => (1.0, &s[1..]),
        b'-' => (-1.0, &s[1..]),
        _ => (1.0, s),
    };
    if body == "Infinity" {
        return sign * f64::INFINITY;
    }
    // Rust accepts a few spellings JavaScript does not (`inf`, `nan`, ...);
    // only digits, one dot and an exponent are allowed here.
    let valid = !body.is_empty()
        && body
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'))
        && body
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit() || c == '.');
    if !valid {
        return f64::NAN;
    }
    match body.parse::<f64>() {
        Ok(v) => sign * v,
        Err(_) => f64::NAN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_like_javascript() {
        assert_eq!(f64_to_string(1.0), "1");
        assert_eq!(f64_to_string(-0.0), "0");
        assert_eq!(f64_to_string(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(f64_to_string(1e21), "1e+21");
        assert_eq!(f64_to_string(f64::NAN), "NaN");
        assert_eq!(f64_to_string(f64::NEG_INFINITY), "-Infinity");
        assert_eq!(f32_to_string(0.1), "0.1");
        assert_eq!(f32_to_string(2.0), "2");
    }

    #[test]
    fn to_int32_wraps() {
        assert_eq!(f64_to_i32(2147483648.0), -2147483648);
        assert_eq!(f64_to_i32(-1.9), -1);
        assert_eq!(f64_to_i32(4294967297.0), 1);
        assert_eq!(f64_to_i32(f64::NAN), 0);
        assert_eq!(f64_to_i64(1e19), 1e19 as u64 as i64);
    }

    #[test]
    fn parses_numbers() {
        assert_eq!(str_to_f64("  42 "), 42.0);
        assert_eq!(str_to_f64(""), 0.0);
        assert_eq!(str_to_f64("0x1f"), 31.0);
        assert_eq!(str_to_f64("-1.5e3"), -1500.0);
        assert_eq!(str_to_f64(".5"), 0.5);
        assert_eq!(str_to_f64("-Infinity"), f64::NEG_INFINITY);
        assert!(str_to_f64("12px").is_nan());
        assert!(str_to_f64("inf").is_nan());
    }

    #[test]
    fn pow_special_cases() {
        assert!(js_pow(1.0, f64::NAN).is_nan());
        assert!(js_pow(-1.0, f64::INFINITY).is_nan());
        assert_eq!(js_pow(2.0, 10.0), 1024.0);
    }
}
