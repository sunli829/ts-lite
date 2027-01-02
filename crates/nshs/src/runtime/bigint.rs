//! The arithmetic of `bigint`s that do not fit in 64 bits (those that do are
//! a field of the prelude's `__bigint`, which computes with them itself).

use std::cmp::Ordering;

/// The most bits a `bigint` has (as in V8).
const MAX_BITS: u64 = 1 << 30;

/// An integer: its sign and its magnitude, least significant part first and
/// without zeros at the end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Int {
    negative: bool,
    mag: Vec<u64>,
}

/// What [`Int::binary`] computes; the prelude numbers them so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
    Shl,
    Shr,
    And,
    Or,
    Xor,
    /// Wrapped to the unsigned, the signed integers of as many bits as the
    /// second number.
    AsUint,
    AsInt,
}

impl Op {
    pub const ALL: [Op; 13] = [
        Op::Add,
        Op::Sub,
        Op::Mul,
        Op::Div,
        Op::Rem,
        Op::Pow,
        Op::Shl,
        Op::Shr,
        Op::And,
        Op::Or,
        Op::Xor,
        Op::AsUint,
        Op::AsInt,
    ];
}

/// The result has more bits than a `bigint` can.
#[derive(Debug, PartialEq, Eq)]
pub struct TooBig;

impl From<i64> for Int {
    fn from(x: i64) -> Int {
        Int::new(x < 0, vec![x.unsigned_abs()])
    }
}

impl Int {
    fn new(negative: bool, mut mag: Vec<u64>) -> Int {
        trim(&mut mag);
        let negative = negative && !mag.is_empty();
        Int { negative, mag }
    }

    /// The integer kept as its sign and the bytes of its magnitude.
    pub fn from_bytes(negative: bool, bytes: &[u8]) -> Int {
        let (parts, _) = bytes.as_chunks::<8>();
        Int::new(
            negative,
            parts.iter().map(|&b| u64::from_le_bytes(b)).collect(),
        )
    }

    fn negated(&self) -> Int {
        Int::new(!self.negative, self.mag.clone())
    }

