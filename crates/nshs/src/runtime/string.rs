//! Strings (compatibility stage C2), represented as in V8:
//!
//! - **one-byte** sequential strings: every code unit is at most `0xFF`
//!   (Latin-1, which includes ASCII), stored one byte per unit;
//! - **two-byte** sequential strings: UTF-16 code units;
//! - **cons** strings: the concatenation of two strings (`a + b` of 13 or more
//!   units), flattened into a sequential string the first time their units are
//!   needed (the cons then points to the flat string);
//! - **sliced** strings: a view of 13 or more units into a sequential string
//!   (`slice`, `substring`, ...).
//!
//! Lengths and indices count UTF-16 code units, as in JavaScript; the
//! header `aux` of every string is its length. Strings may hold unpaired
//! surrogates; converting to Rust `str` replaces them with U+FFFD.

use std::borrow::Cow;

use crate::runtime::{Heap, Raw};

/// Type ids of the string representations (fixed by the registration
/// order in [`Heap::new`]).
pub const STR_ONE_TY: u32 = 0;
pub const STR_TWO_TY: u32 = 15;
pub const STR_CONS_TY: u32 = 16;
pub const STR_SLICE_TY: u32 = 17;

/// Whether `t` is the type id of a string.
pub fn is_str_type(t: u32) -> bool {
    t == STR_ONE_TY || (STR_TWO_TY..=STR_SLICE_TY).contains(&t)
}

/// Concatenations at least this long are cons strings.
pub const MIN_CONS_LENGTH: usize = 13;
/// Substrings at least this long are sliced strings.
pub const MIN_SLICE_LENGTH: usize = 13;
/// Bytes of the shared strings every heap holds (257 16-byte objects:
/// the one-unit strings up to `0xFF` and `""`).
pub const SHARED_BYTES: usize = 257 * 16;
/// The longest string (in code units), as V8's limit.
pub const MAX_LENGTH: usize = (1 << 29) - 24;

const HDR: usize = crate::gc::HEADER_SIZE;
/// Cons strings: the first and second part; the second is 0 once the cons
/// is flattened (the first is then the flat string).
const CONS_FIRST: usize = HDR;
const CONS_SECOND: usize = HDR + 8;
/// Sliced strings: the sequential parent and the offset in it.
const SLICE_PARENT: usize = HDR;
const SLICE_OFFSET: usize = HDR + 8;

