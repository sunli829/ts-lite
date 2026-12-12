//! Register bytecode for the interpreter, and its generator from MIR.
//!
//! Instructions are type specialized (`AddI32`, `AddF64`, ...), so the
//! interpreter never inspects value tags. Every MIR variable becomes one
//! register of the frame; registers hold raw 64-bit values.

mod codegen;
mod regalloc;

pub use codegen::{generate, CodegenError};
pub use tsl_mir::{ConvOp, ErrorInfo, Intrinsic, MTy, MathOp, PrimKind, TypeTest};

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
    /// A standard library function of the runtime: `n` raw arguments from
    /// the pool at `args`; `d` may be `NO_REG`.
    Intrinsic {
        d: Reg,
        op: Intrinsic,
        args: u32,
        n: u8,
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
    StrCharAt {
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
    /// A new array with `n` elements from the argument pool.
    ArrNew {
        d: Reg,
        size: u8,
        is_ref: bool,
        prim: u8,
        args: u32,
        n: u16,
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
    /// Unchecked `a[i]` (proven in bounds by MIR BCE).
    ArrGetFast {
        d: Reg,
        a: Reg,
        i: Reg,
    },
    ArrSet {
        a: Reg,
        i: Reg,
        v: Reg,
    },
    /// Unchecked `a[i] = v` (proven `0 <= i < a.length` by MIR BCE).
    ArrSetFast {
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
    /// Nullable reference field load (decompresses when `compressed-ptrs` is
    /// on, without failing when zero).
    FGetRefNull {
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
    /// Calls virtual-method `slot` of the receiver (first argument).
    CallVirt {
        d: Reg,
        slot: u32,
        args: u32,
    },
    InstOf {
        d: Reg,
        o: Reg,
        class: u32,
    },
    /// Interface field access through the itable of the object's class.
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
    /// Stores a non-reference value in mutable capture slot `idx` of closure `env`.
    CapSet {
        env: Reg,
        idx: u16,
        v: Reg,
    },
    /// Stores a reference value in mutable capture slot `idx` of closure `env` (with write barrier).
    CapSetRef {
        env: Reg,
        idx: u16,
        v: Reg,
    },
    /// A closure of `func` with `n` captures from the argument pool.
    NewClo {
        d: Reg,
        func: u32,
        args: u32,
        n: u16,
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
    UnboxPrim {
        d: Reg,
        s: Reg,
    },
    TypeTest {
        d: Reg,
        s: Reg,
        test: TypeTest,
    },
    TypeOf {
        d: Reg,
        s: Reg,
    },
    ValueEq {
        d: Reg,
        a: Reg,
        b: Reg,
        equal: bool,
    },
    CheckNonNull {
        s: Reg,
    },
    /// Converts an `any` value with `Program::casts[t]`.
    CheckedCast {
        d: Reg,
        s: Reg,
        t: u32,
    },
    /// Parses string `s` into `Program::json_types[t]`.
    JsonParse {
        d: Reg,
        s: Reg,
        t: u32,
    },
    /// Property `strings[name]` of an `any` value (inline cache `ic`).
    DynGet {
        d: Reg,
        o: Reg,
        name: u32,
        ic: u32,
    },
    /// A dynamic object: keys `key_lists[keys]`, values in `n` pool
    /// registers.
    DynObject {
        d: Reg,
        keys: u32,
        args: u32,
        n: u16,
    },
    /// A thrown value as an error object (see `hir::ExprKind::ToError`).
    ToError {
        d: Reg,
        s: Reg,
    },
    /// A dictionary: keys `key_lists[keys]`, values in `n` pool registers.
    DictNew {
        d: Reg,
        size: u8,
        is_ref: bool,
        prim: u8,
        keys: u32,
        args: u32,
        n: u16,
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
    /// `delete o.strings[name]`
    DynDelete {
        d: Reg,
        o: Reg,
        name: u32,
    },
    /// `+` on `any` values.
    DynAdd {
        d: Reg,
        a: Reg,
        b: Reg,
    },
    /// Calls the `any` value in the first of `n` pool registers (or its
    /// method `strings[name]`, unless `name` is `u32::MAX`) with the
    /// others.
    DynCall {
        d: Reg,
        args: u32,
        n: u16,
        name: u32,
    },
    /// `o.strings[name] = v` on an `any` object (inline cache `ic`).
    DynSet {
        o: Reg,
        name: u32,
        v: Reg,
        ic: u32,
    },
    /// `o[i]` on `any` values.
    DynIndex {
        d: Reg,
        o: Reg,
        i: Reg,
    },
    /// `o[i] = v` on `any` values.
    DynSetIndex {
        o: Reg,
        i: Reg,
        v: Reg,
    },
    /// Concatenates `n` registers listed in the argument pool, followed in
    /// the pool by four entries holding the operand kinds
    /// ([`tsl_mir::concat_kinds`], low 16 bits first).
    Concat {
        d: Reg,
        args: u32,
        n: u16,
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
    /// at `args` (the callee's parameter count gives their number).
    Call {
        d: Reg,
        func: u32,
        args: u32,
    },
    CallHost {
        d: Reg,
        host: u32,
        args: u32,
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
    /// Fused compare-and-branch instructions (M5.10).
    JmpLtI32 {
        a: Reg,
        b: Reg,
        t: u32,
    },
    JmpLeI32 {
        a: Reg,
        b: Reg,
        t: u32,
    },
    JmpGeI32 {
        a: Reg,
        b: Reg,
        t: u32,
    },
    JmpGtI32 {
        a: Reg,
        b: Reg,
        t: u32,
    },
    JmpEqI32 {
        a: Reg,
        b: Reg,
        t: u32,
    },
    JmpNeI32 {
        a: Reg,
        b: Reg,
        t: u32,
    },
    JmpLtF64 {
        a: Reg,
        b: Reg,
        t: u32,
    },
    JmpNotLtF64 {
        a: Reg,
        b: Reg,
        t: u32,
    },
    JmpLeF64 {
        a: Reg,
        b: Reg,
        t: u32,
    },
    JmpNotLeF64 {
        a: Reg,
        b: Reg,
        t: u32,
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
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Function {
    pub name: String,
    pub n_regs: u32,
    pub n_params: u32,
    pub ret: Option<MTy>,
    pub code: Vec<Op>,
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
    /// Offset, size in bytes and "must not be null" of each field.
    /// Offset, size, whether it is a non-null reference (checked when
    /// read), whether it is a reference (for the write barrier).
    pub fields: Vec<(u16, u8, bool, bool)>,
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
    pub parent: Option<u32>,
    pub size: u32,
    pub ptr_offsets: Vec<u32>,
    pub vtable: Vec<u32>,
    /// Name, offset, representation and `any` conversion of each field
    /// (for dynamic access).
    pub fields: Vec<(String, u32, tsl_mir::ElemKind, tsl_mir::DynParam)>,
    /// Method names and vtable slots (for dynamic calls).
    pub methods: Vec<(String, u32)>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HostSig {
    pub name: String,
    pub params: Vec<MTy>,
    pub ret: Option<MTy>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Program {
    pub funcs: Vec<Function>,
    pub classes: Vec<Class>,
    /// The built-in error classes, used for runtime errors.
    pub errors: Option<ErrorInfo>,
    pub n_ifaces: u32,
    pub itables: Vec<ITable>,
    /// `itable_index[class * n_ifaces + iface]`: index into `itables`, or
    /// `u32::MAX` when the class does not implement the interface.
    pub itable_index: Vec<u32>,
    /// 64-bit constants as raw bits.
    pub consts: Vec<u64>,
    pub strings: Vec<String>,
    pub globals: Vec<MTy>,
    pub init: u32,
    pub hosts: Vec<HostSig>,
    /// Targets of `CheckedCast`.
    pub casts: Vec<tsl_mir::CastTarget>,
    /// Types of `JsonParse`.
    pub json_types: Vec<tsl_mir::JsonType>,
    /// Property names of dynamic object literals (string indices).
    pub key_lists: Vec<Vec<u32>>,
    /// Number of inline cache sites.
    pub n_ics: u32,
}