    /// The bytes of the magnitude.
    pub fn bytes(&self) -> Vec<u8> {
        self.mag.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    pub fn is_negative(&self) -> bool {
        self.negative
    }

    /// The integer, if it fits in 64 bits.
    pub fn small(&self) -> Option<i64> {
        match self.mag[..] {
            [] => Some(0),
            [x] if self.negative => 0i64.checked_sub_unsigned(x),
            [x] => i64::try_from(x).ok(),
            _ => None,
        }
    }

    fn bits(&self) -> u64 {
        let top = self.mag.last().map_or(0, |x| x.leading_zeros());
        self.mag.len() as u64 * 64 - u64::from(top)
    }

    /// `self op other`; the second operand of a division is not zero, that
    /// of a power or of the wrapping not negative.
    pub fn binary(&self, op: Op, other: &Int) -> Result<Int, TooBig> {
        let value = match op {
            Op::Add if self.negative == other.negative => {
                Int::new(self.negative, add(&self.mag, &other.mag))
            }
            Op::Add => match compare(&self.mag, &other.mag) {
                Ordering::Less => Int::new(other.negative, sub(&other.mag, &self.mag)),
                _ => Int::new(self.negative, sub(&self.mag, &other.mag)),
            },
            Op::Sub => return self.binary(Op::Add, &other.negated()),
            Op::Mul => {
                check(self.bits() + other.bits())?;
                Int::new(self.negative != other.negative, mul(&self.mag, &other.mag))
            }
            Op::Div => {
                let (quotient, _) = div_rem(&self.mag, &other.mag);
                Int::new(self.negative != other.negative, quotient)
            }
            Op::Rem => Int::new(self.negative, div_rem(&self.mag, &other.mag).1),
            Op::Pow => return self.pow(other),
            Op::Shl if other.negative => return self.shift_right(&other.negated()),
            Op::Shl => return self.shift_left(other),
            Op::Shr if other.negative => return self.shift_left(&other.negated()),
            Op::Shr => return self.shift_right(other),
            Op::And => self.bitwise(other, |a, b| a & b),
            Op::Or => self.bitwise(other, |a, b| a | b),
            Op::Xor => self.bitwise(other, |a, b| a ^ b),
            Op::AsUint | Op::AsInt => return self.wrapped(op == Op::AsInt, other),
        };
        check(value.bits())?;
        Ok(value)
    }

    fn pow(&self, exponent: &Int) -> Result<Int, TooBig> {
        let one = Int::from(1);
        // (Of 0, 1 and -1 any power there is.)
        if exponent.mag.is_empty() || self.mag == [1] && !self.negative {
            return Ok(one);
        }
        if self.mag.is_empty() {
            return Ok(Int::from(0));
        }
        if self.mag == [1] {
            return Ok(Int::from(if exponent.mag[0] & 1 == 0 { 1 } else { -1 }));
        }
        let [mut exponent] = exponent.mag[..] else {
            return Err(TooBig);
        };
        check((self.bits() - 1).saturating_mul(exponent))?;
        let (mut base, mut power) = (self.clone(), one);
        loop {
            if exponent & 1 == 1 {
                power = power.binary(Op::Mul, &base)?;
            }
            exponent >>= 1;
            if exponent == 0 {
                return Ok(power);
            }
            base = base.binary(Op::Mul, &base)?;
        }
    }

    fn shift_left(&self, by: &Int) -> Result<Int, TooBig> {
        if self.mag.is_empty() {
            return Ok(Int::from(0));
        }
        let by = match by.mag[..] {
            [] => return Ok(self.clone()),
            [by] => by,
            _ => return Err(TooBig),
        };
        check(self.bits().saturating_add(by))?;
        let mut mag = vec![0; (by / 64) as usize];
        let (by, mut carry) = (by % 64, 0);
        for &x in &self.mag {
            let wide = u128::from(x) << by;
            mag.push(wide as u64 | carry);
            carry = (wide >> 64) as u64;
        }
        mag.push(carry);
        Ok(Int::new(self.negative, mag))
    }

    /// (Towards negative infinity.)
    fn shift_right(&self, by: &Int) -> Result<Int, TooBig> {
        let by = match by.mag[..] {
            [] => 0,
            [by] => by,
            _ => u64::MAX,
        };
        if by >= self.bits() {
            return Ok(Int::from(if self.negative { -1 } else { 0 }));
        }
        let (skipped, rest) = self.mag.split_at((by / 64) as usize);
        let by = by % 64;
        let next = rest[1..].iter().copied().chain([0]);
        let wide = |(&x, next): (&u64, u64)| (u128::from(x) | u128::from(next) << 64) >> by;
        let mag = rest.iter().zip(next).map(|x| wide(x) as u64).collect();
        let lost = skipped.iter().any(|&x| x != 0) || rest[0] & ((1 << by) - 1) != 0;
        let value = Int::new(self.negative, mag);
        match self.negative && lost {
            true => value.binary(Op::Sub, &Int::from(1)),
            false => Ok(value),
        }
    }

    /// The `len` parts in two's complement.
    fn twos(&self, len: usize) -> Vec<u64> {
        let mut parts = self.mag.clone();
        parts.resize(len, 0);
        if self.negative {
            negate(&mut parts);
        }
        parts
    }

    fn from_twos(mut parts: Vec<u64>, negative: bool) -> Int {
        if negative {
            negate(&mut parts);
        }
        Int::new(negative, parts)
    }

    fn bitwise(&self, other: &Int, f: impl Fn(u64, u64) -> u64) -> Int {
        let len = self.mag.len().max(other.mag.len()) + 1;
        let (a, b) = (self.twos(len), other.twos(len));
        let parts: Vec<u64> = a.iter().zip(&b).map(|(&a, &b)| f(a, b)).collect();
        let negative = parts[len - 1] >> 63 == 1;
        Int::from_twos(parts, negative)
    }

    fn wrapped(&self, signed: bool, bits: &Int) -> Result<Int, TooBig> {
        let bits = match bits.mag[..] {
            [] => return Ok(Int::from(0)),
            [bits] => bits,
            _ => u64::MAX,
        };
        if bits > self.bits() && (signed || !self.negative) {
            return Ok(self.clone());
        }
        check(bits)?;
        let len = (bits as usize).div_ceil(64);
        // (With a part for the sign above.)
        let mut parts = self.twos(len.max(self.mag.len()) + 1);
        parts.truncate(len);
        let unused = len as u64 * 64 - bits;
        let top = &mut parts[len - 1];
        *top = *top << unused >> unused;
        let negative = signed && *top >> (63 - unused) & 1 == 1;
        if negative {
            *top |= !(u64::MAX >> unused);
        }
        Ok(Int::from_twos(parts, negative))
    }

    pub fn compare(&self, other: &Int) -> Ordering {
        match (self.negative, other.negative) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => compare(&self.mag, &other.mag),
            (true, true) => compare(&other.mag, &self.mag),
        }
    }