/// The code units of a flat string.
#[derive(Clone, Copy, Debug)]
pub enum Units<'a> {
    One(&'a [u8]),
    Two(&'a [u16]),
}

/// The first index of `unit` in `text`.
fn unit_position(text: &[u16], unit: u16) -> Option<usize> {
    const WIDTH: usize = 32;
    let (chunks, rest) = text.as_chunks::<WIDTH>();
    // (Without a way out in the middle, this is compiled to a few vector
    // instructions.)
    let has = |c: &[u16; WIDTH]| c.iter().fold(false, |found, &u| found | (u == unit));
    let (at, units) = match chunks.iter().position(has) {
        Some(i) => (i * WIDTH, &chunks[i][..]),
        None => (chunks.len() * WIDTH, rest),
    };
    Some(at + units.iter().position(|&u| u == unit)?)
}

/// The first index `>= from` where `pat`, which is not empty, occurs in
/// `text`, which is as long at least.
fn find_units<P: Copy + Into<u16>>(text: &[u16], pat: &[P], from: usize) -> Option<usize> {
    let (&first, rest) = pat.split_first()?;
    let (first, last) = (first.into(), text.len() - pat.len());
    let mut at = from;
    while at <= last {
        // (A call for each place would take longer where the first unit is
        // repeated.)
        if text[at] != first {
            at += unit_position(&text[at..=last], first)?;
        }
        if text[at + 1..]
            .iter()
            .zip(rest)
            .all(|(&t, &p)| t == p.into())
        {
            return Some(at);
        }
        at += 1;
    }
    None
}

impl<'a> Units<'a> {
    pub fn len(&self) -> usize {
        match self {
            Units::One(b) => b.len(),
            Units::Two(u) => u.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The unit at `i` (which must be in bounds).
    pub fn at(&self, i: usize) -> u16 {
        match self {
            Units::One(b) => b[i] as u16,
            Units::Two(u) => u[i],
        }
    }

    pub fn slice(&self, start: usize, end: usize) -> Units<'a> {
        match self {
            Units::One(b) => Units::One(&b[start..end]),
            Units::Two(u) => Units::Two(&u[start..end]),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = u16> + 'a {
        let this = *self;
        (0..this.len()).map(move |i| this.at(i))
    }

    /// The code point starting at `i` and its length in units (an
    /// unpaired surrogate is itself, with length 1).
    pub fn code_point_at(&self, i: usize) -> (u32, usize) {
        let c = self.at(i);
        if (0xD800..0xDC00).contains(&c) && i + 1 < self.len() {
            let d = self.at(i + 1);
            if (0xDC00..0xE000).contains(&d) {
                return (
                    0x10000 + (((c as u32) - 0xD800) << 10) + ((d as u32) - 0xDC00),
                    2,
                );
            }
        }
        (c as u32, 1)
    }

    /// As a Rust string (unpaired surrogates become U+FFFD).
    pub fn to_string_lossy(&self) -> String {
        match self {
            Units::One(b) => {
                if b.is_ascii() {
                    // SAFETY: ASCII is valid UTF-8.
                    unsafe { std::str::from_utf8_unchecked(b) }.to_string()
                } else {
                    b.iter().map(|&c| c as char).collect()
                }
            }
            Units::Two(u) => String::from_utf16_lossy(u),
        }
    }

    #[inline]
    pub fn eq_units(&self, other: &Units<'_>) -> bool {
        match (self, other) {
            (Units::One(a), Units::One(b)) => a == b,
            (Units::Two(a), Units::Two(b)) => a == b,
            _ => self.len() == other.len() && self.iter().eq(other.iter()),
        }
    }

    /// Compares by code units, as JavaScript's `<` on strings.
    #[inline]
    pub fn cmp_units(&self, other: &Units<'_>) -> std::cmp::Ordering {
        match (self, other) {
            (Units::One(a), Units::One(b)) => a.cmp(b),
            (Units::Two(a), Units::Two(b)) => a.cmp(b),
            _ => self.iter().cmp(other.iter()),
        }
    }

    pub fn starts_with_at(&self, pat: &Units<'_>, at: usize) -> bool {
        at + pat.len() <= self.len() && (0..pat.len()).all(|j| self.at(at + j) == pat.at(j))
    }

    /// The first index `>= from` where `pat` occurs.
    pub fn index_of(&self, pat: &Units<'_>, from: usize) -> Option<usize> {
        let (n, m) = (self.len(), pat.len());
        if from > n || m > n - from {
            return None;
        }
        if m == 0 {
            return Some(from);
        }
        if let (Units::One(h), Units::One(p)) = (self, pat) {
            let found = match p {
                [unit] => memchr::memchr(*unit, &h[from..]),
                _ => memchr::memmem::find(&h[from..], p),
            };
            return found.map(|i| i + from);
        }
        let Units::Two(h) = self else {
            return (from..=n - m).find(|&i| self.starts_with_at(pat, i));
        };
        match pat {
            Units::One(p) => find_units(h, p, from),
            Units::Two(p) => find_units(h, p, from),
        }
    }

    /// The last index `<= from` where `pat` occurs.
    pub fn last_index_of(&self, pat: &Units<'_>, from: usize) -> Option<usize> {
        let (n, m) = (self.len(), pat.len());
        if m > n {
            return None;
        }
        let start = from.min(n - m);
        (0..=start).rev().find(|&i| self.starts_with_at(pat, i))
    }

    /// Fast hash over the code units (identical for every representation).
    #[inline]
    pub fn hash(&self) -> u64 {
        match *self {
            Units::One(b) => hash_bytes(b),
            Units::Two(w) => hash_units_two(w),
        }
    }
}

const HASH_K: u64 = 0x517c_c1b7_2722_0a95;

#[inline]
fn hash_bytes(b: &[u8]) -> u64 {
    let mut h: u64 = (b.len() as u64).wrapping_mul(HASH_K);
    let mut i = 0;
    let len = b.len();
    while i + 8 <= len {
        // SAFETY: `i + 8 <= len`.
        let word = unsafe { (b.as_ptr().add(i) as *const u64).read_unaligned() };
        h = (h.rotate_left(5) ^ word).wrapping_mul(HASH_K);
        i += 8;
    }
    if i + 4 <= len {
        // SAFETY: `i + 4 <= len`.
        let word = unsafe { (b.as_ptr().add(i) as *const u32).read_unaligned() } as u64;
        h = (h.rotate_left(5) ^ word).wrapping_mul(HASH_K);
        i += 4;
    }
    while i < len {
        h = (h.rotate_left(5) ^ b[i] as u64).wrapping_mul(HASH_K);
        i += 1;
    }
    h
}

fn hash_units_two(w: &[u16]) -> u64 {
    if w.iter().all(|&c| c <= 0xFF) {
        let mut h: u64 = (w.len() as u64).wrapping_mul(HASH_K);
        let mut i = 0;
        let len = w.len();
        while i + 8 <= len {
            let bytes = [
                w[i] as u8,
                w[i + 1] as u8,
                w[i + 2] as u8,
                w[i + 3] as u8,
                w[i + 4] as u8,
                w[i + 5] as u8,
                w[i + 6] as u8,
                w[i + 7] as u8,
            ];
            let word = u64::from_ne_bytes(bytes);
            h = (h.rotate_left(5) ^ word).wrapping_mul(HASH_K);
            i += 8;
        }
        if i + 4 <= len {
            let bytes = [w[i] as u8, w[i + 1] as u8, w[i + 2] as u8, w[i + 3] as u8];
            let word = u32::from_ne_bytes(bytes) as u64;
            h = (h.rotate_left(5) ^ word).wrapping_mul(HASH_K);
            i += 4;
        }
        while i < len {
            h = (h.rotate_left(5) ^ w[i] as u64).wrapping_mul(HASH_K);
            i += 1;
        }
        return h;
    }
    let mut h: u64 = (w.len() as u64).wrapping_mul(HASH_K) ^ 0x9e37_79b9_7f4a_7c15;
    for &u in w {
        h = (h.rotate_left(5) ^ u as u64).wrapping_mul(HASH_K);
    }
    h
}

/// Mixes a 64-bit hash into a non-negative 31-bit hash code (matching `Map`).
#[inline]
pub fn hash_mix(mut x: u64) -> u32 {
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    (x as u32) & 0x7fff_ffff
}

/// Hashes a live string directly into a non-negative 31-bit integer without
/// touching the heap or allocating (fast-paths one-byte sequential strings).
///
/// # Safety
///
/// `raw` must be a live string.
#[inline]
pub unsafe fn hash_str(raw: Raw) -> u32 {
    // SAFETY: guaranteed by the caller.
    unsafe {
        if type_of(raw) == STR_ONE_TY {
            let len = str_len(raw);
            let b = std::slice::from_raw_parts((raw as *const u8).add(HDR), len);
            return hash_mix(hash_bytes(b));
        }
        with_units(raw, |u| hash_mix(u.hash()))
    }
}

/// Builds a string from pieces (one byte per unit until a unit above
/// `0xFF` is added).
#[derive(Default)]
pub struct StrBuilder {
    one: Vec<u8>,
    two: Option<Vec<u16>>,
}

/// Of units up to `0xFF`.
impl From<Vec<u8>> for StrBuilder {
    fn from(one: Vec<u8>) -> Self {
        Self { one, two: None }
    }
}

impl StrBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// With room for `units` one-byte units.
    pub fn with_capacity(units: usize) -> Self {
        Self {
            one: Vec::with_capacity(units),
            two: None,
        }
    }

    pub fn len(&self) -> usize {
        match &self.two {
            Some(t) => t.len(),
            None => self.one.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn widen(&mut self) -> &mut Vec<u16> {
        if self.two.is_none() {
            let t: Vec<u16> = self.one.iter().map(|&b| b as u16).collect();
            self.two = Some(t);
            self.one.clear();
        }
        self.two.as_mut().expect("two-byte")
    }

    pub fn push_unit(&mut self, u: u16) {
        match &mut self.two {
            Some(t) => t.push(u),
            None if u <= 0xFF => self.one.push(u as u8),
            None => self.widen().push(u),
        }
    }

    #[inline]
    pub fn push_units(&mut self, u: Units<'_>) {
        match (u, &mut self.two) {
            (Units::One(b), None) => self.one.extend_from_slice(b),
            (Units::One(b), Some(t)) => t.extend(b.iter().map(|&c| c as u16)),
            (Units::Two(w), _) => {
                if self.two.is_none() && w.iter().all(|&c| c <= 0xFF) {
                    self.one.extend(w.iter().map(|&c| c as u8));
                } else {
                    self.widen().extend_from_slice(w);
                }
            }
        }
    }

    /// Appends ASCII text written by `f` (number text, ...).
    pub fn push_ascii_with(&mut self, f: impl FnOnce(&mut Vec<u8>)) {
        match &mut self.two {
            None => f(&mut self.one),
            Some(t) => {
                let mut b = Vec::new();
                f(&mut b);
                t.extend(b.iter().map(|&c| c as u16));
            }
        }
    }

    pub fn clear(&mut self) {
        self.one.clear();
        self.two = None;
    }

    /// Appends ASCII or other text.
    pub fn push_str(&mut self, s: &str) {
        if self.two.is_none() && s.is_ascii() {
            self.one.extend_from_slice(s.as_bytes());
        } else {
            for u in s.encode_utf16() {
                self.push_unit(u);
            }
        }
    }

    pub fn push_code_point(&mut self, c: u32) {
        if c < 0x10000 {
            self.push_unit(c as u16);
        } else {
            let c = c - 0x10000;
            self.push_unit(0xD800 + (c >> 10) as u16);
            self.push_unit(0xDC00 + (c & 0x3FF) as u16);
        }
    }

    pub fn units(&self) -> Units<'_> {
        match &self.two {
            Some(t) => Units::Two(t),
            None => Units::One(&self.one),
        }
    }
}

impl From<&str> for StrBuilder {
    fn from(s: &str) -> Self {
        let mut b = StrBuilder::new();
        b.push_str(s);
        b
    }
}

/// The length (in code units) of a string.
///
/// # Safety
///
/// `raw` must be a live string.
#[inline]
pub unsafe fn str_len(raw: Raw) -> usize {
    if let Some(text) = nullish_text(raw) {
        return text.len();
    }
    // SAFETY: guaranteed by the caller.
    unsafe { (*(raw as *const crate::gc::ObjHeader)).aux as usize }
}

/// The text of `null` / `undefined` where a string is expected (a
/// `string` slot may hold either, as in JavaScript): the readers of
/// strings see `String(x)`, i.e. "undefined" / "null". Operations whose
/// JavaScript results differ (`===`, truthiness, `Number(x)`) test
/// [`crate::runtime::is_nullish`] first.
#[inline]
pub fn nullish_text(raw: Raw) -> Option<&'static [u8]> {
    match raw {
        crate::runtime::UNDEFINED => Some(b"undefined"),
        crate::runtime::NULL => Some(b"null"),
        _ => None,
    }
}

/// `Number(s)` of a string slot (`null` is 0, `undefined` NaN).
///
/// # Safety
///
/// `raw` must be a live string, `null` or `undefined`.
pub unsafe fn str_number(raw: Raw) -> f64 {
    match raw {
        crate::runtime::NULL => 0.0,
        // SAFETY: guaranteed by the caller.
        _ => crate::runtime::num::str_to_f64(&unsafe { str_ref(raw) }),
    }
}

/// The truthiness of a string slot: not empty (`null` and `undefined` are
/// falsy).
///
/// # Safety
///
/// `raw` must be a live string, `null` or `undefined`.
pub unsafe fn str_truthy(raw: Raw) -> bool {
    // SAFETY: guaranteed by the caller.
    !crate::runtime::is_nullish(raw) && unsafe { str_len(raw) } != 0
}

/// The type of a string object (`u32::MAX`, no string type, for `null` and
/// `undefined`).
#[inline]
unsafe fn type_of(raw: Raw) -> u32 {
    if crate::runtime::is_nullish(raw) {
        return u32::MAX;
    }
    // SAFETY: guaranteed by the caller.
    unsafe { (*(raw as *const crate::gc::ObjHeader)).type_id }
}

#[inline]
unsafe fn ref_at(raw: Raw, off: usize) -> Raw {
    // SAFETY: guaranteed by the caller.
    unsafe { *((raw as *const u8).add(off) as *const Raw) }
}

/// The units of a flat string (sequential, sliced or flattened cons);
/// `None` for a cons that is not flattened yet.
///
/// # Safety
///
/// `raw` must be a live string; the view must not be used after it may
/// have been collected.
#[inline(always)]
pub unsafe fn flat_units<'a>(raw: Raw) -> Option<Units<'a>> {
    if let Some(text) = nullish_text(raw) {
        return Some(Units::One(text));
    }
    // SAFETY: guaranteed by the caller.
    unsafe {
        if type_of(raw) == STR_ONE_TY {
            Some(seq_units(raw))
        } else {
            other_units(raw)
        }
    }
}

/// [`flat_units`] of a string that is not a one-byte sequential string.
///
/// # Safety
///
/// As for [`flat_units`].
unsafe fn other_units<'a>(raw: Raw) -> Option<Units<'a>> {
    // SAFETY: guaranteed by the caller; the parent of a slice and the flat
    // string of a flattened cons are sequential.
    unsafe {
        match type_of(raw) {
            STR_TWO_TY => Some(seq_units(raw)),
            STR_SLICE_TY => {
                let off = *((raw as *const u8).add(SLICE_OFFSET) as *const u32) as usize;
                Some(seq_units(ref_at(raw, SLICE_PARENT)).slice(off, off + str_len(raw)))
            }
            _ if ref_at(raw, CONS_SECOND) == 0 => Some(seq_units(ref_at(raw, CONS_FIRST))),
            _ => None,
        }
    }
}

/// The units of a sequential string.
///
/// # Safety
///
/// As for [`flat_units`], and `raw` must be sequential.
#[inline]
unsafe fn seq_units<'a>(raw: Raw) -> Units<'a> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let len = str_len(raw);
        let p = (raw as *const u8).add(HDR);
        if type_of(raw) == STR_ONE_TY {
            Units::One(std::slice::from_raw_parts(p, len))
        } else {
            Units::Two(std::slice::from_raw_parts(p as *const u16, len))
        }
    }
}

