//! ECMAScript RegExp AST and sorted code-point interval sets.

use crate::unicode;

/// Maximum Unicode scalar value.
pub(crate) const MAX_UNICODE: u32 = 0x10_FFFF;
/// Maximum BMP/UTF-16 code unit value (used in non-unicode mode).
pub(crate) const MAX_BMP: u32 = 0xFFFF;

/// Compilation flags that affect pattern parsing and matching semantics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Flags {
    /// `i` — case-insensitive matching.
    pub icase: bool,
    /// `m` — multiline (`^` and `$` match line boundaries).
    pub multiline: bool,
    /// `s` — dotAll (`.` matches line terminators).
    pub dot_all: bool,
    /// `u` — Unicode code-point mode.
    pub unicode: bool,
    /// `v` — Unicode sets mode (supersedes `u` with nested classes and set
    /// ops).
    pub unicode_sets: bool,
}

impl Flags {
    /// True if either `u` or `v` is enabled (code-point semantics).
    #[inline]
    pub fn is_unicode(self) -> bool {
        self.unicode || self.unicode_sets
    }

    #[inline]
    pub(crate) fn max_cp(self) -> u32 {
        if self.is_unicode() {
            MAX_UNICODE
        } else {
            MAX_BMP
        }
    }
}

/// 128-bit ASCII byte membership set (fast path for ASCII inputs).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct AsciiSet(pub(crate) [u64; 2]);

impl AsciiSet {
    pub(crate) const EMPTY: Self = Self([0, 0]);
    pub(crate) const ALL: Self = Self([u64::MAX, u64::MAX]);

    #[inline(always)]
    pub(crate) fn insert(&mut self, b: u8) {
        debug_assert!(b < 128);
        self.0[(b >> 6) as usize] |= 1u64 << (b & 63);
    }

    #[inline(always)]
    pub(crate) fn contains(&self, b: u8) -> bool {
        debug_assert!(b < 128);
        ((self.0[(b >> 6) as usize] >> (b & 63)) & 1) != 0
    }

    #[inline(always)]
    pub(crate) fn union(&mut self, other: Self) {
        self.0[0] |= other.0[0];
        self.0[1] |= other.0[1];
    }

    #[inline(always)]
    pub(crate) fn is_disjoint(&self, other: Self) -> bool {
        (self.0[0] & other.0[0]) == 0 && (self.0[1] & other.0[1]) == 0
    }

    pub(crate) fn single_byte(&self) -> Option<u8> {
        let count = self.0[0].count_ones() + self.0[1].count_ones();
        if count != 1 {
            return None;
        }
        if self.0[0] != 0 {
            Some(self.0[0].trailing_zeros() as u8)
        } else {
            Some(64 + self.0[1].trailing_zeros() as u8)
        }
    }
}

/// Sorted, disjoint, merged inclusive code-point intervals `[lo, hi]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CodePointSet {
    pub(crate) ranges: Vec<(u32, u32)>,
}

impl CodePointSet {
    pub(crate) fn empty() -> Self {
        Self { ranges: Vec::new() }
    }

    pub(crate) fn from_single(cp: u32) -> Self {
        Self {
            ranges: vec![(cp, cp)],
        }
    }

    pub(crate) fn from_range(lo: u32, hi: u32) -> Self {
        if lo > hi {
            return Self::empty();
        }
        Self {
            ranges: vec![(lo, hi)],
        }
    }

    pub(crate) fn from_sorted_slice(ranges: &[(u32, u32)]) -> Self {
        let mut s = Self {
            ranges: ranges.to_vec(),
        };
        s.normalize();
        s
    }

    pub(crate) fn push_range(&mut self, lo: u32, hi: u32) {
        if lo <= hi {
            self.ranges.push((lo, hi));
        }
    }

    pub(crate) fn normalize(&mut self) {
        if self.ranges.len() <= 1 {
            return;
        }
        self.ranges.sort_unstable_by_key(|&(lo, _)| lo);
        let mut w = 0usize;
        for i in 1..self.ranges.len() {
            let (lo, hi) = self.ranges[i];
            if lo <= self.ranges[w].1.saturating_add(1) {
                if hi > self.ranges[w].1 {
                    self.ranges[w].1 = hi;
                }
            } else {
                w += 1;
                self.ranges[w] = (lo, hi);
            }
        }
        self.ranges.truncate(w + 1);
    }

