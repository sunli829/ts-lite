//! Self-hosted ECMAScript regular expression engine for `ts-lite`.
//!
//! Implements ECMAScript (ES2024 + ES2025 + Annex B) regular expression syntax
//! and semantics (`i`, `m`, `s`, `u`, `v` flags, named & duplicate named
//! capture groups, backreferences, lookahead and lookbehind, `\p{...}` Unicode
//! properties, `v`-mode nested sets and `\q{...}` strings).
//!
//! Execution tiers:
//! - **Pure-Rust backtracking VM (`vm`)**: always available on every target,
//!   including platforms that forbid dynamic code generation (such as iOS).
//! - **Native Cranelift JIT (`jit`, default feature)**: optionally compiles
//!   deterministic ASCII-fast-path patterns to native machine code and
//!   transparently falls back to the VM whenever disabled, unsupported on the
//!   host platform, or when a pattern requires general backtracking.

mod ast;
mod compiler;
#[cfg(all(feature = "jit", not(any(target_os = "ios", target_arch = "wasm32"))))]
mod jit;
mod parser;
mod unicode;
mod unicode_data;
mod vm;

use std::ops::Range;

pub use ast::Flags;
use compiler::Program;
pub use parser::Error;
use vm::{AsciiInput, Latin1Input, Ucs2Input, Utf16Input};

/// Maximum number of capture slots (`(num_groups + 1) * 2`) supported by the
/// stack-allocated fast path and JIT tier.
pub const MAX_FAST_SLOTS: usize = 32;

/// A successful regular expression match, with indices in code units (bytes
/// for ASCII/Latin-1 inputs, UTF-16 code units for `u16` inputs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    /// Whole match range (capture group 0).
    pub range: Range<usize>,
    /// Capture groups 1..=N (`None` if the group did not participate).
    pub captures: Vec<Option<Range<usize>>>,
}

/// Fast 8-byte word check for whether `bytes` contains only ASCII (`< 128`).
#[inline]
pub fn is_ascii_fast(bytes: &[u8]) -> bool {
    let mut i = 0usize;
    let len = bytes.len();
    let ptr = bytes.as_ptr();
    while i + 8 <= len {
        // SAFETY: `i + 8 <= len` guarantees 8 readable bytes; unaligned read is
        // valid.
        let w = unsafe { (ptr.add(i) as *const u64).read_unaligned() };
        if (w & 0x8080_8080_8080_8080) != 0 {
            return false;
        }
        i += 8;
    }
    while i < len {
        if bytes[i] >= 0x80 {
            return false;
        }
        i += 1;
    }
    true
}

/// Compiled ECMAScript regular expression.
pub struct Regex {
    prog: Program,
    #[cfg(all(feature = "jit", not(any(target_os = "ios", target_arch = "wasm32"))))]
    jit: Option<jit::JitCode>,
}

impl std::fmt::Debug for Regex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Regex")
            .field("flags", &self.prog.flags)
            .field("num_groups", &self.prog.num_groups)
            .field("jit", &self.is_jit_compiled())
            .finish()
    }
}

impl Regex {
    /// Compiles a UTF-8 ECMAScript pattern string with `flags`.
    pub fn compile(pattern: &str, flags: Flags) -> Result<Self, Error> {
        let points: Vec<u32> = pattern.chars().map(|c| c as u32).collect();
        Self::from_unicode(&points, flags)
    }

    /// Compiles an ECMAScript pattern given as Unicode code points (or raw
    /// UTF-16 code units including unpaired surrogates in non-unicode mode).
    pub fn from_unicode(points: &[u32], flags: Flags) -> Result<Self, Error> {
        if flags.unicode && flags.unicode_sets {
            return Err(Error::new("cannot combine 'u' and 'v' flags"));
        }
        let parsed = parser::parse(points, flags)?;
        let prog = compiler::compile(parsed, flags);
        #[cfg(all(feature = "jit", not(any(target_os = "ios", target_arch = "wasm32"))))]
        let jit = jit::JitCode::compile(&prog);
        Ok(Self {
            prog,
            #[cfg(all(feature = "jit", not(any(target_os = "ios", target_arch = "wasm32"))))]
            jit,
        })
    }

    /// Returns the compilation flags.
    #[inline]
    pub fn flags(&self) -> Flags {
        self.prog.flags
    }

    /// True if either `u` or `v` flag is enabled.
    #[inline]
    pub fn is_unicode(&self) -> bool {
        self.prog.flags.is_unicode()
    }

    /// Number of capturing groups (excluding group 0).
    #[inline]
    pub fn num_groups(&self) -> usize {
        self.prog.num_groups as usize
    }

    /// Number of capture slots (`(num_groups + 1) * 2`).
    #[inline]
    pub fn num_slots(&self) -> usize {
        self.prog.num_slots as usize
    }

    /// Capture group names in declaration order (`None` if unnamed), group 1
    /// first.
    #[inline]
    pub fn group_names(&self) -> &[Option<String>] {
        &self.prog.group_names
    }