/// Appends the units of any string (walking cons strings without
/// flattening them).
///
/// # Safety
///
/// `raw` must be a live string.
#[inline]
pub unsafe fn push_all_units(raw: Raw, out: &mut StrBuilder) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        match flat_units(raw) {
            Some(u) => out.push_units(u),
            None => push_rope(raw, out),
        }
    }
}

/// [`push_all_units`] of a cons that is not flattened (iterative, so deep
/// ropes do not overflow the stack).
///
/// # Safety
///
/// `raw` must be a live string.
#[cold]
unsafe fn push_rope(raw: Raw, out: &mut StrBuilder) {
    let mut stack = vec![raw];
    while let Some(s) = stack.pop() {
        // SAFETY: parts of a live string are live strings.
        unsafe {
            if let Some(u) = flat_units(s) {
                out.push_units(u);
            } else {
                stack.push(ref_at(s, CONS_SECOND));
                stack.push(ref_at(s, CONS_FIRST));
            }
        }
    }
}

/// Runs `f` on the units of a string, building a temporary copy for a
/// cons that is not flattened (no GC allocation).
///
/// # Safety
///
/// `raw` must be a live string.
pub unsafe fn with_units<R>(raw: Raw, f: impl FnOnce(Units<'_>) -> R) -> R {
    // SAFETY: guaranteed by the caller.
    unsafe {
        if let Some(u) = flat_units(raw) {
            return f(u);
        }
        let mut b = StrBuilder::new();
        push_all_units(raw, &mut b);
        f(b.units())
    }
}

impl Heap {
    #[inline]
    fn alloc_one(&mut self, bytes: &[u8]) -> Raw {
        let len = bytes.len();
        let obj = self
            .gc
            .alloc_leaf_uninit(self.str_one_ty, HDR + len, len as u32);
        // SAFETY: the object has room for `len` bytes after its header.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), obj.as_ptr().cast::<u8>().add(HDR), len);
        }
        obj.as_ptr() as Raw
    }

    fn alloc_two(&mut self, units: &[u16]) -> Raw {
        let len = units.len();
        let obj = self
            .gc
            .alloc_leaf_uninit(self.str_two_ty, HDR + 2 * len, len as u32);
        // SAFETY: the object has room for `len` units after its header.
        unsafe {
            std::ptr::copy_nonoverlapping(
                units.as_ptr(),
                obj.as_ptr().cast::<u8>().add(HDR) as *mut u16,
                len,
            );
        }
        obj.as_ptr() as Raw
    }

    /// A new sequential string with these units (one-byte when they all
    /// fit); single units and the empty string are shared.
    ///
    /// Every sequential string of fewer than [`MIN_CONS_LENGTH`] units is
    /// made here, so a string of one unit up to `0xFF` is always the shared
    /// one and `""` is always [`Heap::empty_string`] (generated code
    /// compares such strings by identity).
    pub fn alloc_units(&mut self, u: Units<'_>) -> Raw {
        match u.len() {
            0 => return self.single_chars[256],
            1 if u.at(0) <= 0xFF => return self.single_chars[u.at(0) as usize],
            _ => {}
        }
        match u {
            Units::One(b) => self.alloc_one(b),
            Units::Two(w) if w.iter().all(|&c| c <= 0xFF) => {
                let b: Vec<u8> = w.iter().map(|&c| c as u8).collect();
                self.alloc_one(&b)
            }
            Units::Two(w) => self.alloc_two(w),
        }
    }

    /// Allocates a string from Rust text.
    pub fn alloc_str(&mut self, text: impl AsRef<str>) -> Raw {
        let text = text.as_ref();
        if text.is_ascii() {
            return self.alloc_units(Units::One(text.as_bytes()));
        }
        let mut b = StrBuilder::new();
        b.push_str(text);
        self.alloc_units(b.units())
    }

    /// The one-unit string of `u` (shared for units up to `0xFF`).
    pub fn unit_string(&mut self, u: u16) -> Raw {
        self.alloc_units(Units::Two(&[u]))
    }

    /// The table of shared one-unit strings (indexed by the unit, up to
    /// `0xFF`), for generated code; its address does not change.
    pub fn unit_strings_ptr(&self) -> *const Raw {
        self.single_chars.as_ptr()
    }

    /// The empty string.
    pub fn empty_string(&self) -> Raw {
        self.single_chars[256]
    }

    /// Makes the shared strings: the 256 one-unit strings and `""`.
    pub(crate) fn alloc_single_chars(&mut self) {
        for c in 0..=256usize {
            let bytes: &[u8] = if c < 256 { &[c as u8] } else { &[] };
            self.single_chars[c] = self.alloc_one(bytes);
        }
    }

    /// `a + b`: a cons string when long enough, otherwise a copy.
    ///
    /// # Safety
    ///
    /// Both must be live strings.
    pub unsafe fn str_concat(
        &mut self,
        a: Raw,
        b: Raw,
    ) -> Result<Raw, crate::runtime::RuntimeError> {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let (la, lb) = (str_len(a), str_len(b));
            if la == 0 {
                return Ok(b);
            }
            if lb == 0 {
                return Ok(a);
            }
            let len = la + lb;
            if len > MAX_LENGTH {
                return Err(crate::runtime::RuntimeError::range("Invalid string length"));
            }
            if len < MIN_CONS_LENGTH {
                let mut out = StrBuilder::new();
                push_all_units(a, &mut out);
                push_all_units(b, &mut out);
                return Ok(self.alloc_units(out.units()));
            }
            let obj = self.gc.alloc(self.str_cons_ty, HDR + 16, len as u32);
            let p = obj.as_ptr() as *mut u8;
            *(p.add(CONS_FIRST) as *mut Raw) = a;
            *(p.add(CONS_SECOND) as *mut Raw) = b;
            Ok(p as Raw)
        }
    }

    /// Concatenates `parts`: strings, and numbers and booleans formatted as
    /// by `String(x)`, with operand `i`'s kind in bits `4 * i` of `kinds`
    /// (0 string, otherwise as in [`Heap::prim_string`]; see
    /// `crate::mir::concat_kinds`). A long string first operand (`s += x`)
    /// becomes the first part of a cons string; otherwise the operands are
    /// written to a reused builder and the result allocated once.
    ///
    /// # Safety
    ///
    /// The string operands must be live strings.
    pub unsafe fn concat(
        &mut self,
        parts: &[Raw],
        kinds: u64,
    ) -> Result<Raw, crate::runtime::RuntimeError> {
        let kind = |i: usize| if i < 16 { (kinds >> (4 * i)) & 15 } else { 0 };
        // SAFETY: guaranteed by the caller.
        unsafe {
            if parts.len() >= 2 && kind(0) == 0 && str_len(parts[0]) >= MIN_CONS_LENGTH {
                let rest = self.concat(&parts[1..], kinds >> 4)?;
                return self.str_concat(parts[0], rest);
            }
            if let ([p], 0) = (parts, kind(0)) {
                if !crate::runtime::is_nullish(*p) {
                    return Ok(*p);
                }
            }
            // Fast stack-buffer path for small one-byte + integer/bool concats.
            if let Some(raw) = self.concat_fast_one(parts, kinds) {
                return Ok(raw);
            }
            let mut out = std::mem::take(&mut self.scratch);
            out.clear();
            for (i, &p) in parts.iter().enumerate() {
                match kind(i) {
                    0 => push_all_units(p, &mut out),
                    k => out.push_ascii_with(|b| push_prim(b, k, p)),
                }
            }
            let r = if out.len() > MAX_LENGTH {
                Err(crate::runtime::RuntimeError::range("Invalid string length"))
            } else {
                Ok(self.alloc_built(&out))
            };
            self.scratch = out;
            r
        }
    }

    /// `String(x)` of a number or boolean of `kind` (as in `push_prim`: the
    /// primitive's tag plus 1).
    pub fn prim_string(&mut self, kind: u64, raw: Raw) -> Raw {
        let mut out = std::mem::take(&mut self.scratch);
        out.clear();
        out.push_ascii_with(|b| push_prim(b, kind, raw));
        let s = self.alloc_built(&out);
        self.scratch = out;
        s
    }

    /// The flat string with the same units: the string itself, or for a
    /// cons the sequential string it is flattened into.
    ///
    /// # Safety
    ///
    /// `raw` must be a live string.
    pub unsafe fn flatten(&mut self, raw: Raw) -> Raw {
        // SAFETY: guaranteed by the caller.
        unsafe {
            if type_of(raw) != STR_CONS_TY {
                return raw;
            }
            if ref_at(raw, CONS_SECOND) == 0 {
                return ref_at(raw, CONS_FIRST);
            }
            let mut b = StrBuilder::new();
            push_all_units(raw, &mut b);
            let flat = self.alloc_built(&b);
            let p = raw as *mut u8;
            *(p.add(CONS_FIRST) as *mut Raw) = flat;
            *(p.add(CONS_SECOND) as *mut Raw) = 0;
            // The cons may already be marked (generational + insertion
            // barrier).
            self.gc.write_barrier(raw, flat);
            flat
        }
    }

    /// The units of a string, flattening a cons.
    ///
    /// # Safety
    ///
    /// `raw` must be a live string; the view must not be used after it may
    /// have been collected.
    #[inline]
    pub unsafe fn units<'a>(&mut self, raw: Raw) -> Units<'a> {
        // SAFETY: guaranteed by the caller.
        unsafe { self.units_inlined(raw) }
    }

    /// [`Self::units`] for the busiest cases of `Heap::intrinsic`, where the
    /// compiler takes each of the many cases for a rare one.
    ///
    /// # Safety
    ///
    /// As for [`Self::units`].
    #[inline(always)]
    pub(super) unsafe fn units_inlined<'a>(&mut self, raw: Raw) -> Units<'a> {
        // SAFETY: guaranteed by the caller.
        unsafe {
            match flat_units(raw) {
                Some(u) => u,
                None => flat_units(self.flatten(raw)).expect("a flat string"),
            }
        }
    }

    /// Units `start..end` of a string: shared for 0 or 1 units, a sliced
    /// string for long ones, otherwise a copy.
    ///
    /// # Safety
    ///
    /// `raw` must be a live string and `start <= end <= length`.
    pub unsafe fn substring(&mut self, raw: Raw, start: usize, end: usize) -> Raw {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let len = end - start;
            if start == 0 && end == str_len(raw) {
                return raw;
            }
            let flat = self.flatten(raw);
            if len < MIN_SLICE_LENGTH {
                let piece = flat_units(flat).expect("a flat string").slice(start, end);
                return self.alloc_units(piece);
            }
            // Slice the sequential string underneath.
            let (parent, base) = if type_of(flat) == STR_SLICE_TY {
                let off = *((flat as *const u8).add(SLICE_OFFSET) as *const u32) as usize;
                (ref_at(flat, SLICE_PARENT), off)
            } else {
                (flat, 0)
            };
            let obj = self.gc.alloc(self.str_slice_ty, HDR + 16, len as u32);
            let p = obj.as_ptr() as *mut u8;
            *(p.add(SLICE_PARENT) as *mut Raw) = parent;
            *(p.add(SLICE_OFFSET) as *mut u32) = (base + start) as u32;
            p as Raw
        }
    }

    /// Allocates the string a builder holds.
    pub fn alloc_built(&mut self, b: &StrBuilder) -> Raw {
        self.alloc_units(b.units())
    }

    /// Fast path for concatenations of one-byte strings and small primitives
    /// whose total length fits in a 128-byte stack buffer (avoids `StrBuilder`
    /// and `Vec` overhead).
    #[inline]
    unsafe fn concat_fast_one(&mut self, parts: &[Raw], kinds: u64) -> Option<Raw> {
        let mut buf = [0u8; 128];
        let mut pos = 0usize;
        for (i, &p) in parts.iter().enumerate() {
            let k = if i < 16 { (kinds >> (4 * i)) & 15 } else { 0 };
            match k {
                0 => {
                    // SAFETY: guaranteed by the caller.
                    if unsafe { type_of(p) } != STR_ONE_TY {
                        return None;
                    }
                    // SAFETY: guaranteed by the caller.
                    let len = unsafe { str_len(p) };
                    if pos + len > buf.len() {
                        return None;
                    }
                    // SAFETY: `p` is a one-byte sequential string of `len`
                    // bytes.
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            (p as *const u8).add(HDR),
                            buf.as_mut_ptr().add(pos),
                            len,
                        );
                    }
                    pos += len;
                }
                // `i32`, `i64` (kinds as in `push_prim`).
                3 => {
                    if pos + 21 > buf.len() {
                        return None;
                    }
                    pos +=
                        crate::runtime::num::write_i64_buf(&mut buf[pos..], p as u32 as i32 as i64);
                }
                4 => {
                    if pos + 21 > buf.len() {
                        return None;
                    }
                    pos += crate::runtime::num::write_i64_buf(&mut buf[pos..], p as i64);
                }
                // `f64`.
                1 => {
                    let v = f64::from_bits(p);
                    if v.fract() == 0.0 && v.abs() < 9_007_199_254_740_992.0 {
                        if pos + 21 > buf.len() {
                            return None;
                        }
                        pos += crate::runtime::num::write_i64_buf(&mut buf[pos..], v as i64);
                    } else {
                        let mut b = ryu_js::Buffer::new();
                        let s = match crate::runtime::num::missing_f64_text(v) {
                            Some(text) => text.as_bytes(),
                            None => b.format(v).as_bytes(),
                        };
                        if pos + s.len() > buf.len() {
                            return None;
                        }
                        buf[pos..pos + s.len()].copy_from_slice(s);
                        pos += s.len();
                    }
                }
                // boolean.
                6 => {
                    let s = crate::runtime::bool_text(p).as_bytes();
                    if pos + s.len() > buf.len() {
                        return None;
                    }
                    buf[pos..pos + s.len()].copy_from_slice(s);
                    pos += s.len();
                }
                _ => return None,
            }
        }
        Some(match pos {
            0 => self.single_chars[256],
            1 => self.single_chars[buf[0] as usize],
            _ => self.alloc_one(&buf[..pos]),
        })
    }
}