    /// An integral number (finite).
    pub fn from_number(x: f64) -> Int {
        let bits = x.abs().to_bits();
        let (exponent, fraction) = ((bits >> 52) as i64 - 1075, bits & ((1 << 52) - 1));
        let value = Int::new(x < 0.0, vec![fraction | 1 << 52]);
        match exponent {
            _ if x == 0.0 => Int::from(0),
            0.. => (value.shift_left(&Int::from(exponent))).expect("no number is too big"),
            _ => Int::new(x < 0.0, vec![x.abs() as u64]),
        }
    }

    /// The number next to it (of two as near, the even one).
    pub fn to_number(&self) -> f64 {
        let bits = self.bits();
        let magnitude = if bits <= 64 {
            self.mag.first().map_or(0.0, |&x| x as f64)
        } else if bits > 1024 {
            f64::INFINITY
        } else {
            // The 64 bits at the top, the last of them set if any below is:
            // the conversion then rounds as it would all of them.
            let below = (bits - 64) as usize;
            let (at, by) = (below / 64, below % 64);
            let high = self.mag.get(at + 1).copied().unwrap_or(0);
            let top = ((u128::from(high) << 64 | u128::from(self.mag[at])) >> by) as u64;
            let lost =
                self.mag[..at].iter().any(|&x| x != 0) || self.mag[at] & ((1 << by) - 1) != 0;
            (top | u64::from(lost)) as f64 * 2f64.powi(below as i32)
        };
        if self.negative {
            -magnitude
        } else {
            magnitude
        }
    }

    /// The digits in base `radix` (2 to 36).
    pub fn to_text(&self, radix: u32) -> String {
        if self.mag.is_empty() {
            return "0".into();
        }
        let (power, count) = chunk(radix);
        let mut digits = Vec::new();
        let mut rest = self.mag.clone();
        while !rest.is_empty() {
            let mut part = div_small(&mut rest, power);
            for _ in 0..count {
                if part == 0 && rest.is_empty() {
                    break;
                }
                let digit =
                    b"0123456789abcdefghijklmnopqrstuvwxyz"[(part % u64::from(radix)) as usize];
                digits.push(digit);
                part /= u64::from(radix);
            }
        }
        digits.extend(self.negative.then_some(b'-'));
        digits.reverse();
        String::from_utf8(digits).expect("ASCII")
    }

