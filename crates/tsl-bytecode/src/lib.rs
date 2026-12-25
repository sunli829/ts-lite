//! Register bytecode for the interpreter, and its generator from MIR.
//!
//! Instructions are type specialized (`AddI32`, `AddF64`, ...), so the
//! interpreter never inspects value tags. Every MIR variable becomes one
//! register of the frame; registers hold raw 64-bit values.

mod itable_index;
pub use itable_index::ItableIndex;
mod codegen;
mod regalloc;

pub use codegen::{generate, CodegenError};
pub use tsl_mir::{ConvOp, ErrorInfo, Intrinsic, MTy, MathOp, PrimKind, SourceLoc, TypeTest};

/// A register index inside the current frame.
pub type Reg = u16;

/// Marker for "no destination register" (calls of `void` functions).
pub const NO_REG: Reg = Reg::MAX;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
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
        d: Reg,
        op: MathOp,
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
    /// The primitive of `kind` in a union value (`tsl_runtime::unbox_prim`).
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
        d: Reg,
        a: Reg,
        b: Reg,
        equal: bool,
    },
    /// `d` = whether reference `s` is `undefined` (`test` 0), `null` (1)
    /// or either (2): `TypeTest` of those on a reference.
    NullTest {
        d: Reg,
        s: Reg,
        test: u8,
    },
    /// Fails when `s` is `null` or `undefined`. `what` is the
    /// [`tsl_runtime::null_use`] code (use and key kind); `aux` is the
    /// key's string index or register.
    CheckNonNull {
        s: Reg,
        what: u8,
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
        g: u32,
        s: Reg,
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
        d: Reg,
        b: Reg,
        o: Reg,
        kind: u8,
    },
    /// A `native:bytes` store (`BytesSet*`) of `v` into the `u8[]` in `b`
    /// at byte offset `o`.
    BytesSet {
        b: Reg,
        o: Reg,
        v: Reg,
        kind: u8,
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
    /// (`tsl_mir::Inst::ArrayTag`).
    ArrTag {
        a: Reg,
        ty: u32,
    },
    /// Checks the write of `v` at index `i` of array `a` through a site of
    /// array type `ty` (`tsl_mir::Inst::ArrayStoreCheck`).
    ArrStoreCheck {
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
        keys: u32,
        args: u32,
        n: u16,
    },
    DynCall {
        d: Reg,
        args: u32,
        n: u16,
        name: u32,
    },
    Concat {
        d: Reg,
        args: u32,
        n: u16,
    },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Function {
    pub name: String,
    pub n_regs: u32,
    pub n_params: u32,
    /// The parameters' machine types (what a closure passed through `any`
    /// is checked against, see `CastTarget::Func`).
    #[serde(default)]
    pub param_tys: Vec<MTy>,
    pub ret: Option<MTy>,
    pub code: Vec<Op>,
    /// Extended multi-field opcodes referenced by [`Op::Ext`].
    pub ext: Vec<ExtOp>,
    /// Argument registers of calls, host calls and concatenations.
    pub arg_pool: Vec<Reg>,
    /// Registers that hold heap references: the GC roots of a frame.
    pub ptr_regs: Vec<Reg>,
    /// For closures: whether each captured slot holds a reference.
    pub captures: Option<Vec<bool>>,
    /// The signature for calls through `any`.
    pub dyn_sig: tsl_mir::DynSig,
    /// Exception handlers: an error raised by an instruction in
    /// `start..end` continues at `target` with the error in `reg`.
    pub handlers: Vec<Handler>,
    /// Declaration source location (fallback when no instruction-level entry
    /// exists).
    #[serde(default)]
    pub source: SourceLoc,
    /// Run-length encoded `(pc, SourceLoc)` table sorted by `pc`.
    #[serde(default)]
    pub line_table: Vec<(u32, SourceLoc)>,
    /// Null checks fused into the array or field instruction that follows
    /// them, sorted by `pc`: `(pc, what, aux)` as the operands of the
    /// [`Op::CheckNonNull`] it stands for (see [`Op::checks_null`]).
    #[serde(default)]
    pub null_sites: Vec<(u32, u8, u32)>,
    /// Where loops jump back to, sorted by `pc`: there native code can take
    /// over ([`tsl_mir::osr`]).
    #[serde(default)]
    pub loops: Box<[LoopEntry]>,
}

/// The start of a block that a loop jumps back to.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LoopEntry {
    pub pc: u32,
    /// The MIR block.
    pub block: u32,
    /// The MIR variables live there, and the registers they are in.
    pub live: Box<[(u32, Reg)]>,
}