/// Appends `String(x)` of primitive `p` of `kind`: the primitive's tag
/// (boxed primitives, `crate::mir::PrimKind::tag`) plus 1.
pub(crate) fn push_prim(out: &mut Vec<u8>, kind: u64, p: Raw) {
    match kind {
        1 => crate::runtime::num::push_f64(out, f64::from_bits(p)),
        2 => out.extend_from_slice(
            crate::runtime::num::f32_to_string(f32::from_bits(p as u32)).as_bytes(),
        ),
        3 => crate::runtime::num::push_i64(out, p as u32 as i32 as i64),
        4 => crate::runtime::num::push_i64(out, p as i64),
        5 => crate::runtime::num::push_i64(out, p as u8 as i64),
        _ => out.extend_from_slice(crate::runtime::bool_text(p).as_bytes()),
    }
}

/// Whether two strings have the same units.
///
/// # Safety
///
/// Both must be live strings.
#[inline]
pub unsafe fn str_eq(a: Raw, b: Raw) -> bool {
    // SAFETY: guaranteed by the caller.
    unsafe {
        if a == b {
            return true;
        }
        if crate::runtime::is_nullish(a) || crate::runtime::is_nullish(b) {
            return false;
        }
        let la = str_len(a);
        if la != str_len(b) {
            return false;
        }
        same_units(a, b, la)
    }
}