    /// The integer written `digits` in base `radix`; `None` if there are none
    /// or others.
    pub fn from_text(digits: impl ExactSizeIterator<Item = u16>, radix: u32) -> Option<Int> {
        let (power, count) = chunk(radix);
        let mut mag = Vec::new();
        let (mut part, mut scale, mut left) = (0u64, 1u64, count);
        let n = digits.len();
        for unit in digits {
            let digit = char::from(u8::try_from(unit).ok()?).to_digit(radix)?;
            part = part * u64::from(radix) + u64::from(digit);
            scale = scale.wrapping_mul(u64::from(radix));
            left -= 1;
            if left == 0 {
                mul_add_small(&mut mag, power, part);
                (part, scale, left) = (0, 1, count);
            }
        }
        if left != count {
            mul_add_small(&mut mag, scale, part);
        }
        (n > 0).then(|| Int::new(false, mag))
    }
}

fn check(bits: u64) -> Result<(), TooBig> {
    // (A product may have a bit less.)
    if bits > MAX_BITS + 1 {
        return Err(TooBig);
    }
    Ok(())
}

/// The greatest power of `radix` in 64 bits, and which one it is.
fn chunk(radix: u32) -> (u64, u32) {
    let radix = u64::from(radix);
    let (mut power, mut count) = (radix, 1);
    while let Some(next) = power.checked_mul(radix) {
        (power, count) = (next, count + 1);
    }
    (power, count)
}

fn trim(mag: &mut Vec<u64>) {
    let len = mag.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1);
    mag.truncate(len);
}

fn compare(a: &[u64], b: &[u64]) -> Ordering {
    (a.len().cmp(&b.len())).then_with(|| a.iter().rev().cmp(b.iter().rev()))
}

fn negate(parts: &mut [u64]) {
    let mut carry = true;
    for x in parts {
        (*x, carry) = (!*x).overflowing_add(u64::from(carry));
    }
}

fn add(a: &[u64], b: &[u64]) -> Vec<u64> {
    let (long, short) = if a.len() < b.len() { (b, a) } else { (a, b) };
    let mut sum = Vec::with_capacity(long.len() + 1);
    let mut carry = false;
    for (i, &x) in long.iter().enumerate() {
        let (x, c1) = x.overflowing_add(short.get(i).copied().unwrap_or(0));
        let (x, c2) = x.overflowing_add(u64::from(carry));
        sum.push(x);
        carry = c1 | c2;
    }
    sum.push(u64::from(carry));
    sum
}

/// `a - b`, for `a >= b`.
fn sub(a: &[u64], b: &[u64]) -> Vec<u64> {
    let mut borrow = false;
    let parts = a.iter().enumerate().map(|(i, &x)| {
        let (x, b1) = x.overflowing_sub(b.get(i).copied().unwrap_or(0));
        let (x, b2) = x.overflowing_sub(u64::from(borrow));
        borrow = b1 | b2;
        x
    });
    parts.collect()
}

fn mul(a: &[u64], b: &[u64]) -> Vec<u64> {
    let mut product = vec![0; a.len() + b.len()];
    for (i, &x) in a.iter().enumerate() {
        let mut carry = 0;
        for (to, &y) in product[i..].iter_mut().zip(b) {
            let t = u128::from(x) * u128::from(y) + u128::from(*to) + u128::from(carry);
            (*to, carry) = (t as u64, (t >> 64) as u64);
        }
        product[i + b.len()] = carry;
    }
    product
}

/// `mag = mag * by + more`.
fn mul_add_small(mag: &mut Vec<u64>, by: u64, more: u64) {
    let mut carry = more;
    for x in mag.iter_mut() {
        let t = u128::from(*x) * u128::from(by) + u128::from(carry);
        (*x, carry) = (t as u64, (t >> 64) as u64);
    }
    if carry != 0 {
        mag.push(carry);
    }
}

