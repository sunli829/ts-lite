//! The interface between the interpreter and natively compiled (JIT) code:
//! the state they share ([`VmCtx`]) and the runtime functions native code
//! calls ([`Helper`]).

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
};

use crate::mem::Zeroed;

/// Packs a function index and packed [`SourceLoc`] bits into one `u64`
/// trace/fstack entry.
pub const fn pack_frame(func: u32, loc: u32) -> u64 {
    (func as u64) | ((loc as u64) << 32)
}

/// Unpacks `(func, packed_loc)` from a trace/fstack entry produced by
/// [`pack_frame`].
pub const fn unpack_frame(entry: u64) -> (u32, u32) {
    (entry as u32, (entry >> 32) as u32)
}

/// Shared state passed to native code as its first argument.
#[repr(C)]
#[derive(Debug)]
pub struct VmCtx {
    /// A pending error ([`pending`] codes) set by native code; the caller
    /// returns immediately when it is not zero.
    pub pending: u32,
    /// Non-zero while the collector marks incrementally: generated code
    /// then calls [`Helper::Shade`] for each reference it stores into a
    /// heap object (the write barrier).
    pub gc_marking: u32,
    /// The module's global variables (raw values).
    pub globals: *mut u64,
    /// Native code reports a stack overflow when the stack pointer goes
    /// below this address.
    pub stack_limit: usize,
    /// While an error unwinds, each native frame appends `pack_frame(func,
    /// loc)` here (innermost first), up to `trace_cap` entries.
    pub trace: *mut u64,
    pub trace_len: u32,
    pub trace_cap: u32,
    /// The program's string constants.
    pub strings: *const u64,
    /// The runtime state behind the helper functions (owned by the
    /// interpreter).
    pub env: *mut std::ffi::c_void,
    /// Packed `(func, loc)` entries of active native frames that may call back
    /// into the interpreter (for stack traces of errors raised there).
    pub fstack: *mut u64,
    pub fstack_top: u32,
    pub fstack_cap: u32,
    /// How many runs of the interpreter native code has started and that
    /// are still active (not used by generated code).
    pub reentries: u32,
    pub _pad2: u32,
    /// Checks left in the current slice of fuel (decremented at loop back
    /// edges and function entries when limits are enabled); below zero,
    /// the runtime checks interrupts and limits ([`Helper::Tick`]).
    pub fuel: i64,
    /// Entry points of the compiled functions (`NativeFn` or 0), indexed by
    /// function: generated code calls methods and closures through it.
    pub entries: *const usize,
    /// `vtables[class * vt_stride + slot]`: the function of a method slot
    /// (`u32::MAX` past the end of a class's vtable).
    pub vtables: *const u32,
    /// With `s = itables[class]` + the slot of an interface
    /// ([`crate::mir::Ifaces`]): when `itables[s] == class`,
    /// `itables[itables[s + 1] + method]` is the function implementing an
    /// interface method (otherwise there is none). The fields come after
    /// the methods ([`field_code`]).
    pub itables: *const u32,
    /// GC type id of class 0 (class `i` has id `first_class + i`).
    pub first_class: u32,
    pub n_classes: u32,
    pub vt_stride: u32,
    pub n_ifaces: u32,
    pub _pad3: u32,
    /// GC type id of array type 0 ([`crate::runtime::Heap::array_type_id`]),
    /// for inline array store checks.
    pub array_types: u32,
    /// Per function `[code, signature code]`: the code with the function's
    /// own calling convention and its signature code (0 when not compiled);
    /// a call site calls the code directly when the signature code equals
    /// its own.
    pub direct: *const [usize; 2],
    /// The heap's allocation runs ([`crate::gc::Heap::runs_ptr`]), for inline
    /// allocation.
    pub alloc_runs: *mut crate::gc::Run,
    /// The heap's inline caches ([`crate::runtime::Heap::ics`]).
    pub ics: *mut [u32; 2],
    /// GC type id of dynamic objects.
    pub dyn_ty: u32,
    /// GC type id of boxed `f64`s, followed by the other boxed primitives
    /// ([`crate::runtime::Heap::prim_box_base`]).
    pub prim_box: u32,
    /// The frame pointer of the runtime helper's frame while native code is
    /// suspended in a helper (set by the helper's entry stub; 0 when the
    /// innermost activation is not native code). The native frames are
    /// found by following the frame pointer chain from it.
    pub exit_fp: usize,
    /// The suspended native segments below the innermost one (used by the
    /// runtime only): when the runtime enters native code it pushes the
    /// current `exit_fp` (0 when no native code was innermost), and when
    /// native code enters the interpreter it pushes `exit_fp` and then 0.
    /// The frames of consecutive native segments are found by walking from
    /// `exit_fp` and then from each entry down to the first 0.
    pub segs: *mut usize,
    pub segs_top: u32,
    pub segs_cap: u32,
    /// The heap's shared one-unit strings
    /// ([`crate::runtime::Heap::unit_strings_ptr`]).
    pub unit_strings: *const u64,
    /// GC type id of each closure function (indexed by MIR function index; 0 if
    /// not a closure), used by inline `NewClosure` allocation.
    pub closure_types: *const u32,
}