    /// True if this regex has a native JIT-compiled ASCII fast path.
    #[inline]
    pub fn is_jit_compiled(&self) -> bool {
        #[cfg(all(feature = "jit", not(any(target_os = "ios", target_arch = "wasm32"))))]
        {
            self.jit.is_some()
        }
        #[cfg(not(all(feature = "jit", not(any(target_os = "ios", target_arch = "wasm32")))))]
        {
            false
        }
    }

    /// Matches pure-ASCII `text` starting at `start` (`sticky` anchors the
    /// match start to `start`), writing `(start, end)` pairs into `out_slots`
    /// (`usize::MAX` for unmatched groups).
    ///
    /// Uses the native JIT fast path when available, otherwise executes on the
    /// pure-Rust VM.
    #[inline]
    pub fn find_into_ascii(
        &self,
        text: &[u8],
        start: usize,
        sticky: bool,
        out_slots: &mut [usize],
    ) -> bool {
        debug_assert!(out_slots.len() >= self.num_slots());
        #[cfg(all(feature = "jit", not(any(target_os = "ios", target_arch = "wasm32"))))]
        if let Some(ref jit) = self.jit {
            return jit.find_into(text, start, sticky, out_slots);
        }
        vm::find_into(&self.prog, AsciiInput(text), start, sticky, out_slots)
    }

    /// Matches pure-ASCII `text` strictly via the pure-Rust interpreter VM
    /// (bypassing the JIT even when compiled).
    #[inline]
    pub fn find_into_ascii_vm(
        &self,
        text: &[u8],
        start: usize,
        sticky: bool,
        out_slots: &mut [usize],
    ) -> bool {
        debug_assert!(out_slots.len() >= self.num_slots());
        vm::find_into(&self.prog, AsciiInput(text), start, sticky, out_slots)
    }

    /// Finds a match in pure-ASCII `text` starting at `start`.
    pub fn find_ascii(&self, text: &[u8], start: usize, sticky: bool) -> Option<Match> {
        let n = self.num_slots();
        if n <= MAX_FAST_SLOTS {
            let mut slots = [usize::MAX; MAX_FAST_SLOTS];
            if !self.find_into_ascii(text, start, sticky, &mut slots) {
                return None;
            }
            Some(slots_to_match(&slots[..n]))
        } else {
            let mut slots = vec![usize::MAX; n];
            if !self.find_into_ascii(text, start, sticky, &mut slots) {
                return None;
            }
            Some(slots_to_match(&slots))
        }
    }

    /// Finds a match in Latin-1 (`0..=255`) single-byte `text` starting at
    /// `start`.
    pub fn find_latin1(&self, text: &[u8], start: usize, sticky: bool) -> Option<Match> {
        let n = self.num_slots();
        let mut slots = vec![usize::MAX; n];
        if !vm::find_into(&self.prog, Latin1Input(text), start, sticky, &mut slots) {
            return None;
        }
        Some(slots_to_match(&slots))
    }

    /// Finds a match in UTF-16 `text` using code-point (`u`/`v`) semantics.
    pub fn find_utf16(&self, text: &[u16], start: usize, sticky: bool) -> Option<Match> {
        let n = self.num_slots();
        let mut slots = vec![usize::MAX; n];
        if !vm::find_into(&self.prog, Utf16Input(text), start, sticky, &mut slots) {
            return None;
        }
        Some(slots_to_match(&slots))
    }

    /// Finds a match in UTF-16 `text` using legacy UCS-2 code-unit semantics.
    pub fn find_ucs2(&self, text: &[u16], start: usize, sticky: bool) -> Option<Match> {
        let n = self.num_slots();
        let mut slots = vec![usize::MAX; n];
        if !vm::find_into(&self.prog, Ucs2Input(text), start, sticky, &mut slots) {
            return None;
        }
        Some(slots_to_match(&slots))
    }

    /// Convenience matcher for a Rust `&str` (indices are in UTF-16 code units,
    /// matching JavaScript `RegExp.prototype.exec`).
    pub fn find_str(&self, text: &str, start: usize, sticky: bool) -> Option<Match> {
        if is_ascii_fast(text.as_bytes()) {
            self.find_ascii(text.as_bytes(), start, sticky)
        } else {
            let units: Vec<u16> = text.encode_utf16().collect();
            if self.is_unicode() {
                self.find_utf16(&units, start, sticky)
            } else {
                self.find_ucs2(&units, start, sticky)
            }
        }
    }
}

fn slots_to_match(slots: &[usize]) -> Match {
    let range = slots[0]..slots[1];
    let n_groups = slots.len() / 2 - 1;
    let mut captures = Vec::with_capacity(n_groups);
    for g in 0..n_groups {
        let s = slots[(g + 1) * 2];
        let e = slots[(g + 1) * 2 + 1];
        if s == usize::MAX || e == usize::MAX {
            captures.push(None);
        } else {
            captures.push(Some(s..e));
        }
    }
    Match { range, captures }
}