/// Whether two strings of `len` units each have the same ones.
///
/// # Safety
///
/// Both must be live strings of that length, neither `null` nor `undefined`.
unsafe fn same_units(a: Raw, b: Raw, len: usize) -> bool {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let ty = |s: Raw| (*(s as *const crate::gc::ObjHeader)).type_id;
        if ty(a) == STR_ONE_TY && ty(b) == STR_ONE_TY {
            let sa = std::slice::from_raw_parts((a as *const u8).add(HDR), len);
            let sb = std::slice::from_raw_parts((b as *const u8).add(HDR), len);
            return sa == sb;
        }
        with_both(a, b, |x, y| x.eq_units(&y))
    }
}

/// [`str_eq`], deciding most strings where it is called: those that are the
/// same object, are missing, or differ in length or in their first unit.
///
/// # Safety
///
/// As for [`str_eq`].
#[inline(always)]
pub unsafe fn same_str(a: Raw, b: Raw) -> bool {
    // SAFETY: guaranteed by the caller; neither is `null` or `undefined`
    // where the headers are read.
    unsafe {
        if a == b {
            return true;
        }
        if crate::runtime::is_nullish(a) || crate::runtime::is_nullish(b) {
            return false;
        }
        let (x, y) = (
            &*(a as *const crate::gc::ObjHeader),
            &*(b as *const crate::gc::ObjHeader),
        );
        if x.aux != y.aux {
            return false;
        }
        // (One-byte strings of one unit are always the shared ones.)
        if x.type_id == STR_ONE_TY && y.type_id == STR_ONE_TY {
            let first = |s: Raw| *(s as *const u8).add(HDR);
            if x.aux <= 1 || first(a) != first(b) {
                return false;
            }
        }
        same_units(a, b, x.aux as usize)
    }
}