    pub(crate) fn union_with(&mut self, other: &Self) {
        if other.ranges.is_empty() {
            return;
        }
        self.ranges.extend_from_slice(&other.ranges);
        self.normalize();
    }

    pub(crate) fn intersect_with(&mut self, other: &Self) {
        let mut out = Vec::new();
        let (mut i, mut j) = (0, 0);
        while i < self.ranges.len() && j < other.ranges.len() {
            let (a0, a1) = self.ranges[i];
            let (b0, b1) = other.ranges[j];
            let lo = a0.max(b0);
            let hi = a1.min(b1);
            if lo <= hi {
                out.push((lo, hi));
            }
            if a1 < b1 {
                i += 1;
            } else {
                j += 1;
            }
        }
        self.ranges = out;
    }

    pub(crate) fn subtract_with(&mut self, other: &Self) {
        if self.ranges.is_empty() || other.ranges.is_empty() {
            return;
        }
        let mut out = Vec::with_capacity(self.ranges.len());
        let mut j = 0;
        for &(mut a0, a1) in &self.ranges {
            while j < other.ranges.len() && other.ranges[j].1 < a0 {
                j += 1;
            }
            let mut k = j;
            while k < other.ranges.len() && other.ranges[k].0 <= a1 {
                let (b0, b1) = other.ranges[k];
                if b0 > a0 {
                    out.push((a0, b0 - 1));
                }
                if b1 >= a1 {
                    a0 = a1.saturating_add(1);
                    break;
                }
                a0 = b1 + 1;
                k += 1;
            }
            if a0 <= a1 {
                out.push((a0, a1));
            }
        }
        self.ranges = out;
    }

    pub(crate) fn invert(self, max_cp: u32) -> Self {
        let mut out = Vec::with_capacity(self.ranges.len() + 1);
        let mut cur = 0u32;
        for (lo, hi) in self.ranges {
            if lo > max_cp {
                break;
            }
            if lo > cur {
                out.push((cur, lo - 1));
            }
            if hi >= max_cp {
                return Self { ranges: out };
            }
            cur = hi + 1;
        }
        if cur <= max_cp {
            out.push((cur, max_cp));
        }
        Self { ranges: out }
    }

    pub(crate) fn case_fold(&mut self, is_unicode: bool) {
        unicode::expand_case_fold(self, is_unicode);
    }

    #[inline]
    pub(crate) fn contains(&self, cp: u32) -> bool {
        let idx = self.ranges.partition_point(|&(_, hi)| hi < cp);
        idx < self.ranges.len() && self.ranges[idx].0 <= cp
    }

    pub(crate) fn ascii_set(&self) -> AsciiSet {
        let mut set = AsciiSet::EMPTY;
        for &(lo, hi) in &self.ranges {
            if lo >= 128 {
                break;
            }
            let end = hi.min(127);
            for b in lo..=end {
                set.insert(b as u8);
            }
        }
        set
    }

    pub(crate) fn single_cp(&self) -> Option<u32> {
        if self.ranges.len() == 1 && self.ranges[0].0 == self.ranges[0].1 {
            Some(self.ranges[0].0)
        } else {
            None
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }
}

/// Zero-width assertion kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Anchor {
    StartOfInput,
    EndOfInput,
    StartOfLine,
    EndOfLine,
    WordBoundary,
    NonWordBoundary,
}

/// Parsed ECMAScript RegExp AST.
#[derive(Clone, Debug)]
pub(crate) enum Ast {
    Empty,
    Seq(Vec<Ast>),
    Alt(Vec<Ast>),
    Char(u32),
    Class(CodePointSet),
    Anchor(Anchor),
    Group {
        /// 1-based capture group index (`None` for non-capturing `(?:...)`).
        index: Option<u32>,
        body: Box<Ast>,
    },
    /// Backreference to 1-based capture group indices (multiple when duplicate
    /// named capture groups share a name in ES2025).
    Backref {
        groups: Vec<u32>,
        icase: bool,
    },
    /// Positive/negative lookahead or lookbehind assertion.
    Lookaround {
        positive: bool,
        behind: bool,
        body: Box<Ast>,
    },
    /// Quantifier `{min, max}` (greedy or lazy).
    Repeat {
        body: Box<Ast>,
        min: u32,
        max: Option<u32>,
        greedy: bool,
    },
}
