//! Where code comes from.

use super::types::FuncId;

/// Source file index (into [`Program::source_files`]) and 1-based line number.
/// `line == 0` means no source location is available. File
/// [`SourceLoc::INLINED`] marks the location of an inlined instruction: the
/// line is then 1 + an index into [`Program::inline_locs`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct SourceLoc {
    pub file: u32,
    pub line: u32,
}

impl SourceLoc {
    pub const NONE: Self = Self { file: 0, line: 0 };
    /// The file of inlined locations (the largest whose packed locations
    /// fit in 31 bits, the most Cranelift keeps of a source location).
    pub const INLINED: u32 = 2047;

    /// The location of entry `index` of [`Program::inline_locs`] (`NONE`
    /// when out of range).
    pub fn inlined(index: usize) -> Self {
        if index + 1 >= 1 << 20 {
            return Self::NONE;
        }
        Self {
            file: Self::INLINED,
            line: index as u32 + 1,
        }
    }

    /// The index into [`Program::inline_locs`] of an inlined location.
    pub fn inlined_index(self) -> Option<usize> {
        (self.file == Self::INLINED && self.line != 0).then(|| self.line as usize - 1)
    }

    pub fn is_valid(self) -> bool {
        self.line != 0
    }

    /// Packs `(file, line)` into a single `u32` (`file <= 2047`, `line <
    /// 2^20`), returning `0` when invalid or out of range.
    pub fn pack(self) -> u32 {
        if self.line == 0 || self.file > Self::INLINED || self.line >= (1 << 20) {
            return 0;
        }
        (self.file << 20) | self.line
    }

    /// Unpacks a value produced by [`Self::pack`].
    pub fn unpack(bits: u32) -> Self {
        let line = bits & ((1 << 20) - 1);
        if line == 0 {
            Self::NONE
        } else {
            Self {
                file: bits >> 20,
                line,
            }
        }
    }
}

/// Where an inlined instruction comes from: it runs as part of `func` at
/// `loc`, a body inlined at `call` (a location of the function it was
/// inlined into). Either location may itself be inlined, so an error raised
/// there shows the frames the calls would have had ([`expand_frames`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct InlineLoc {
    pub func: FuncId,
    pub loc: SourceLoc,
    pub call: SourceLoc,
}

/// Calls `frame(func, loc)` for each frame, innermost first, that location
/// `loc` of function `func` stands for: one, or one per inlined call.
pub fn expand_frames(
    inline_locs: &[InlineLoc],
    func: u32,
    loc: SourceLoc,
    frame: &mut impl FnMut(u32, SourceLoc),
) {
    match loc.inlined_index().and_then(|i| inline_locs.get(i)) {
        Some(e) => {
            expand_frames(inline_locs, e.func.0, e.loc, frame);
            expand_frames(inline_locs, func, e.call, frame);
        }
        None => frame(func, loc),
    }
}