/// `high * 2^64 + low` divided by `by`, which is greater than `high`, and the
/// remainder: in two halves, as in Hacker's Delight (the compiler's division
/// of 128 bits is a loop).
fn div_wide(high: u64, low: u64, by: u64) -> (u64, u64) {
    const HALF: u64 = 1 << 32;
    let shift = by.leading_zeros();
    let (by, wide) = (
        by << shift,
        (u128::from(high) << 64 | u128::from(low)) << shift,
    );
    let (by_high, by_low) = (by >> 32, by % HALF);
    // The next half of the quotient, and what is left with one more half of
    // the dividend.
    let step = |rest: u64, half: u64| {
        let (mut digit, mut left) = (rest / by_high, rest % by_high);
        while digit >= HALF || digit * by_low > left * HALF + half {
            digit -= 1;
            left += by_high;
            if left >= HALF {
                break;
            }
        }
        let rest =
            (rest.wrapping_mul(HALF).wrapping_add(half)).wrapping_sub(digit.wrapping_mul(by));
        (digit, rest)
    };
    let low = wide as u64;
    let (first, rest) = step((wide >> 64) as u64, low >> 32);
    let (second, rest) = step(rest, low % HALF);
    (first * HALF + second, rest >> shift)
}

/// Divides `mag` by `by`; gives the remainder.
fn div_small(mag: &mut Vec<u64>, by: u64) -> u64 {
    let mut rest = 0;
    for x in mag.iter_mut().rev() {
        (*x, rest) = div_wide(rest, *x, by);
    }
    trim(mag);
    rest
}