impl Op {
    /// Where the instruction, at `pc`, may jump to.
    pub fn jump_target(&self, pc: u32) -> Option<u32> {
        match *self {
            Op::Jmp { t } | Op::JmpIf { t, .. } | Op::JmpIfNot { t, .. } => Some(t),
            Op::JmpLtI32 { rel, .. }
            | Op::JmpLeI32 { rel, .. }
            | Op::JmpGeI32 { rel, .. }
            | Op::JmpGtI32 { rel, .. }
            | Op::JmpEqI32 { rel, .. }
            | Op::JmpNeI32 { rel, .. }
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

impl Function {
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

/// How a class implements an interface.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ITable {
    /// Offset, size in bytes, and whether it is a reference (for the
    /// write barrier), of each field (size 0: a property the class does
    /// not have, read and written by name).
    pub fields: Vec<(u16, u8, bool)>,
    pub methods: Vec<u32>,
}

/// Whether a class field is not a property of the object (not listed by
/// `Object.keys`, `JSON.stringify`, `console.log`): a private field `#x`,
/// or a field the compiler adds (`m#fn` for methods and accessors of
/// object literals, `x#cap` for variables captured by local classes).
pub fn is_hidden_field(name: &str) -> bool {
    name.starts_with('#') || name.ends_with("#fn") || name.ends_with("#cap")
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Class {
    pub name: String,
    pub kind: tsl_mir::ClassKind,
    pub parent: Option<u32>,
    pub size: u32,
    pub ptr_offsets: Vec<u32>,
    pub vtable: Vec<u32>,
    /// Name, offset, representation and `any` conversion of each field
    /// (for dynamic access).
    pub fields: Vec<(String, u32, tsl_mir::ElemKind, tsl_mir::DynParam)>,
    /// Method names and vtable slots (for dynamic calls).
    pub methods: Vec<(String, u32)>,
    /// The non-zero words of a new object
    /// ([`tsl_mir::ClassLayout::initial_words`]).
    pub init: Vec<(u32, u64)>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HostSig {
    pub name: String,
    pub params: Vec<MTy>,
    pub ret: Option<MTy>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Program {
    #[serde(with = "tsl_mir::parts")]
    pub funcs: Vec<Function>,
    pub classes: Vec<Class>,
    /// The built-in error classes, used for runtime errors.
    pub errors: Option<ErrorInfo>,
    pub n_ifaces: u32,
    pub itables: Vec<ITable>,
    /// By class (then built-in type) and interface: index into `itables`,
    /// of those the class implements.
    pub itable_index: ItableIndex,
    /// By interface: its members by name (see `tsl_mir::IfaceMeta`).
    #[serde(default)]
    pub ifaces: Vec<tsl_mir::IfaceMeta>,
    /// The names of the array types, each with a type id of its own (see
    /// `tsl_mir::Program::array_types`).
    #[serde(default)]
    pub array_types: Vec<String>,
    /// By array type: the checks of values written to its arrays through
    /// sites of other types (see `tsl_mir::ArrayType::check`), and of its
    /// elements by index (tuples).
    #[serde(default)]
    pub array_checks: Vec<(Option<u32>, Vec<Option<u32>>)>,
    /// 64-bit constants as raw bits.
    pub consts: Vec<u64>,
    pub strings: Vec<String>,
    pub globals: Vec<MTy>,
    pub init: u32,
    pub hosts: Vec<HostSig>,
    /// Targets of `CheckedCast`.
    pub casts: Vec<tsl_mir::CastTarget>,
    /// Static types described for the runtime library.
    pub types: Vec<tsl_mir::TypeDesc>,
    /// Property names of dynamic object literals (string indices).
    pub key_lists: Vec<Vec<u32>>,
    /// Number of inline cache sites.
    pub n_ics: u32,
    /// Source file names indexed by [`SourceLoc::file`].
    #[serde(default)]
    pub source_files: Vec<String>,
    /// The origins of inlined locations ([`SourceLoc::inlined`]).
    #[serde(default)]
    pub inline_locs: Vec<tsl_mir::InlineLoc>,
}

impl Program {
    /// Appends the frames of function `func` at `loc`, innermost first: one
    /// per function inlined there, then `func` itself (see
    /// [`Self::format_frame`]).
    pub fn push_frames(&self, func: u32, loc: SourceLoc, out: &mut Vec<String>) {
        tsl_mir::expand_frames(&self.inline_locs, func, loc, &mut |f, l| {
            out.push(self.format_frame(f, l))
        });
    }

    /// The frames of function `func` at `loc` ([`Self::push_frames`]).
    pub fn frames(&self, func: u32, loc: SourceLoc) -> Vec<String> {
        let mut out = Vec::new();
        self.push_frames(func, loc, &mut out);
        out
    }

    /// Formats a stack frame as `func (file:line)` when source info is known,
    /// or `func` otherwise (one frame: `loc` is not inlined).
    pub fn format_frame(&self, func: u32, loc: SourceLoc) -> String {
        let f = &self.funcs[func as usize];
        let loc = if loc.is_valid() { loc } else { f.source };
        if loc.is_valid() {
            if let Some(file) = self.source_files.get(loc.file as usize) {
                if !file.is_empty() {
                    return format!("{} ({}:{})", f.name, file, loc.line);
                }
            }
        }
        f.name.clone()
    }
}

/// Fingerprint of the bytecode and MIR definitions, stored by precompiled
/// binaries so that one built by another version is rejected rather than
/// misread: changes whenever this file or `tsl_mir`'s does.
pub const SCHEMA_HASH: u64 = tsl_mir::fnv1a(include_str!("lib.rs"), tsl_mir::SCHEMA_HASH);
