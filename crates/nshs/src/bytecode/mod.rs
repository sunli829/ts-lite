//! Register bytecode for the interpreter, and its generator from MIR.
//!
//! Instructions are type specialized (`AddI32`, `AddF64`, ...), so the
//! interpreter never inspects value tags. Every MIR variable becomes one
//! register of the frame; registers hold raw 64-bit values.

mod codegen;
mod dispatch;
mod packed;
mod regalloc;

use std::fmt::Write as _;

pub use codegen::{generate, CodegenError};
pub use dispatch::{Dispatch, Entries, ITables};

pub use crate::mir::{ConvOp, ErrorInfo, Intrinsic, MTy, MathOp, PrimKind, SourceLoc, TypeTest};
use crate::{
    diagnostics::names::shown_function,
    mir::{
        items::{Items, Name},
        table::{Lists, Table, Texts, Words},
    },
};

/// A register index inside the current frame.
pub type Reg = u16;

/// Marker for "no destination register" (calls of `void` functions).
pub const NO_REG: Reg = Reg::MAX;

/// An instruction. (`repr`: the interpreter jumps by the first byte. The
/// fields then lie in the order written: small ones first, to fill 8 bytes.)
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum Op {
    ConstI32 {
        d: Reg,
        v: i32,
    },
    /// Loads a 64-bit constant from [`Program::consts`].
    ConstK {
        d: Reg,
        k: u32,
    },
    /// Loads a string from [`Program::strings`].
    ConstStr {
        d: Reg,
        s: u32,
    },
    Mov {
        d: Reg,
        s: Reg,
    },

    AddI32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    /// `d = a.wrapping_add(imm as i32)` (also encodes small `SubI32`).
    AddI32Imm {
        d: Reg,
        a: Reg,
        imm: i16,
    },
    SubI32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    MulI32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    DivI32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    RemI32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    ShlI32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    ShrI32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    UShrI32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    AndI32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    OrI32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    XorI32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    NegI32 {
        d: Reg,
        s: Reg,
    },
    BitNotI32 {
        d: Reg,
        s: Reg,
    },

    AddI64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    SubI64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    MulI64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    DivI64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    RemI64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    ShlI64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    ShrI64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    UShrI64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    AndI64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    OrI64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    XorI64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    NegI64 {
        d: Reg,
        s: Reg,
    },
    BitNotI64 {
        d: Reg,
        s: Reg,
    },

    AddF64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    /// `d = Math.op(a, b)` on `f64`.
    Math {
        op: MathOp,
        d: Reg,
        a: Reg,
        b: Reg,
    },
    SubF64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    MulF64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    DivF64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    RemF64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    PowF64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    NegF64 {
        d: Reg,
        s: Reg,
    },

    AddF32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    SubF32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    MulF32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    DivF32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    RemF32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    PowF32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    NegF32 {
        d: Reg,
        s: Reg,
    },

    NotBool {
        d: Reg,
        s: Reg,
    },

    // Comparisons. `>` and `>=` are emitted as `<` / `<=` with swapped
    // operands.
    EqI32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    NeI32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    LtI32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    LeI32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    EqI64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    NeI64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    LtI64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    LeI64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    EqF64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    NeF64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    LtF64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    LeF64 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    EqF32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    NeF32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    LtF32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    LeF32 {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    EqStr {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    NeStr {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    LtStr {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    LeStr {
        d: Reg,
        a: Reg,
        b: Reg,
    },

    Conv {
        op: ConvOp,
        d: Reg,
        s: Reg,
    },
    StrLen {
        d: Reg,
        s: Reg,
    },
    /// `d = s[i]` (the code unit, as a string) with an `i32` index.
    StrIndex {
        d: Reg,
        s: Reg,
        i: Reg,
    },
    /// `d = s[i]` with a `number` index (must be an integer).
    StrIndexF64 {
        d: Reg,
        s: Reg,
        i: Reg,
    },
    /// `d = s.charCodeAt(i)` (`number` index and result; NaN out of
    /// range).
    StrCodeUnit {
        d: Reg,
        s: Reg,
        i: Reg,
    },
    /// The code point at unit `i` of `s`, as a string.
    StrCodePointStr {
        d: Reg,
        s: Reg,
        i: Reg,
    },
    /// Length in units (1 or 2) of the code point at unit `i` of `s`.
    StrCharLen {
        d: Reg,
        s: Reg,
        i: Reg,
    },
    /// `number` index to `i32`; a non-integer is a `RangeError`.
    ToIndex {
        d: Reg,
        s: Reg,
    },
    ArrLen {
        d: Reg,
        a: Reg,
    },
    ArrGet {
        d: Reg,
        a: Reg,
        i: Reg,
    },
    /// Unchecked `a[i]` (proven in bounds by MIR BCE), specialized by element
    /// width.
    ArrGetU8Fast {
        d: Reg,
        a: Reg,
        i: Reg,
    },
    ArrGetI32Fast {
        d: Reg,
        a: Reg,
        i: Reg,
    },
    ArrGetF64Fast {
        d: Reg,
        a: Reg,
        i: Reg,
    },
    ArrGetRefFast {
        d: Reg,
        a: Reg,
        i: Reg,
    },
    ArrSet {
        a: Reg,
        i: Reg,
        v: Reg,
    },
    /// Unchecked `a[i] = v` (proven `0 <= i < a.length` by MIR BCE),
    /// specialized by element width.
    ArrSetU8Fast {
        a: Reg,
        i: Reg,
        v: Reg,
    },
    ArrSetI32Fast {
        a: Reg,
        i: Reg,
        v: Reg,
    },
    ArrSetF64Fast {
        a: Reg,
        i: Reg,
        v: Reg,
    },
    ArrSetRefFast {
        a: Reg,
        i: Reg,
        v: Reg,
    },
    /// Appends `v`; `d` (if any) receives the new length.
    ArrPush {
        d: Reg,
        a: Reg,
        v: Reg,
    },
    ArrPop {
        d: Reg,
        a: Reg,
    },
    /// A zeroed object of class `class`.
    New {
        d: Reg,
        class: u32,
    },
    /// Gives new object `o` the list `own` of its own properties.
    SetOwn {
        o: Reg,
        own: u32,
    },
    /// Gives fields of new object `o` constants: the [`Image`] at `k` of
    /// [`Program::consts`].
    Init {
        o: Reg,
        k: u32,
    },
    /// Field loads by size; `FGetRef` fails if the field is still zero.
    FGet8 {
        d: Reg,
        o: Reg,
        off: u16,
    },
    FGet32 {
        d: Reg,
        o: Reg,
        off: u16,
    },
    FGet64 {
        d: Reg,
        o: Reg,
        off: u16,
    },
    FGetRef {
        d: Reg,
        o: Reg,
        off: u16,
    },
    FSet8 {
        o: Reg,
        off: u16,
        v: Reg,
    },
    FSet32 {
        o: Reg,
        off: u16,
        v: Reg,
    },
    FSet64 {
        o: Reg,
        off: u16,
        v: Reg,
    },
    /// Stores a reference (with the write barrier).
    FSetRef {
        o: Reg,
        off: u16,
        v: Reg,
    },
    /// Calls virtual-method `slot` of the receiver (first argument) when
    /// `slot` and `args` fit in `u16` (wide form lives in [`ExtOp::CallVirt`]).
    CallVirt {
        d: Reg,
        slot: u16,
        args: u16,
    },
    BoxNew {
        d: Reg,
        is_ref: bool,
    },
    BoxGet {
        d: Reg,
        b: Reg,
    },
    BoxSet {
        b: Reg,
        v: Reg,
    },
    /// Stores a reference in a box (with the write barrier).
    BoxSetRef {
        b: Reg,
        v: Reg,
    },
    /// Captured slot `idx` of closure `env`.
    CapGet {
        d: Reg,
        env: Reg,
        idx: u16,
    },
    /// Stores a non-reference value in mutable capture slot `idx` of closure
    /// `env`.
    CapSet {
        env: Reg,
        idx: u16,
        v: Reg,
    },
    /// Stores a reference value in mutable capture slot `idx` of closure `env`
    /// (with write barrier).
    CapSetRef {
        env: Reg,
        idx: u16,
        v: Reg,
    },
    /// Calls closure `args[0]` (which is also passed as the first
    /// argument).
    CallClo {
        d: Reg,
        args: u32,
    },
    BoxPrim {
        d: Reg,
        s: Reg,
        kind: PrimKind,
    },
    /// The primitive of `kind` in a union value (`crate::runtime::unbox_prim`).
    UnboxPrim {
        d: Reg,
        s: Reg,
        kind: PrimKind,
    },
    /// `typeof` of a union value, or of a primitive of `prim`.
    TypeOf {
        d: Reg,
        s: Reg,
        prim: Option<PrimKind>,
    },
    ValueEq {
        equal: bool,
        d: Reg,
        a: Reg,
        b: Reg,
    },
    /// Jumps to `t` when reference `s` passes `test` of [`Op::NullTest`],
    /// or (3 more) when it does not.
    JmpNull {
        test: u8,
        s: Reg,
        t: u32,
    },
    /// Goes on by the class of reference `s`, as the table in the argument
    /// pool at `args` tells ([`class_target`]): a chain of class tests
    /// ([`crate::mir::class_tests`]).
    JmpClass {
        s: Reg,
        args: u32,
    },
    /// `d` = whether reference `s` is `undefined` (`test` 0), `null` (1)
    /// or either (2): `TypeTest` of those on a reference.
    NullTest {
        d: Reg,
        s: Reg,
        test: u8,
    },
    /// Fails when `s` is `null` or `undefined`. `what` is the
    /// [`crate::runtime::null_use`] code (use and key kind); `aux` is the
    /// key's string index or register.
    CheckNonNull {
        what: u8,
        s: Reg,
        aux: u32,
    },
    DictGet {
        d: Reg,
        o: Reg,
        k: Reg,
    },
    DictSet {
        o: Reg,
        k: Reg,
        v: Reg,
    },
    DictDelete {
        d: Reg,
        o: Reg,
        k: Reg,
    },
    DictHas {
        d: Reg,
        o: Reg,
        k: Reg,
    },
    DictKeys {
        d: Reg,
        o: Reg,
    },
    /// `o[i]` on `any` values.
    DynIndex {
        d: Reg,
        o: Reg,
        i: Reg,
    },

    GlobalGet {
        d: Reg,
        g: u32,
    },
    GlobalSet {
        s: Reg,
        g: u32,
    },

    /// Calls `func`; its arguments are listed in the argument pool starting
    /// at `args` (wide form lives in [`ExtOp::Call`]).
    Call {
        d: Reg,
        func: u16,
        args: u16,
    },

    /// Dispatches an out-of-line [`ExtOp`] stored in `Function::ext[idx]`.
    Ext {
        idx: u32,
    },

    Jmp {
        t: u32,
    },
    JmpIf {
        c: Reg,
        t: u32,
    },
    JmpIfNot {
        c: Reg,
        t: u32,
    },
    /// Fused compare-and-branch instructions using signed 16-bit PC-relative
    /// offsets (`target = pc.wrapping_add_signed(rel as isize)` after fetch).
    JmpLtI32 {
        a: Reg,
        b: Reg,
        rel: i16,
    },
    JmpLeI32 {
        a: Reg,
        b: Reg,
        rel: i16,
    },
    JmpGeI32 {
        a: Reg,
        b: Reg,
        rel: i16,
    },
    JmpGtI32 {
        a: Reg,
        b: Reg,
        rel: i16,
    },
    JmpEqI32 {
        a: Reg,
        b: Reg,
        rel: i16,
    },
    JmpNeI32 {
        a: Reg,
        b: Reg,
        rel: i16,
    },
    JmpEqStr {
        a: Reg,
        b: Reg,
        rel: i16,
    },
    JmpNeStr {
        a: Reg,
        b: Reg,
        rel: i16,
    },
    JmpLtF64 {
        a: Reg,
        b: Reg,
        rel: i16,
    },
    JmpNotLtF64 {
        a: Reg,
        b: Reg,
        rel: i16,
    },
    JmpLeF64 {
        a: Reg,
        b: Reg,
        rel: i16,
    },
    JmpNotLeF64 {
        a: Reg,
        b: Reg,
        rel: i16,
    },
    /// Fused compare-with-immediate-and-branch instructions.
    JmpLtI32Imm {
        a: Reg,
        imm: i16,
        rel: i16,
    },
    JmpLeI32Imm {
        a: Reg,
        imm: i16,
        rel: i16,
    },
    JmpGeI32Imm {
        a: Reg,
        imm: i16,
        rel: i16,
    },
    JmpGtI32Imm {
        a: Reg,
        imm: i16,
        rel: i16,
    },
    /// Fused loop backedge superinstructions: `i = i.wrapping_add(1); if i <
    /// lim { goto pc + rel }`.
    IncLtJmpI32 {
        i: Reg,
        lim: Reg,
        rel: i16,
    },
    IncLeJmpI32 {
        i: Reg,
        lim: Reg,
        rel: i16,
    },
    IncLtJmpI32Imm {
        i: Reg,
        imm: i16,
        rel: i16,
    },
    IncLeJmpI32Imm {
        i: Reg,
        imm: i16,
        rel: i16,
    },
    Ret {
        s: Reg,
    },
    RetVoid,
    /// Throws the error object in `s`.
    Throw {
        s: Reg,
    },
    Unreachable,
    /// A `native:bytes` load (`BytesGet*`, see [`bytes_kind`]) from the
    /// `u8[]` in `b` at byte offset `o`; a `RangeError` out of bounds.
    BytesGet {
        kind: u8,
        d: Reg,
        b: Reg,
        o: Reg,
    },
    /// A `native:bytes` store (`BytesSet*`) of `v` into the `u8[]` in `b`
    /// at byte offset `o`.
    BytesSet {
        kind: u8,
        b: Reg,
        o: Reg,
        v: Reg,
    },
    /// `BytesElemIndex`: the `f64` index `i` as an element index below the
    /// `i32` `len` (a `RangeError` otherwise).
    ElemIndex {
        d: Reg,
        i: Reg,
        len: Reg,
    },
    /// `BytesElemSlot`: as [`Op::ElemIndex`], -1 instead of the error.
    ElemSlot {
        d: Reg,
        i: Reg,
        len: Reg,
    },
}

const _: () = assert!(std::mem::size_of::<Op>() == 8);

/// Constants of the fields of an object ([`Op::Init`]), as words of
/// [`Program::consts`]: a bit for each of the first 64 words after the
/// object's header that is all written, one for each that is in part, the
/// former words, then the latter, each after the mask of what stays.
#[derive(Debug, Default)]
pub struct Image {
    /// By word: the bits written, and which they are.
    words: std::collections::BTreeMap<u32, (u64, u64)>,
}

impl Image {
    /// `size` bytes at `offset` of the object are those of `value`.
    pub fn set(&mut self, offset: u32, size: u32, value: u64) {
        let (word, shift) = ((offset - 8) / 8, (offset % 8) * 8);
        let mask = u64::MAX >> (64 - 8 * size);
        let (bits, which) = self.words.entry(word).or_default();
        *bits |= (value & mask) << shift;
        *which |= mask << shift;
    }

    pub fn encode(&self) -> Vec<u64> {
        let (whole, part): (Vec<_>, Vec<_>) =
            (self.words.iter()).partition(|(_, (_, which))| *which == u64::MAX);
        let set = |words: &[(&u32, &(u64, u64))]| words.iter().map(|(w, _)| 1u64 << **w).sum();
        let mut out = vec![set(&whole), set(&part)];
        out.extend(whole.iter().map(|(_, (bits, _))| *bits));
        out.extend(part.iter().flat_map(|(_, (bits, which))| [!which, *bits]));
        out
    }
}

/// The loads and stores of [`Op::BytesGet`] / [`Op::BytesSet`], by kind.
const BYTES_OPS: [Intrinsic; 15] = [
    Intrinsic::BytesGetI8,
    Intrinsic::BytesGetU8,
    Intrinsic::BytesGetI16,
    Intrinsic::BytesGetU16,
    Intrinsic::BytesGetI32,
    Intrinsic::BytesGetU32,
    Intrinsic::BytesGetF32,
    Intrinsic::BytesGetF64,
    Intrinsic::BytesGetI64,
    Intrinsic::BytesSet8,
    Intrinsic::BytesSet16,
    Intrinsic::BytesSet32,
    Intrinsic::BytesSetF32,
    Intrinsic::BytesSetF64,
    Intrinsic::BytesSetI64,
];

/// Bit of a bytes kind: little endian.
const BYTES_LITTLE: u8 = 0x80;

/// The `kind` of [`Op::BytesGet`] / [`Op::BytesSet`] for load or store `op`
/// with the given byte order (`None` for other intrinsics).
pub fn bytes_kind(op: Intrinsic, little: bool) -> Option<u8> {
    let i = BYTES_OPS.iter().position(|&o| o == op)? as u8;
    Some(if little { i | BYTES_LITTLE } else { i })
}

/// The load or store and the byte order (little endian?) of a bytes `kind`.
pub fn bytes_op(kind: u8) -> (Intrinsic, bool) {
    (
        BYTES_OPS[(kind & !BYTES_LITTLE) as usize],
        kind & BYTES_LITTLE != 0,
    )
}

/// The table of an [`Op::JmpClass`]: 32-bit words, each as two registers of
/// the argument pool, the low half first. They are where to go on by
/// default, how many classes follow, the class most expected and where it
/// goes on, then all classes, sorted, each with where it goes on.
pub fn class_table(other: u32, first: (u32, u32), classes: &[(u32, u32)]) -> Vec<Reg> {
    let pairs = classes.iter().flat_map(|&(class, pc)| [class, pc]);
    [other, classes.len() as u32, first.0, first.1]
        .into_iter()
        .chain(pairs)
        .flat_map(|word| [word as Reg, (word >> 16) as Reg])
        .collect()
}

/// Where the [`class_table`] at the start of `table` tells to go on for an
/// object of `class`, or what is none (`None`).
#[inline]
pub fn class_target(table: &[Reg], class: Option<u32>) -> u32 {
    let word = |i: usize| u32::from(table[2 * i]) | u32::from(table[2 * i + 1]) << 16;
    let Some(class) = class else {
        return word(0);
    };
    if word(2) == class {
        return word(3);
    }
    let (mut low, mut high) = (0, word(1) as usize);
    while low < high {
        let middle = (low + high) / 2;
        match word(4 + 2 * middle).cmp(&class) {
            std::cmp::Ordering::Less => low = middle + 1,
            std::cmp::Ordering::Equal => return word(5 + 2 * middle),
            std::cmp::Ordering::Greater => high = middle,
        }
    }
    word(0)
}

/// The most operands of an [`ExtOp::Intrinsic`].
pub const MAX_INTRINSIC_ARGS: usize = 8;

/// Out-of-line extended instructions referenced by [`Op::Ext`] so that every
/// hot [`Op`] stays strictly 8 bytes for I-cache density.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ExtOp {
    /// `n` (at most [`MAX_INTRINSIC_ARGS`]) operands from the argument
    /// pool at `args`.
    Intrinsic {
        d: Reg,
        op: Intrinsic,
        args: u32,
        n: u8,
    },
    /// Copies fields of `s` to new object `o`: the ranges at `k` of
    /// [`Program::consts`], their number, then each as start and size.
    FieldsCopy {
        o: Reg,
        s: Reg,
        k: u32,
    },
    /// A new array of array type `ty` ([`Program::array_types`]).
    ArrNew {
        d: Reg,
        size: u8,
        is_ref: bool,
        prim: u8,
        args: u32,
        n: u16,
        ty: u32,
    },
    /// Gives array `a` array type `ty` unless it has one
    /// (`crate::mir::Inst::ArrayTag`).
    ArrTag {
        a: Reg,
        ty: u32,
    },
    /// Checks the write of `v` at index `i` of array `a` through a site of
    /// array type `ty`; `d` is what to write
    /// (`crate::mir::Inst::ArrayStoreCheck`).
    ArrStoreCheck {
        d: Reg,
        a: Reg,
        i: Reg,
        v: Reg,
        ty: u32,
    },
    Call {
        d: Reg,
        func: u32,
        args: u32,
    },
    CallVirt {
        d: Reg,
        slot: u32,
        args: u32,
    },
    CallHost {
        d: Reg,
        host: u32,
        args: u32,
    },
    InstOf {
        d: Reg,
        o: Reg,
        class: u32,
    },
    IGet {
        d: Reg,
        o: Reg,
        iface: u16,
        member: u16,
    },
    ISet {
        o: Reg,
        iface: u16,
        member: u16,
        v: Reg,
    },
    ICall {
        d: Reg,
        iface: u16,
        method: u16,
        args: u32,
    },
    NewClo {
        d: Reg,
        func: u32,
        args: u32,
        n: u16,
    },
    /// A test on a union value, or on a primitive of `prim`.
    TypeTest {
        d: Reg,
        s: Reg,
        test: TypeTest,
        prim: Option<PrimKind>,
    },
    CheckedCast {
        d: Reg,
        s: Reg,
        t: u32,
    },
    DynGet {
        d: Reg,
        o: Reg,
        name: u32,
        ic: u32,
    },
    DictNew {
        d: Reg,
        size: u8,
        is_ref: bool,
        prim: u8,
        /// The type of arrays of its values.
        ty: u32,
        keys: u32,
        args: u32,
        n: u16,
    },
    /// A [`ExtOp::DynResult`] follows. The function may be entered as by
    /// [`Op::Call`]: `how` says then what that one is to do.
    DynCall {
        d: Reg,
        how: Reg,
        args: u32,
        n: u16,
        name: u32,
    },
    /// Makes the result in `d` of a function entered by
    /// [`ExtOp::DynCall`] an `any` value, as register `how` says.
    DynResult {
        d: Reg,
        how: Reg,
    },
    Concat {
        d: Reg,
        args: u32,
        n: u16,
    },
    /// As `Intrinsic`, for the ones on ranges of bytes (`BytesCopy`,
    /// `BytesRepeat`, `BytesGrow`), which `interp::fast` does itself.
    BytesRange {
        d: Reg,
        op: Intrinsic,
        args: u32,
        n: u8,
    },
    /// As `Intrinsic`, for `ArrayFind`, `ArrayFindNumber` and
    /// `ArrayFindBoolean`, which `interp::fast` does itself.
    ArrayFind {
        d: Reg,
        op: Intrinsic,
        args: u32,
        n: u8,
    },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Function {
    pub n_regs: u32,
    pub n_params: u32,
    pub ret: Option<MTy>,
    #[serde(with = "packed")]
    pub code: Items<Op>,
    /// Extended multi-field opcodes referenced by [`Op::Ext`].
    pub ext: Items<ExtOp>,
    /// Argument registers of calls, host calls and concatenations.
    pub arg_pool: Items<Reg>,
    /// Registers that hold heap references: the GC roots of a frame.
    pub ptr_regs: Items<Reg>,
    /// Exception handlers: an error raised by an instruction in
    /// `start..end` continues at `target` with the error in `reg`.
    pub handlers: Items<Handler>,
    /// Where loops jump back to, sorted by `pc`: there native code can take
    /// over ([`crate::mir::osr`]).
    #[serde(default)]
    pub loops: Items<LoopEntry>,
}

/// What is told of a [`Function`], not needed to run it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FunctionInfo {
    pub name: String,
    /// The parameters' machine types (what a closure passed through `any`
    /// is checked against, see `CastTarget::Func`).
    pub param_tys: Vec<MTy>,
    /// For closures: whether each captured slot holds a reference.
    pub captures: Option<Vec<bool>>,
    /// Declaration source location (fallback when no instruction-level entry
    /// exists).
    pub source: SourceLoc,
    /// Run-length encoded `(pc, SourceLoc)` table sorted by `pc`.
    pub line_table: Vec<(u32, SourceLoc)>,
    /// Null checks fused into the array or field instruction that follows
    /// them, sorted by `pc`: `(pc, what, aux)` as the operands of the
    /// [`Op::CheckNonNull`] it stands for (see [`Op::checks_null`]).
    pub null_sites: Vec<(u32, u8, u32)>,
}

/// The start of a block that a loop jumps back to.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LoopEntry {
    pub pc: u32,
    /// The MIR block.
    pub block: u32,
    /// The MIR variables live there, and the registers they are in.
    pub live: Items<(u32, Reg)>,
}

impl Op {
    /// Where the instruction, at `pc`, may jump to.
    pub fn jump_target(&self, pc: u32) -> Option<u32> {
        match *self {
            Op::Jmp { t }
            | Op::JmpIf { t, .. }
            | Op::JmpIfNot { t, .. }
            | Op::JmpNull { t, .. } => Some(t),
            Op::JmpLtI32 { rel, .. }
            | Op::JmpLeI32 { rel, .. }
            | Op::JmpGeI32 { rel, .. }
            | Op::JmpGtI32 { rel, .. }
            | Op::JmpEqI32 { rel, .. }
            | Op::JmpNeI32 { rel, .. }
            | Op::JmpEqStr { rel, .. }
            | Op::JmpNeStr { rel, .. }
            | Op::JmpLtF64 { rel, .. }
            | Op::JmpNotLtF64 { rel, .. }
            | Op::JmpLeF64 { rel, .. }
            | Op::JmpNotLeF64 { rel, .. }
            | Op::JmpLtI32Imm { rel, .. }
            | Op::JmpLeI32Imm { rel, .. }
            | Op::JmpGeI32Imm { rel, .. }
            | Op::JmpGtI32Imm { rel, .. }
            | Op::IncLtJmpI32 { rel, .. }
            | Op::IncLeJmpI32 { rel, .. }
            | Op::IncLtJmpI32Imm { rel, .. }
            | Op::IncLeJmpI32Imm { rel, .. } => Some((pc + 1).wrapping_add_signed(rel.into())),
            _ => None,
        }
    }

    /// Whether the instruction fails (as a [`Op::CheckNonNull`] of that
    /// register would) when the object it reads or writes, register `r`,
    /// is `undefined` / `null`: the array and field instructions, into
    /// which the code generator fuses a check of their object
    /// ([`Function::null_sites`]).
    pub fn checks_null(&self, r: Reg) -> bool {
        match *self {
            Op::ArrLen { a, .. }
            | Op::ArrGet { a, .. }
            | Op::ArrGetU8Fast { a, .. }
            | Op::ArrGetI32Fast { a, .. }
            | Op::ArrGetF64Fast { a, .. }
            | Op::ArrGetRefFast { a, .. }
            | Op::ArrSet { a, .. }
            | Op::ArrSetU8Fast { a, .. }
            | Op::ArrSetI32Fast { a, .. }
            | Op::ArrSetF64Fast { a, .. }
            | Op::ArrSetRefFast { a, .. } => a == r,
            Op::FGet8 { o, .. }
            | Op::FGet32 { o, .. }
            | Op::FGet64 { o, .. }
            | Op::FGetRef { o, .. }
            | Op::FSet8 { o, .. }
            | Op::FSet32 { o, .. }
            | Op::FSet64 { o, .. }
            | Op::FSetRef { o, .. } => o == r,
            _ => false,
        }
    }
}

impl FunctionInfo {
    /// Source location of bytecode instruction `pc`, falling back to
    /// `self.source`.
    pub fn loc_at(&self, pc: u32) -> SourceLoc {
        let i = self.line_table.partition_point(|&(p, _)| p <= pc);
        if let Some(idx) = i.checked_sub(1) {
            let loc = self.line_table[idx].1;
            if loc.is_valid() {
                return loc;
            }
        }
        self.source
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Handler {
    pub start: u32,
    pub end: u32,
    pub target: u32,
    pub reg: Reg,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Class {
    pub name: Name,
    pub kind: crate::mir::ClassKind,
    /// What `typeof` gives for its objects.
    pub type_of: crate::mir::TypeOfTag,
    pub parent: Option<u32>,
    /// Name, offset, representation and `any` conversion of each field
    /// (for dynamic access).
    pub fields: Items<(Name, u32, crate::mir::ElemKind, crate::mir::DynParam)>,
    /// By field, whether it is one of the standard library's own, not
    /// listed as a property; empty when none is.
    pub internal: Box<[bool]>,
    /// See [`crate::mir::ClassLayout::tags`].
    pub tags: Box<[u32]>,
    /// For the class of errors: that of the standard library they are of.
    pub error: Option<Name>,
    /// Method names and vtable slots (for dynamic calls).
    pub methods: Items<(Name, u32)>,
    /// See [`crate::hir::Class::own_methods`].
    pub own_methods: Box<[Name]>,
    /// See [`crate::hir::Class::shown`].
    pub shown: Option<Name>,
    /// What listing the own properties of its objects needs, made when it
    /// first is.
    #[serde(skip)]
    pub own: OwnCache,
    /// See [`crate::mir::ClassLayout::key`].
    pub key: u64,
}

/// [`Class::own`]: made from the class, so no part of what it is.
#[derive(Debug, Clone, Default)]
pub struct OwnCache {
    pub fields: std::sync::OnceLock<OwnFields>,
    pub json: std::sync::OnceLock<JsonFields>,
}

/// How `JSON.stringify` writes the objects of a class.
#[derive(Debug, Clone)]
pub struct JsonFields {
    /// Whether that calls code of the program.
    pub calls: bool,
    /// By field, `"name":`, or `None` for one that is no property it writes;
    /// `None` when it takes more than the fields to tell.
    pub keys: Option<Vec<Option<Box<str>>>>,
}

impl PartialEq for OwnCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// How the fields of a class are gone through for those that an object has
/// (a literal of a type with a hundred optional properties has few).
#[derive(Debug, Clone)]
pub struct OwnFields {
    /// The offset of the first 8-byte word with fields, and the words from
    /// it on in a new object.
    pub start: u32,
    pub new: Vec<u64>,
    /// By word, where its fields which start `undefined` begin in `fields`
    /// (and, last, where they end): a word that still is as in a new object
    /// has none of them.
    pub at: Vec<u32>,
    pub fields: Vec<u32>,
    /// The other fields.
    pub others: Vec<u32>,
    /// Whether the name of one is an array index (which go first).
    pub indexed: bool,
    /// Whether one is for a function that an object may have for a method.
    pub functions: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HostSig {
    pub name: String,
    pub params: Vec<MTy>,
    pub ret: Option<MTy>,
}

/// A module of a program that others can go on from (`crate::driver::Linking`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LinkedModule {
    pub name: String,
    /// Its number in the names of its declarations (`#mN.f`).
    pub number: u32,
    /// The modules it imports, by name.
    pub imports: Vec<String>,
    /// The variables telling that parts of its code ran.
    pub runs: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Program {
    pub funcs: Table<Function>,
    /// By function.
    pub infos: Table<FunctionInfo>,
    /// By function: the signature for calls through `any`.
    pub dyn_sigs: Table<crate::mir::DynSig>,
    pub classes: Table<Class>,
    /// By class: how its objects are made ([`Program::new_object`]).
    pub new_objects: Lists,
    /// By class: the classes whose objects are instances of it
    /// ([`crate::mir::instances`]).
    pub instances: Lists,
    /// The layouts objects have: where the references are.
    pub layouts: Lists,
    /// By type the number of its layout: of the classes, then the
    /// `closures`, then the `array_types`.
    pub type_layouts: Words,
    /// The functions closures are made of: each its number, how they are
    /// compared (`FnIdentity as u32`) and its key (`ClosureInfo::key`, two
    /// words).
    pub closures: Lists,
    /// The methods of the classes and how they implement interfaces.
    pub dispatch: Dispatch,
    /// The built-in error classes, used for runtime errors.
    pub errors: Option<ErrorInfo>,
    pub n_ifaces: u32,
    /// By interface: its members by name (see `crate::mir::IfaceMeta`).
    pub ifaces: Table<crate::mir::IfaceMeta>,
    /// The names of the array types, each with a type id of its own (see
    /// `crate::mir::Program::array_types`).
    pub array_types: Texts,
    /// By array type: the checks of values written to its arrays through
    /// sites of other types.
    pub array_checks: Table<crate::mir::ArrayChecks>,
    /// 64-bit constants as raw bits.
    pub consts: Vec<u64>,
    pub strings: Texts,
    pub globals: Vec<MTy>,
    /// In a program that others can go on from: the keys of its globals and
    /// array types (see [`crate::mir::ClassLayout::key`]).
    pub global_keys: Vec<u64>,
    pub array_keys: Vec<u64>,
    /// And its modules (set by the driver).
    pub modules: Vec<LinkedModule>,
    pub init: u32,
    pub hosts: Table<HostSig>,
    /// Targets of `CheckedCast`.
    pub casts: Table<crate::mir::CastTarget>,
    /// Static types described for the runtime library.
    pub types: Table<crate::mir::TypeDesc>,
    /// Property names of dynamic object literals (string indices).
    pub key_lists: Lists,
    /// See [`crate::mir::Program::own_lists`].
    pub own_lists: Lists,
    /// Number of inline cache sites.
    pub n_ics: u32,
    /// The places in the sources of the code.
    pub places: crate::mir::Places,
}

/// How a new object of a class is made: read where the program is kept, as
/// that is done before anything else is asked of most classes.
#[derive(Clone, Copy)]
pub struct NewObject<'p>(&'p [u32]);

impl<'p> NewObject<'p> {
    fn list(class: &crate::mir::ClassLayout) -> Vec<u32> {
        let words = class.initial_words().into_iter();
        std::iter::once(class.size)
            .chain(words.flat_map(|(at, w)| [at, w as u32, (w >> 32) as u32]))
            .collect()
    }

    #[inline]
    pub fn size(self) -> u32 {
        self.0[0]
    }

    /// Its words that are not zero, by offset
    /// ([`crate::mir::ClassLayout::initial_words`]).
    #[inline]
    pub fn words(self) -> impl Iterator<Item = (u32, u64)> + use<'p> {
        let (words, _) = self.0[1..].as_chunks::<3>();
        (words.iter()).map(|[at, low, high]| (*at, (*high as u64) << 32 | *low as u64))
    }
}

impl Program {
    /// How the objects of class `class` are made.
    #[inline]
    pub fn new_object(&self, class: u32) -> NewObject<'_> {
        NewObject(&self.new_objects[class as usize])
    }

    /// Drops what was decoded of the tables, to be decoded again where it is
    /// used again: most functions run once, when the program starts, and
    /// those that run often are native code.
    pub fn forget_decoded(&mut self) {
        self.funcs.forget();
        self.infos.forget();
        self.dyn_sigs.forget();
        self.classes.forget();
        self.ifaces.forget();
        self.array_checks.forget();
        self.casts.forget();
        self.hosts.forget();
        self.types.forget();
    }

    /// The class of objects of GC type `type_id`, when the types of the
    /// classes start at `first_class`.
    pub fn class_of_type(&self, type_id: u32, first_class: u32) -> Option<&Class> {
        self.classes.get(type_id.checked_sub(first_class)? as usize)
    }

    /// The function of the method named `name` of the objects of GC type
    /// `type_id` ([`Program::class_of_type`]).
    pub fn method_of_type(&self, type_id: u32, first_class: u32, name: &str) -> Option<u32> {
        let class = self.class_of_type(type_id, first_class)?;
        let (_, slot) = class.methods.iter().find(|m| m.0 == name)?;
        Some(self.dispatch.vtable(type_id - first_class, *slot))
    }

    /// Appends the frames of function `func` at `loc`, innermost first: one
    /// per function inlined there, then `func` itself (see
    /// [`Self::format_frame`]).
    pub fn push_frames(&self, func: u32, loc: SourceLoc, out: &mut Vec<String>) {
        (self.places).expand_frames(func, loc, &mut |f, l| {
            if !self.is_entry(f) {
                out.push(self.format_frame(f, l));
            }
        });
    }

    /// Whether function `func` only calls a method as written (or another
    /// function in its place, see `crate::driver::methods`), or one read from
    /// a prototype: no call of the program.
    fn is_entry(&self, func: u32) -> bool {
        if self.dyn_sigs[func as usize].closure.identity == crate::mir::FnIdentity::Prototype {
            return true;
        }
        let name = &*self.infos[func as usize].name;
        let written = |f: &str| shown_function(f).len() < f.len() && shown_function(f) == name;
        (0..self.infos.len()).any(|i| written(&self.infos[i].name))
    }

    /// Appends the lines `stack` has for a call of function `func`, which was
    /// at `loc`.
    pub fn write_trace(&self, func: u32, loc: SourceLoc, out: &mut String) {
        (self.places).expand_frames(func, loc, &mut |f, l| {
            if self.is_entry(f) {
                return;
            }
            out.push_str("\n    at ");
            self.write_frame(f, l, out);
        });
    }

    /// The frames of function `func` at `loc` ([`Self::push_frames`]).
    pub fn frames(&self, func: u32, loc: SourceLoc) -> Vec<String> {
        let mut out = Vec::new();
        self.push_frames(func, loc, &mut out);
        out
    }

    /// Formats a stack frame as `func (file:line:column)` when source info is
    /// known, or `func` otherwise (one frame: `loc` is not inlined).
    pub fn format_frame(&self, func: u32, loc: SourceLoc) -> String {
        let mut out = String::new();
        self.write_frame(func, loc, &mut out);
        out
    }

    /// Appends [`Self::format_frame`] to `out`.
    pub fn write_frame(&self, func: u32, loc: SourceLoc, out: &mut String) {
        let f = &self.infos[func as usize];
        let loc = if loc.is_valid() { loc } else { f.source };
        out.push_str(shown_function(&f.name));
        if let Some((file, line, column)) = self.places.find(loc) {
            out.push_str(" (");
            out.push_str(file);
            // (Writing to a string does not fail.)
            let _ = write!(out, ":{line}:{column})");
        }
    }
}

/// Fingerprint of the bytecode and MIR definitions, stored by precompiled
/// binaries so that one built by another version is rejected rather than
/// misread: changes whenever this crate's files with them or `mir`'s do.
pub const SCHEMA_HASH: u64 = crate::mir::hash_files(
    &[
        include_str!("mod.rs"),
        include_str!("dispatch.rs"),
        include_str!("packed.rs"),
    ],
    crate::mir::SCHEMA_HASH,
);