/// Compares two strings by code units, as JavaScript's `<`.
///
/// # Safety
///
/// Both must be live strings.
#[inline]
pub unsafe fn str_cmp(a: Raw, b: Raw) -> std::cmp::Ordering {
    // SAFETY: guaranteed by the caller.
    unsafe {
        if a == b {
            return std::cmp::Ordering::Equal;
        }
        if type_of(a) == STR_ONE_TY && type_of(b) == STR_ONE_TY {
            let sa = std::slice::from_raw_parts((a as *const u8).add(HDR), str_len(a));
            let sb = std::slice::from_raw_parts((b as *const u8).add(HDR), str_len(b));
            return sa.cmp(sb);
        }
        with_both(a, b, |x, y| x.cmp_units(&y))
    }
}

/// Runs `f` on the units of two strings (directly when both are flat).
///
/// # Safety
///
/// Both must be live strings.
#[inline]
unsafe fn with_both<R>(a: Raw, b: Raw, f: impl FnOnce(Units<'_>, Units<'_>) -> R) -> R {
    // SAFETY: guaranteed by the caller.
    unsafe {
        match (flat_units(a), flat_units(b)) {
            (Some(x), Some(y)) => f(x, y),
            _ => with_units(a, |x| with_units(b, |y| f(x, y))),
        }
    }
}