impl Default for VmCtx {
    fn default() -> Self {
        Self {
            pending: 0,
            gc_marking: 0,
            globals: std::ptr::null_mut(),
            stack_limit: 0,
            trace: std::ptr::null_mut(),
            trace_len: 0,
            trace_cap: 0,
            strings: std::ptr::null(),
            env: std::ptr::null_mut(),
            fstack: std::ptr::null_mut(),
            fstack_top: 0,
            fstack_cap: 0,
            reentries: 0,
            _pad2: 0,
            fuel: 0,
            entries: std::ptr::null(),
            vtables: std::ptr::null(),
            itables: std::ptr::null(),
            first_class: 0,
            n_classes: 0,
            vt_stride: 0,
            n_ifaces: 0,
            _pad3: 0,
            array_types: 0,
            direct: std::ptr::null(),
            alloc_runs: std::ptr::null_mut(),
            ics: std::ptr::null_mut(),
            dyn_ty: 0,
            prim_box: 0,
            exit_fp: 0,
            segs: std::ptr::null_mut(),
            segs_top: 0,
            segs_cap: 0,
            unit_strings: std::ptr::null(),
            closure_types: std::ptr::null(),
        }
    }
}

/// Byte offsets of [`VmCtx`] fields, used by generated code.
/// A field of a class as an itable lists it for native code (see
/// [`VmCtx::itables`]): its offset, and above it its representation, 9 for a
/// reference and otherwise the size. `u32::MAX` for a property the class
/// does not have (size 0).
pub fn field_code(offset: u16, size: u8, is_ref: bool) -> u32 {
    match size {
        0 => u32::MAX,
        _ => field_kind(size, is_ref) << 16 | offset as u32,
    }
}

/// What [`field_code`] is the code of: offset, size and whether it is a
/// reference.
#[inline]
pub fn field_of(code: u32) -> (u16, u8, bool) {
    match code >> 16 {
        9 => (code as u16, 8, true),
        size @ ..9 => (code as u16, size as u8, false),
        _ => (0, 0, false),
    }
}

/// The representation part of [`field_code`].
pub fn field_kind(size: u8, is_ref: bool) -> u32 {
    if is_ref {
        9
    } else {
        size as u32
    }
}

pub mod ctx_offset {
    pub const PENDING: i32 = 0;
    pub const GC_MARKING: i32 = 4;
    pub const GLOBALS: i32 = 8;
    pub const STACK_LIMIT: i32 = 16;
    pub const TRACE: i32 = 24;
    pub const TRACE_LEN: i32 = 32;
    pub const TRACE_CAP: i32 = 36;
    pub const STRINGS: i32 = 40;
    pub const ENV: i32 = 48;
    pub const FSTACK: i32 = 56;
    pub const FSTACK_TOP: i32 = 64;
    pub const FSTACK_CAP: i32 = 68;
    pub const FUEL: i32 = 80;
    pub const ENTRIES: i32 = 88;
    pub const VTABLES: i32 = 96;
    pub const ITABLES: i32 = 104;
    pub const FIRST_CLASS: i32 = 112;
    pub const N_CLASSES: i32 = 116;
    pub const VT_STRIDE: i32 = 120;
    pub const N_IFACES: i32 = 124;
    pub const ARRAY_TYPES: i32 = 132;
    pub const DIRECT: i32 = 136;
    pub const ALLOC_RUNS: i32 = 144;
    pub const ICS: i32 = 152;
    pub const DYN_TY: i32 = 160;
    pub const PRIM_BOX: i32 = 164;
    pub const EXIT_FP: i32 = 168;
    pub const UNIT_STRINGS: i32 = 192;
    pub const CLOSURE_TYPES: i32 = 200;

    use std::mem::offset_of;

    use super::VmCtx;
    const _: () = {
        assert!(offset_of!(VmCtx, pending) == PENDING as usize);
        assert!(offset_of!(VmCtx, gc_marking) == GC_MARKING as usize);
        assert!(offset_of!(VmCtx, globals) == GLOBALS as usize);
        assert!(offset_of!(VmCtx, stack_limit) == STACK_LIMIT as usize);
        assert!(offset_of!(VmCtx, trace) == TRACE as usize);
        assert!(offset_of!(VmCtx, trace_len) == TRACE_LEN as usize);
        assert!(offset_of!(VmCtx, trace_cap) == TRACE_CAP as usize);
        assert!(offset_of!(VmCtx, strings) == STRINGS as usize);
        assert!(offset_of!(VmCtx, env) == ENV as usize);
        assert!(offset_of!(VmCtx, fstack) == FSTACK as usize);
        assert!(offset_of!(VmCtx, fstack_top) == FSTACK_TOP as usize);
        assert!(offset_of!(VmCtx, fstack_cap) == FSTACK_CAP as usize);
        assert!(offset_of!(VmCtx, fuel) == FUEL as usize);
        assert!(offset_of!(VmCtx, entries) == ENTRIES as usize);
        assert!(offset_of!(VmCtx, vtables) == VTABLES as usize);
        assert!(offset_of!(VmCtx, itables) == ITABLES as usize);
        assert!(offset_of!(VmCtx, first_class) == FIRST_CLASS as usize);
        assert!(offset_of!(VmCtx, n_classes) == N_CLASSES as usize);
        assert!(offset_of!(VmCtx, vt_stride) == VT_STRIDE as usize);
        assert!(offset_of!(VmCtx, n_ifaces) == N_IFACES as usize);
        assert!(offset_of!(VmCtx, array_types) == ARRAY_TYPES as usize);
        assert!(offset_of!(VmCtx, direct) == DIRECT as usize);
        assert!(offset_of!(VmCtx, alloc_runs) == ALLOC_RUNS as usize);
        assert!(offset_of!(VmCtx, ics) == ICS as usize);
        assert!(offset_of!(VmCtx, dyn_ty) == DYN_TY as usize);
        assert!(offset_of!(VmCtx, prim_box) == PRIM_BOX as usize);
        assert!(offset_of!(VmCtx, exit_fp) == EXIT_FP as usize);
        assert!(offset_of!(VmCtx, unit_strings) == UNIT_STRINGS as usize);
        assert!(offset_of!(VmCtx, closure_types) == CLOSURE_TYPES as usize);
    };
}