/// The quotient and the remainder (Knuth, volume 2, 4.3.1, algorithm D).
fn div_rem(a: &[u64], b: &[u64]) -> (Vec<u64>, Vec<u64>) {
    if compare(a, b) == Ordering::Less {
        return (Vec::new(), a.to_vec());
    }
    if let [b] = *b {
        let mut quotient = a.to_vec();
        let rest = div_small(&mut quotient, b);
        return (quotient, vec![rest]);
    }
    // So that the highest bit of the divisor is set.
    let n = b.len();
    let shift = b[n - 1].leading_zeros();
    let shifted = |x: &[u64]| {
        let mut out = Vec::with_capacity(x.len() + 1);
        let mut carry = 0;
        for &x in x {
            let wide = u128::from(x) << shift;
            out.push(wide as u64 | carry);
            carry = (wide >> 64) as u64;
        }
        out.push(carry);
        out
    };
    let (mut rest, divisor) = (shifted(a), shifted(b));
    let (high, next) = (divisor[n - 1], u128::from(divisor[n - 2]));
    let mut quotient = vec![0; a.len() - n + 1];
    for j in (0..quotient.len()).rev() {
        let (top, second) = (rest[j + n], rest[j + n - 1]);
        // (The digit may be up to 2 too great. Once what is left has more
        // than 64 bits, it is not.)
        let (mut digit, mut left, mut over) = if top < high {
            let (digit, left) = div_wide(top, second, high);
            (digit, left, false)
        } else {
            let (left, over) = second.overflowing_add(high);
            (u64::MAX, left, over)
        };
        let third = u128::from(rest[j + n - 2]);
        while !over && u128::from(digit) * next > u128::from(left) << 64 | third {
            digit -= 1;
            (left, over) = left.overflowing_add(high);
        }
        // rest[j..] -= digit * divisor
        let (mut carry, mut borrow) = (0u128, false);
        for i in 0..=n {
            let t = u128::from(digit) * u128::from(divisor[i]) + carry;
            carry = t >> 64;
            let (x, b1) = rest[j + i].overflowing_sub(t as u64);
            let (x, b2) = x.overflowing_sub(u64::from(borrow));
            rest[j + i] = x;
            borrow = b1 | b2;
        }
        if borrow {
            // (One too many.)
            digit -= 1;
            let mut carry = false;
            for i in 0..=n {
                let (x, c1) = rest[j + i].overflowing_add(divisor[i]);
                let (x, c2) = x.overflowing_add(u64::from(carry));
                rest[j + i] = x;
                carry = c1 | c2;
            }
        }
        quotient[j] = digit;
    }
    rest.truncate(n);
    let back = (0..n).map(|i| {
        let high = rest.get(i + 1).copied().unwrap_or(0);
        ((u128::from(high) << 64 | u128::from(rest[i])) >> shift) as u64
    });
    (quotient, back.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Integers of up to 20 parts, many of them at the edges of one.
    fn numbers() -> Vec<Int> {
        let mut x = 88_172_645_463_325_252u64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let mut numbers = vec![Int::from(0), Int::from(1), Int::from(i64::MIN)];
        for len in (1..=6).chain([20]) {
            for _ in 0..6 {
                let part = |r: u64| match r % 5 {
                    0 => 0,
                    1 => u64::MAX,
                    2 => 1 << 63,
                    _ => r,
                };
                let mag = (0..len).map(|_| part(next())).collect();
                numbers.push(Int::new(next() % 2 == 0, mag));
            }
        }
        numbers
    }

    #[test]
    fn operations_agree_with_each_other() {
        let op = |a: &Int, op, b: &Int| a.binary(op, b).expect("not too big");
        let numbers = numbers();
        for a in &numbers {
            for b in &numbers {
                let sum = op(a, Op::Add, b);
                assert_eq!(&op(&sum, Op::Sub, b), a);
                let product = op(a, Op::Mul, b);
                assert_eq!(product, op(b, Op::Mul, a));
                if !b.mag.is_empty() {
                    let (quotient, rest) = (op(a, Op::Div, b), op(a, Op::Rem, b));
                    assert_eq!(compare(&rest.mag, &b.mag), Ordering::Less);
                    assert_eq!(&op(&op(&quotient, Op::Mul, b), Op::Add, &rest), a);
                    assert_eq!(&op(&product, Op::Div, b), a);
                }
                // a + b = (a ^ b) + 2 (a & b), a | b = (a ^ b) + (a & b)
                let (and, xor) = (op(a, Op::And, b), op(a, Op::Xor, b));
                assert_eq!(op(&xor, Op::Add, &op(&and, Op::Shl, &Int::from(1))), sum);
                assert_eq!(op(&xor, Op::Add, &and), op(a, Op::Or, b));
                let order = op(a, Op::Sub, b);
                let order = Int::from(0).compare(&order).reverse();
                assert_eq!(a.compare(b), order);
            }
            for by in [0, 1, 63, 64, 65, 130] {
                let by = Int::from(by);
                let power = op(&Int::from(2), Op::Pow, &by);
                let up = op(a, Op::Shl, &by);
                assert_eq!(up, op(a, Op::Mul, &power));
                assert_eq!(&op(&up, Op::Shr, &by), a);
                let low = op(a, Op::AsUint, &by);
                let high = op(&op(a, Op::Shr, &by), Op::Shl, &by);
                assert_eq!(&op(&high, Op::Add, &low), a);
            }
            for radix in [2, 10, 36] {
                let text = a.to_text(radix);
                let digits = text.trim_start_matches('-').encode_utf16();
                let digits: Vec<u16> = digits.collect();
                let back = Int::from_text(digits.into_iter(), radix).expect("digits");
                assert_eq!(Int::new(text.starts_with('-'), back.mag), *a);
            }
            assert_eq!(
                a.to_number(),
                a.to_text(10).parse::<f64>().expect("a number")
            );
            assert_eq!(&Int::from_bytes(a.is_negative(), &a.bytes()), a);
        }
    }

    #[test]
    fn too_big_is_an_error() {
        let two = Int::from(2);
        let many = Int::from(1 << 31);
        assert_eq!(two.binary(Op::Pow, &many), Err(TooBig));
        assert_eq!(two.binary(Op::Shl, &many), Err(TooBig));
        assert_eq!(Int::from(0).binary(Op::Shl, &many), Ok(Int::from(0)));
        assert_eq!(Int::from(-1).binary(Op::Pow, &many), Ok(Int::from(1)));
    }
}