fn index_error(index: f64, len: usize) -> crate::runtime::RuntimeError {
    crate::runtime::RuntimeError::range(format!(
        "string index {} is out of range for a string of length {len}",
        crate::runtime::num::f64_to_string(index)
    ))
}

impl Heap {
    /// `s[index]`: the code unit at `index`, as a string; `undefined` for a
    /// non-integer or out-of-range index (as in JavaScript).
    ///
    /// # Safety
    ///
    /// `raw` must be a live string.
    pub unsafe fn str_index(
        &mut self,
        raw: Raw,
        index: f64,
    ) -> Result<Raw, crate::runtime::RuntimeError> {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let len = str_len(raw);
            if index.fract() != 0.0 || !(0.0..len as f64).contains(&index) {
                return Ok(crate::runtime::UNDEFINED);
            }
            let u = self.units(raw).at(index as usize);
            Ok(self.unit_string(u))
        }
    }

    /// `s.charCodeAt(index)`: the unit at `index` (truncated; NaN is 0),
    /// NaN out of range.
    ///
    /// # Safety
    ///
    /// `raw` must be a live string.
    pub unsafe fn char_code_at(&mut self, raw: Raw, index: f64) -> f64 {
        // SAFETY: guaranteed by the caller.
        let u = unsafe { self.units(raw) };
        let i = if index.is_nan() { 0.0 } else { index.trunc() };
        if (0.0..u.len() as f64).contains(&i) {
            u.at(i as usize) as f64
        } else {
            f64::NAN
        }
    }

    /// The length in units (1 or 2) of the code point at unit `index`
    /// (`for...of` over a string).
    ///
    /// # Safety
    ///
    /// `raw` must be a live string.
    pub unsafe fn code_point_len(
        &mut self,
        raw: Raw,
        index: i32,
    ) -> Result<i32, crate::runtime::RuntimeError> {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let u = self.units(raw);
            match usize::try_from(index) {
                Ok(i) if i < u.len() => Ok(u.code_point_at(i).1 as i32),
                _ => Err(index_error(index as f64, u.len())),
            }
        }
    }

    /// The code point at unit `index`, as a string.
    ///
    /// # Safety
    ///
    /// `raw` must be a live string.
    pub unsafe fn code_point_string(
        &mut self,
        raw: Raw,
        index: i32,
    ) -> Result<Raw, crate::runtime::RuntimeError> {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let n = self.code_point_len(raw, index)? as usize;
            let i = index as usize;
            Ok(self.substring(raw, i, i + n))
        }
    }
}