/// Error codes in [`VmCtx::pending`].
pub mod pending {
    pub const NONE: u32 = 0;
    pub const DIV_ZERO: u32 = 1;
    pub const REM_ZERO: u32 = 2;
    pub const STACK_OVERFLOW: u32 = 3;
    pub const UNREACHABLE: u32 = 4;
    /// A runtime helper stored the error in its environment.
    pub const ERROR: u32 = 5;
    /// A TypeScript error object was thrown and not caught by interpreted
    /// code called from native code; the object is in the environment.
    pub const THROWN: u32 = 6;
    /// Execution was stopped; the error is in the environment. Exception
    /// handlers do not catch it.
    pub const INTERRUPTED: u32 = 7;
}

/// A parameter or result type of a runtime helper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Arg {
    /// 64 bits: the context, references, raw values, `i64`.
    Ptr,
    I32,
    F64,
}

macro_rules! helpers {
    ($($(#[$doc:meta])* $name:ident = $sym:literal ($($p:ident),*) -> $r:ident;)*) => {
        /// Runtime functions called by native code. The first parameter of
        /// most is the [`VmCtx`]. Helpers that can fail set
        /// [`VmCtx::pending`].
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Helper {
            $($(#[$doc])* $name,)*
        }

        impl Helper {
            pub const ALL: &'static [Helper] = &[$(Helper::$name),*];

            pub fn symbol(self) -> &'static str {
                match self {
                    $(Helper::$name => $sym,)*
                }
            }

            pub fn params(self) -> &'static [Arg] {
                match self {
                    $(Helper::$name => &[$(Arg::$p),*],)*
                }
            }

            /// Whether the first parameter is the [`VmCtx`]. The others
            /// neither fail nor allocate.
            pub fn takes_ctx(self) -> bool {
                !matches!(
                    self,
                    Helper::StrToF64
                        | Helper::StrCmp
                        | Helper::HashStr
                        | Helper::ParseInt
                        | Helper::Math
                        | Helper::BytesCopy
                        | Helper::BytesRepeat
                )
            }

            pub fn ret(self) -> Option<Arg> {
                match self {
                    $(Helper::$name => helpers!(@ret $r),)*
                }
            }
        }
    };
    (@ret Void) => { None };
    (@ret $t:ident) => { Some(Arg::$t) };
}

helpers! {
    /// `(ctx, parts: *const u64, n) -> string`
    /// `(ctx, operands, count, kinds)` ([`crate::mir::concat_kinds`]).
    Concat = "nshs_concat"(Ptr, Ptr, I32, Ptr) -> Ptr;
    /// `(ctx, prim kind, raw) -> string`
    PrimToStr = "nshs_prim_to_str"(Ptr, I32, Ptr) -> Ptr;
    UnionToStr = "nshs_union_to_str"(Ptr, Ptr) -> Ptr;
    UnionTruthy = "nshs_union_truthy"(Ptr, Ptr) -> I32;
    StrToF64 = "nshs_str_to_f64"(Ptr) -> F64;
    /// Comparison by code units: -1, 0 or 1. Does not take the context.
    StrCmp = "nshs_str_cmp"(Ptr, Ptr) -> I32;
    /// Non-negative 31-bit hash of a string. Does not take the context.
    HashStr = "nshs_hash_str"(Ptr) -> I32;
    /// `parseInt(str, radix)` without allocating. Does not take the context.
    ParseInt = "nshs_parse_int"(Ptr, F64) -> F64;
    /// `Intrinsic::BytesCopy`: `(bytes, source, to, from, count) -> bool`,
    /// false (nothing is done) for a range outside. Does not take the
    /// context.
    BytesCopy = "nshs_bytes_copy"(Ptr, Ptr, I32, I32, I32) -> I32;
    /// `Intrinsic::BytesRepeat`, as `BytesCopy`.
    BytesRepeat = "nshs_bytes_repeat"(Ptr, I32, I32, I32) -> I32;
    /// `Intrinsic::BytesGrow`: `(ctx, bytes, count)`.
    BytesGrow = "nshs_bytes_grow"(Ptr, Ptr, I32) -> Void;
    /// Fused `RegExp.exec` match parts: `(ctx, handle, text, start, sticky, out_span) -> parts | null`.
    RegexExecParts = "nshs_regex_exec_parts"(Ptr, F64, Ptr, F64, I32, Ptr) -> Ptr;
    /// `s.charCodeAt(index)`: `(ctx, s, index) -> unit or NaN`; never
    /// fails, allocates only to flatten (never collects).
    StrCodeUnit = "nshs_str_code_unit"(Ptr, Ptr, F64) -> F64;
    /// The code point at a unit index, as a string, and its length in
    /// units: `(ctx, s, index)`; fail out of range.
    StrCodePointStr = "nshs_str_code_point_str"(Ptr, Ptr, I32) -> Ptr;
    StrCharLen = "nshs_str_char_len"(Ptr, Ptr, I32) -> I32;
    /// `s[index]` as a string: `(ctx, s, index)`; fails out of range or
    /// for a non-integer index.
    StrIndex = "nshs_str_index"(Ptr, Ptr, F64) -> Ptr;
    /// Records the error for an invalid array index (`ToIndex`).
    /// `(ctx, elem size, elem is ref, elem tag, items: *const u64, n,
    /// array type) -> array`
    ArrayNew = "nshs_array_new"(Ptr, I32, I32, I32, Ptr, I32, I32) -> Ptr;
    /// Gives an array a type unless it has one: `(ctx, array, array type)`
    /// (`crate::mir::Inst::ArrayTag`).
    ArrayTag = "nshs_array_tag"(Ptr, Ptr, I32) -> Void;
    /// `Intrinsic::OwnWritten`: `(ctx, object, name)`.
    OwnWritten = "nshs_own_written"(Ptr, Ptr, Ptr) -> Void;
    /// `Intrinsic::AnyOwnAre`: `(ctx, value, names)`.
    OwnAre = "nshs_own_are"(Ptr, Ptr, Ptr) -> I32;
    /// Checks a write to an array through a site of another array type:
    /// `(ctx, array, index, value, site array type)`, giving what to write
    /// (`crate::mir::Inst::ArrayStoreCheck`).
    ArrayStoreCheck = "nshs_array_store_check"(Ptr, Ptr, I32, Ptr, I32) -> Ptr;
    /// Records an out-of-range error: `(ctx, array, index)`.
    ArrayIndexFail = "nshs_array_index_fail"(Ptr, Ptr, Ptr) -> Void;
    /// A write outside `0..length`: appends at `length`, fails otherwise.
    ArraySetSlow = "nshs_array_set_slow"(Ptr, Ptr, Ptr, Ptr) -> Void;
    /// Returns the new length.
    ArrayPush = "nshs_array_push"(Ptr, Ptr, Ptr) -> I32;
    /// Fails with a `TypeError` on an empty array (see `RuntimeError::nullish`).
    ArrayPop = "nshs_array_pop"(Ptr, Ptr) -> Ptr;
    NewObject = "nshs_new_object"(Ptr, I32) -> Ptr;
    /// Records the `TypeError` of using `null` / `undefined` as an object:
    /// `(ctx, value, what, name, index)`; `what` is a `null_use` code in
    /// the low 2 bits and an `crate::bytecode::null_key` above them (a name is a
    /// string index, an index is passed as `f64`).
    NullFail = "nshs_null_fail"(Ptr, Ptr, I32, I32, F64) -> Void;
    /// `(ctx, object, class) -> bool`
    InstanceOf = "nshs_instance_of"(Ptr, Ptr, I32) -> I32;
    /// `(ctx, object, iface, member) -> raw`
    IfaceGet = "nshs_iface_get"(Ptr, Ptr, I32, I32) -> Ptr;
    IfaceSet = "nshs_iface_set"(Ptr, Ptr, I32, I32, Ptr) -> Void;
    /// `(ctx, is_ref) -> box`
    BoxNew = "nshs_box_new"(Ptr, I32) -> Ptr;
    /// A standard library function: `(ctx, op, args: *const u64, n) ->
    /// raw`; may fail.
    Intrinsic = "nshs_intrinsic"(Ptr, I32, Ptr, I32) -> Ptr;
    /// `Math` functions not compiled inline: `(op, a, b) -> result` (no
    /// context, like `StrCmp`).
    Math = "nshs_math"(I32, F64, F64) -> F64;
    /// The write barrier: `(ctx, reference just stored)`.
    Shade = "nshs_shade"(Ptr, Ptr) -> Void;
    /// `(ctx, prim kind, raw) -> boxed primitive`
    BoxPrim = "nshs_box_prim"(Ptr, I32, Ptr) -> Ptr;
    /// `(ctx, prim tag, raw) -> string`: `typeof` of a primitive.
    TypeOfPrim = "nshs_typeof_prim"(Ptr, I32, Ptr) -> Ptr;
    /// `(ctx, value, test, class) -> bool`; see [`type_test`].
    TypeTest = "nshs_type_test"(Ptr, Ptr, I32, I32) -> I32;
    TypeOf = "nshs_type_of"(Ptr, Ptr) -> Ptr;
    /// `(ctx, a, b) -> bool`
    ValueEq = "nshs_value_eq"(Ptr, Ptr, Ptr) -> I32;
    /// `(ctx, host, args: *const u64, n) -> raw`
    CallHost = "nshs_call_host"(Ptr, I32, Ptr, I32) -> Ptr;
    /// Calls a function that may be interpreted: `(ctx, func, args, n)`.
    Call = "nshs_call"(Ptr, I32, Ptr, I32) -> Ptr;
    /// `(ctx, vtable slot, args, n)`; `args[0]` is the receiver.
    CallVirtual = "nshs_call_virtual"(Ptr, I32, Ptr, I32) -> Ptr;
    /// `(ctx, iface, method, args, n)`; `args[0]` is the receiver.
    CallIface = "nshs_call_iface"(Ptr, I32, I32, Ptr, I32) -> Ptr;
    /// `(ctx, args, n)`; `args[0]` is the closure.
    CallClosure = "nshs_call_closure"(Ptr, Ptr, I32) -> Ptr;
    /// `(ctx, func, captures, n) -> closure`
    NewClosure = "nshs_new_closure"(Ptr, I32, Ptr, I32) -> Ptr;
    /// Turns the pending error into an error object for a handler (and
    /// clears it): `(ctx, packed_loc) -> error object`.
    Catch = "nshs_catch"(Ptr, I32) -> Ptr;
    /// Throws an error object: `(ctx, object)`; sets the pending error.
    Throw = "nshs_throw"(Ptr, Ptr) -> Void;
    /// The fuel slice ran out: checks interrupts and limits and refills it;
    /// may set the pending error.
    Tick = "nshs_tick"(Ptr) -> Void;
    /// `(ctx, any value, cast index) -> raw`; fails with a `TypeError`.
    CheckedCast = "nshs_checked_cast"(Ptr, Ptr, I32) -> Ptr;
    /// `(ctx, any value, name string index, cache) -> any`; fails on
    /// `null`.
    DynGet = "nshs_dyn_get"(Ptr, Ptr, I32, I32) -> Ptr;
    /// `(ctx, elem size, elem is ref, elem tag, key list, values, n) ->
    /// dictionary`
    DictNew = "nshs_dict_new"(Ptr, I32, I32, I32, I32, I32, Ptr, I32) -> Ptr;
    /// `(ctx, dict, key) -> union value`
    DictGet = "nshs_dict_get"(Ptr, Ptr, Ptr) -> Ptr;
    /// `(ctx, dict, key, raw value)`
    DictSet = "nshs_dict_set"(Ptr, Ptr, Ptr, Ptr) -> Void;
    /// `(ctx, dict, key) -> bool`
    DictDelete = "nshs_dict_delete"(Ptr, Ptr, Ptr) -> I32;
    /// `(ctx, dict, key) -> bool`
    DictHas = "nshs_dict_has"(Ptr, Ptr, Ptr) -> I32;
    /// `(ctx, dict) -> string[]`
    DictKeys = "nshs_dict_keys"(Ptr, Ptr) -> Ptr;
    /// `(ctx, name string index or u32::MAX, args, n) -> any`; `args[0]` is
    /// the callee (or the object of a method call).
    DynCall = "nshs_dyn_call"(Ptr, I32, Ptr, I32) -> Ptr;
    /// `(ctx, object, index) -> any`
    DynIndex = "nshs_dyn_index"(Ptr, Ptr, Ptr) -> Ptr;
}

/// Codes of [`Helper::TypeTest`] (the class, type or primitive kind is passed
/// separately).
pub mod type_test {
    pub const PRIM: u32 = 1;
    pub const STR: u32 = 2;
    pub const ARRAY: u32 = 3;
    pub const FUNCTION: u32 = 4;
    pub const CLASS: u32 = 5;
    pub const OBJECT: u32 = 6;
    pub const IFACE: u32 = 7;
    pub const NUMBER: u32 = 8;
    pub const REF_ARRAY: u32 = 9;
    pub const FN_TYPE: u32 = 10;
    pub const TYPE_OF: u32 = 11;
    pub const PRIM_ARRAY: u32 = 12;
    pub const DICT: u32 = 13;
    /// (The array type and the element tag, in the low byte.)
    pub const DICT_OF: u32 = 14;
}

/// Addresses of the runtime helpers, indexed by [`Helper`].
#[derive(Debug, Clone)]
pub struct HelperTable(pub Vec<*const u8>);

// SAFETY: the addresses of functions, which are there for any thread.
unsafe impl Send for HelperTable {}

impl HelperTable {
    pub fn get(&self, h: Helper) -> *const u8 {
        self.0[h as usize]
    }
}

/// Entry point of a natively compiled function: takes the context and
/// the raw arguments, returns the raw result (0 for `void`).
pub type NativeFn = unsafe extern "C" fn(*mut VmCtx, *const u64) -> u64;

/// A newly compiled function.
#[derive(Debug, Clone)]
pub struct Compiled {
    pub func: u32,
    pub entry: NativeFn,
    /// Size of the code at `entry` in bytes.
    pub entry_len: usize,
    /// The code with the function's own calling convention.
    pub direct: *const u8,
    /// The signature code of `direct` (0: not callable directly).
    pub sig: u32,
    /// Size of the code at `direct` in bytes.
    pub code_len: usize,
    /// Where the function's live references are at each call it makes.
    pub stack_maps: Vec<StackMap>,
    /// Sorted `(code_offset, packed_source_loc)` entries for stack traces.
    pub src_locs: Vec<(u32, u32)>,
}

/// The live references of a frame at one call: when the return address is
/// `ret` bytes into the function, they are at `sp + offset` for each of
/// `offsets`, where `sp` is the frame pointer minus `span`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackMap {
    pub ret: u32,
    pub span: u32,
    pub offsets: Vec<u32>,
}

/// Generates native code on demand: at once, or while the program goes on.
pub trait Compiler {
    /// Whether `func` was compiled ahead of time: [`Compiler::compile`] only
    /// puts it in place.
    fn is_ready(&mut self, func: u32) -> bool;

    /// Whether that is so and `func` has loops: one call may be long.
    fn is_ready_loop(&mut self, func: u32) -> bool;

    /// Has `func` compiled (and the functions it calls directly that are not
    /// compiled yet).
    fn compile(&mut self, func: u32);

    /// Has the rest of `func` compiled from the start of its MIR block
    /// `block`, a function of the variables `live` ([`crate::mir::osr`]).
    fn compile_from(&mut self, func: u32, block: u32, live: &[u32]);

    /// Forgets the requests it has not begun with because the program was
    /// starting, and gives them: functions, or a function's rest from a
    /// block. No more are held back after it.
    fn forget_held(&mut self) -> Vec<(u32, Option<u32>)>;

    /// The answers there are since the last call: one for each request.
    fn finished(&mut self) -> Vec<Finished>;
}

/// The answer to a request to a [`Compiler`]: to compile `func`, or the rest
/// of it from `block`.
#[derive(Debug)]
pub struct Finished {
    pub func: u32,
    pub block: Option<u32>,
    /// The new code; none when it stays interpreted.
    pub codes: Vec<Compiled>,
}

/// A piece of compiled code: a function, or the rest of one from a loop on.
struct Code {
    func: u32,
    /// Its address.
    start: usize,
    /// Its stack maps, sorted by return offset.
    stack_maps: Vec<StackMap>,
    /// Source location table `(code_offset, packed_loc)`.
    src_locs: Vec<(u32, u32)>,
}

/// In place of the index of a function's code: its trampoline
/// ([`Compiled::entry`]).
const TRAMPOLINE: u32 = u32::MAX;

/// A native frame ([`NativeCode::walk_frames`]).
#[derive(Debug, Clone, Copy)]
pub struct NativeFrame {
    pub func: u32,
    /// The compiled code.
    code: u32,
    /// The return address of the call it is suspended in.
    pc: usize,
    fp: usize,
}

/// Natively compiled functions of a program, compiled ahead of time or on
/// first use.
pub struct NativeCode {
    entries: Zeroed<Cell<Option<NativeFn>>>,
    direct: Zeroed<Cell<[usize; 2]>>,
    codes: RefCell<Vec<Code>>,
    /// Address ranges of `codes`: `(start, end, index)`, sorted by address;
    /// those of the functions' entries with [`TRAMPOLINE`] as the index.
    ranges: RefCell<Vec<(usize, usize, u32)>>,
    /// The code entered at loops, by function and MIR block (`None`: it
    /// is not compiled yet, or could not be).
    loops: RefCell<HashMap<(u32, u32), Option<NativeFn>>>,
    /// How often interpreted code has gone round loops of each function.
    rounds: Zeroed<Cell<u32>>,
    /// The rounds after which its loops are entered in native code.
    hot: u32,
    /// Whether the function is or was to be compiled.
    tried: Zeroed<Cell<bool>>,
    /// Requests to the compiler without an answer.
    waiting: Cell<u32>,
    /// How often something was called that waits for one
    /// ([`NativeCode::ask`]).
    asked: Cell<u32>,
    /// Calls from interpreted code or the host so far, and how many such
    /// calls a function waits before it is compiled (tiered compilation;
    /// 0: on the first call).
    calls: Zeroed<Cell<u32>>,
    tier: Cell<u32>,
    /// After how many calls what is compiled already is used
    /// ([`Compiler::is_ready`]; `u32::MAX`: there is nothing).
    ready_calls: Cell<u32>,
    /// Whether it is used at the first call of a function that has loops
    /// ([`Compiler::is_ready_loop`]): what the interpreter is in the middle of
    /// could only go on in code that has to be compiled.
    ready_loops: Cell<bool>,
    /// Also owns the executable memory.
    compiler: RefCell<Box<dyn Compiler>>,
}

/// How many calls of what waits for its code there are for each time the
/// compiler is asked whether it is done ([`NativeCode::ask`]).
const ASK_EVERY: u32 = 16;

impl NativeCode {
    /// Native code for `n` functions with the `ready` ones already
    /// compiled. When `lazy`, the others are compiled on first use.
    /// `tier`: calls of a function from interpreted code or the host before
    /// it is compiled (see [`NativeCode::entry_tiered`]). `hot`: the
    /// rounds of a function's loops before the interpreter goes on in native
    /// code ([`NativeCode::entry_at`]).
    pub fn new(
        n: usize,
        compiler: Box<dyn Compiler>,
        ready: Vec<Compiled>,
        lazy: bool,
        tier: u32,
        hot: u32,
        ready_calls: Option<u32>,
    ) -> Self {
        let code = Self {
            entries: Zeroed::new(n),
            direct: Zeroed::new(n),
            codes: RefCell::new(Vec::new()),
            ranges: RefCell::new(Vec::new()),
            loops: RefCell::new(HashMap::new()),
            rounds: Zeroed::new(n),
            hot,
            tried: Zeroed::new(n),
            waiting: Cell::new(0),
            asked: Cell::new(0),
            calls: Zeroed::new(n),
            tier: Cell::new(tier),
            ready_calls: Cell::new(ready_calls.unwrap_or(u32::MAX)),
            ready_loops: Cell::new(false),
            compiler: RefCell::new(compiler),
        };
        if !lazy {
            code.tried.iter().for_each(|t| t.set(true));
        }
        code.install(ready);
        code
    }

    fn install(&self, ready: Vec<Compiled>) {
        for c in ready {
            let i = c.func as usize;
            self.direct[i].set([c.direct as usize, c.sig as usize]);
            self.entries[i].set(Some(c.entry));
            self.tried[i].set(true);
            self.record(c);
        }
    }

    /// Puts to use what the compiler has finished (else done when something
    /// is called that waits for it).
    pub fn take_finished(&self) {
        // (Not from within the compiler.)
        let Ok(mut compiler) = self.compiler.try_borrow_mut() else {
            return;
        };
        for Finished { func, block, codes } in compiler.finished() {
            self.waiting.set(self.waiting.get() - 1);
            let Some(block) = block else {
                self.install(codes);
                continue;
            };
            for code in codes {
                let entry = Some(code.entry);
                self.loops.borrow_mut().insert((func, block), entry);
                self.record(code);
            }
        }
    }

    /// [`NativeCode::take_finished`] for a call of what waits for its code:
    /// not each time, as a program that starts makes thousands of them.
    fn ask(&self) {
        let now = self.asks_next();
        self.asked.set(self.asked.get().wrapping_add(1));
        if now {
            self.take_finished();
        }
    }

    /// Asks the compiler for something, and takes what is there.
    fn request(&self, ask: impl FnOnce(&mut dyn Compiler)) {
        if let Ok(mut compiler) = self.compiler.try_borrow_mut() {
            self.waiting.set(self.waiting.get() + 1);
            ask(&mut **compiler);
        }
        self.take_finished();
    }

    /// Records where the code of `c` is and what its frames hold.
    fn record(&self, c: Compiled) {
        let start = c.direct as usize;
        let mut codes = self.codes.borrow_mut();
        let mut ranges = self.ranges.borrow_mut();
        let entry = c.entry as usize;
        for (start, len, code) in [
            (start, c.code_len, codes.len() as u32),
            (entry, c.entry_len, TRAMPOLINE),
        ] {
            let at = ranges.partition_point(|r| r.0 < start);
            ranges.insert(at, (start, start + len, code));
        }
        let mut stack_maps = c.stack_maps;
        stack_maps.sort_by_key(|m| m.ret);
        codes.push(Code {
            func: c.func,
            start,
            stack_maps,
            src_locs: c.src_locs,
        });
    }

    /// How many rounds of loops to interpret between two calls of
    /// [`NativeCode::entry_at`].
    pub fn slice(&self) -> u32 {
        (self.hot / 8).max(1)
    }

    /// The code of the rest of `func` from MIR block `block` on, a function
    /// of the variables `live()`, once interpreted code has gone round its
    /// loops often enough (`rounds` times more now). `None`: go on
    /// interpreting.
    pub fn entry_at(
        &self,
        func: u32,
        rounds: u32,
        block: u32,
        live: impl FnOnce() -> Vec<u32>,
    ) -> Option<NativeFn> {
        let i = func as usize;
        let sum = self.rounds[i].get().saturating_add(rounds);
        self.rounds[i].set(sum);
        if sum < self.hot {
            return None;
        }
        let known = || self.loops.borrow().get(&(func, block)).copied();
        match known() {
            Some(None) if self.waiting.get() > 0 => self.ask(),
            Some(entry) => return entry,
            None => {
                // (The next call compiles all of it.)
                self.calls[i].set(u32::MAX);
                self.loops.borrow_mut().insert((func, block), None);
                self.request(|c| c.compile_from(func, block, &live()));
            }
        }
        known().flatten()
    }

    /// The direct code addresses and signature codes (for
    /// [`VmCtx::direct`]).
    pub fn direct_ptr(&self) -> *const [usize; 2] {
        self.direct.as_ptr() as *const [usize; 2]
    }

    /// The entry point of `func`, which is compiled if it is not yet. `None`
    /// when the function is interpreted (for now, if it is compiled while
    /// the program goes on).
    pub fn entry(&self, func: u32) -> Option<NativeFn> {
        let i = func as usize;
        if let Some(e) = self.entries.get(i)?.get() {
            return Some(e);
        }
        if !self.tried[i].replace(true) {
            self.request(|c| c.compile(func));
        } else if self.waiting.get() > 0 {
            self.ask();
        }
        self.entries[i].get()
    }

    /// Counts the calls that [`NativeCode::entry_tiered`] waits for anew,
    /// up to `tier`, or `ready_calls` for what is compiled already (none, if
    /// it has loops). Those not begun with yet ([`Compiler::forget_held`]) are
    /// not compiled before either.
    pub fn count_anew(&self, tier: u32, ready_calls: u32) {
        self.tier.set(tier);
        if self.ready_calls.get() != u32::MAX {
            self.ready_calls.set(ready_calls);
            self.ready_loops.set(true);
        }
        let held = (self.compiler.try_borrow_mut()).map_or(Vec::new(), |mut c| c.forget_held());
        for (func, block) in held {
            let i = func as usize;
            self.waiting.set(self.waiting.get() - 1);
            match block {
                Some(block) => {
                    self.loops.borrow_mut().remove(&(func, block));
                    self.rounds[i].set(0);
                }
                None => self.tried[i].set(false),
            }
            self.calls[i].set(0);
        }
        // (`u32::MAX`: to be compiled at the next call. What is 0 stays
        // memory that was never touched.)
        for calls in self.calls.iter() {
            if !matches!(calls.get(), 0 | u32::MAX) {
                calls.set(0);
            }
        }
    }

    /// The entry of `func` for a call from interpreted code or the host
    /// (tiered compilation), and from native code to what is not compiled: a
    /// function is compiled only once it has been called this way `tier`
    /// times; until then it is interpreted.
    pub fn entry_tiered(&self, func: u32) -> Option<NativeFn> {
        let i = func as usize;
        if let Some(e) = self.entries.get(i)?.get() {
            return Some(e);
        }
        let before = self.calls[i].get();
        self.calls[i].set(before.saturating_add(1));
        let is = |ready: fn(&mut dyn Compiler, u32) -> bool| {
            let compiler = self.compiler.try_borrow_mut();
            compiler.is_ok_and(|mut c| ready(&mut **c, func))
        };
        let compiled = before >= self.tier.get()
            || before == self.ready_calls.get() && is(|c, func| c.is_ready(func))
            || before == 0 && self.ready_loops.get() && is(|c, func| c.is_ready_loop(func));
        compiled.then(|| self.entry(func)).flatten()
    }

    /// Whether [`NativeCode::entry_tiered`] has nothing to do for a call of
    /// `func` but to count it ([`NativeCode::count_call`]).
    #[inline]
    pub fn interprets(&self, func: u32) -> bool {
        let i = func as usize;
        self.entries[i].get().is_none()
            && match self.calls[i].get() {
                0 if self.ready_loops.get() => false,
                calls if calls == self.ready_calls.get() => false,
                calls if calls < self.tier.get() => true,
                _ => self.tried[i].get() && !self.asks_next(),
            }
    }

    /// Whether the next call of what waits for its code asks for it.
    #[inline]
    fn asks_next(&self) -> bool {
        self.waiting.get() > 0 && self.asked.get() % ASK_EVERY == ASK_EVERY - 1
    }

    /// Counts a call of `func`, which the interpreter runs.
    #[inline]
    pub fn count_call(&self, func: u32) {
        let calls = &self.calls[func as usize];
        if calls.get() < self.tier.get() {
            calls.set(calls.get() + 1);
        } else {
            self.asked.set(self.asked.get().wrapping_add(1));
        }
    }

    /// The entry points as an array of `NativeFn` or 0, indexed by function
    /// (for [`VmCtx::entries`]; filled in as functions are compiled).
    pub fn entries_ptr(&self) -> *const usize {
        // `Cell<Option<NativeFn>>` has the layout of a nullable pointer.
        const _: () = assert!(size_of::<std::cell::Cell<Option<NativeFn>>>() == 8);
        self.entries.as_ptr() as *const usize
    }

    /// The compiled code that contains address `pc`.
    fn code_at(&self, pc: usize) -> Option<u32> {
        let ranges = self.ranges.borrow();
        let i = ranges.partition_point(|r| r.0 <= pc).checked_sub(1)?;
        let (start, end, code) = ranges[i];
        (start..end).contains(&pc).then_some(code)
    }

    /// The native frames from frame pointer `fp` outward (innermost first),
    /// up to the first frame that is not of compiled code (the runtime's,
    /// which entered native code). Not those of trampolines, which hold
    /// nothing: native code calls a function through its own when it is
    /// called as another type than it has (its result is not used, say).
    ///
    /// # Safety
    ///
    /// `fp` must be 0 or the frame pointer of a live frame called by
    /// compiled code ([`VmCtx::exit_fp`]); compiled code keeps frame
    /// pointers.
    pub unsafe fn walk_frames(&self, mut fp: usize, mut f: impl FnMut(NativeFrame)) {
        while fp != 0 {
            // SAFETY: guaranteed by the caller: each frame holds the
            // caller's frame pointer and the return address.
            let (next, pc) = unsafe { (*(fp as *const usize), *((fp + 8) as *const usize)) };
            let Some(code) = self.code_at(pc) else { break };
            if code != TRAMPOLINE {
                let func = self.codes.borrow()[code as usize].func;
                f(NativeFrame {
                    func,
                    code,
                    pc,
                    fp: next,
                });
            }
            fp = next;
        }
    }

    /// Packed source location (`(file << 20) | line`, or `0` if none) where
    /// `frame` is suspended.
    pub fn loc_at(&self, frame: &NativeFrame) -> u32 {
        let codes = self.codes.borrow();
        let code = &codes[frame.code as usize];
        let Some(rel) = frame.pc.checked_sub(code.start + 1) else {
            return 0;
        };
        let Ok(off) = u32::try_from(rel) else {
            return 0;
        };
        let table = &code.src_locs;
        match table.partition_point(|&(s, _)| s <= off).checked_sub(1) {
            Some(i) => table[i].1,
            None => 0,
        }
    }

    /// Calls `mark` with each live reference of `frame`.
    ///
    /// # Safety
    ///
    /// The frame must be live and suspended at that call (as found by
    /// [`NativeCode::walk_frames`]).
    pub unsafe fn frame_roots(&self, frame: &NativeFrame, mut mark: impl FnMut(u64)) {
        let codes = self.codes.borrow();
        let code = &codes[frame.code as usize];
        let Ok(ret) = u32::try_from(frame.pc - code.start) else {
            return;
        };
        let maps = &code.stack_maps;
        let Ok(i) = maps.binary_search_by_key(&ret, |m| m.ret) else {
            return;
        };
        let sp = frame.fp - maps[i].span as usize;
        for off in &maps[i].offsets {
            // SAFETY: guaranteed by the caller; the stack map lists slots
            // of the frame holding references.
            mark(unsafe { *((sp + *off as usize) as *const u64) });
        }
    }

    /// Whether `func` is compiled (without compiling it).
    pub fn is_compiled(&self, func: u32) -> bool {
        self.entries
            .get(func as usize)
            .is_some_and(|e| e.get().is_some())
    }

    /// Number of natively compiled functions.
    pub fn compiled(&self) -> usize {
        self.entries.iter().filter(|e| e.get().is_some()).count()
    }
}

impl std::fmt::Debug for NativeCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "NativeCode({} functions)", self.compiled())
    }
}

/// The runtime error for a pending code.
pub fn pending_error(code: u32) -> crate::runtime::RuntimeError {
    use crate::runtime::{ErrorKind, RuntimeError};
    match code {
        pending::DIV_ZERO => RuntimeError::range("integer division by zero"),
        pending::REM_ZERO => RuntimeError::range("integer remainder by zero"),
        pending::STACK_OVERFLOW => RuntimeError::range("maximum call stack size exceeded"),
        _ => RuntimeError::new(ErrorKind::InternalError, "reached unreachable code"),
    }
}