/// A string as Rust text: borrowed for ASCII sequential strings, otherwise
/// converted (unpaired surrogates become U+FFFD).
///
/// # Safety
///
/// `raw` must be a live string of a heap with these string types, and the
/// object must stay reachable while a borrowed result is used.
pub unsafe fn str_ref<'a>(raw: Raw) -> Cow<'a, str> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        match flat_units(raw) {
            Some(Units::One(b)) if b.is_ascii() => Cow::Borrowed(std::str::from_utf8_unchecked(b)),
            Some(u) => Cow::Owned(u.to_string_lossy()),
            None => {
                let mut b = StrBuilder::new();
                push_all_units(raw, &mut b);
                Cow::Owned(b.units().to_string_lossy())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::GcConfig;

    fn heap() -> Heap {
        Heap::new(GcConfig {
            gc_percent: 100,
            min_heap: 0,
            start_heap: 0,
            burst_heap: 0,
            incremental: false,
            memory_limit: 0,
            verify: false,
        })
    }

    fn text(raw: Raw) -> String {
        // SAFETY: the tests pass live strings.
        unsafe { str_ref(raw).into_owned() }
    }

    #[test]
    fn representations() {
        let mut h = heap();
        // SAFETY: all strings come from `h` and are kept reachable.
        unsafe {
            let a = h.alloc_str("héllo");
            assert_eq!((type_of(a), str_len(a)), (STR_ONE_TY, 5));
            let b = h.alloc_str("世界😀");
            assert_eq!((type_of(b), str_len(b)), (STR_TWO_TY, 4));
            assert_eq!(h.alloc_str("x"), h.unit_string(b'x' as u16));
            assert_eq!(h.alloc_str(""), h.empty_string());
            // Two-byte units that fit in one byte make a one-byte string.
            let c = h.alloc_units(Units::Two(&[0x68, 0xE9, 0x6C]));
            assert_eq!(type_of(c), STR_ONE_TY);
            assert!(str_eq(c, h.alloc_str("hél")));
            assert!(str_cmp(h.alloc_str("\u{ffff}"), b).is_gt());
        }
    }

    #[test]
    fn cons_and_slices_survive_collection() {
        let mut h = heap();
        // SAFETY: as above; the roots are marked at each collection.
        unsafe {
            let a = h.alloc_str("abcdefghij");
            let b = h.alloc_str("KLMNOPQRST");
            let cons = h.str_concat(a, b).unwrap();
            assert_eq!(type_of(cons), STR_CONS_TY);
            h.collect(|m| m.mark(cons));
            assert_eq!(text(cons), "abcdefghijKLMNOPQRST");
            let slice = h.substring(cons, 3, 18);
            assert_eq!(type_of(slice), STR_SLICE_TY);
            // Slicing flattened the cons; the slice keeps the flat string.
            h.collect(|m| m.mark(slice));
            assert_eq!(text(slice), "defghijKLMNOPQR");
            // A slice of a slice points into the same sequential string.
            let inner = h.substring(slice, 1, 14);
            assert_eq!(text(inner), "efghijKLMNOPQ");
            assert_eq!(ref_at(inner, SLICE_PARENT), ref_at(slice, SLICE_PARENT));
            let short = h.substring(slice, 2, 4);
            assert_eq!(
                (type_of(short), text(short)),
                (STR_ONE_TY, "fg".to_string())
            );
        }
    }

    #[test]
    fn deep_ropes_do_not_overflow() {
        let mut h = heap();
        let piece = h.alloc_str("0123456789abc");
        let mut s = h.empty_string();
        for _ in 0..100_000 {
            // SAFETY: `s` and `piece` are live (no collection happens).
            s = unsafe { h.str_concat(s, piece) }.unwrap();
        }
        // SAFETY: as above.
        unsafe {
            assert_eq!(str_len(s), 1_300_000);
            assert_eq!(h.units(s).at(1_299_999), b'c' as u16);
            assert_eq!(type_of(h.flatten(s)), STR_ONE_TY);
        }
    }
}
