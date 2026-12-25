//! Runtime support shared by the execution engines: strings, number
//! formatting and conversions, runtime errors.
//!
//! In this first version strings live in a VM-owned arena ([`Heap`]) and
//! are freed when the VM is dropped; the garbage-collected heap (design doc
//! section 4) replaces it in a later stage.

mod array;
pub mod bytes;
pub mod native;
pub mod num;

use std::fmt;

mod dict;
mod dynobj;
pub use array::{
    array_get, array_get_u32_unchecked, array_get_u64_unchecked, array_get_u8_unchecked,
    array_get_unchecked, array_len, array_pop, array_prim, array_set, array_set_u32_unchecked,
    array_set_u64_unchecked, array_set_u8_unchecked, layout_of, set_array_type, ElemLayout,
    ARRAY_TY, MAX_ARRAY_LENGTH, PRIM_REF,
};
pub use dict::{dict_delete, dict_entries, dict_get, dict_value_prim};
pub use dynobj::{dyn_shape, dyn_slots, DynProp, Shapes, GETTER_KEY, HIDDEN_KEY, SETTER_KEY};

/// A raw 64-bit register value. Its meaning depends on the static type.
pub type Raw = u64;

/// `undefined` as a reference: 0, so zeroed memory (fields, array slots,
/// missing values) reads as `undefined`, as in JavaScript.
pub const UNDEFINED: Raw = 0;

/// `null` as a reference: a small constant that is never an object
/// address (below [`tsl_gc::MIN_ADDRESS`]).
pub const NULL: Raw = 8;

/// `undefined` in a `number` slot (an element read out of bounds, a missing
/// dictionary entry, ...): a signaling NaN. Arithmetic never makes it (a
/// signaling NaN operand gives a quiet NaN), so it stays distinct from the
/// NaN that `undefined + 1` gives; formatting, boxing, `typeof` and the
/// nullish tests recognize it.
pub const UNDEFINED_F64: u64 = 0x7FF0_0000_0000_0001;

/// `null` in a `number` slot (see [`UNDEFINED_F64`]).
pub const NULL_F64: u64 = 0x7FF0_0000_0000_0002;

/// The zeroed stand-in object of `tsl_mir::ConvOp::NullSafeAddr` (1024
/// bytes, `tsl_mir::NULL_SAFE_BYTES`).
pub static NULL_SAFE_OBJECT: [u64; 128] = [0; 128];

/// `tsl_mir::ConvOp::NullSafeAddr`: `v`, or the address of
/// [`NULL_SAFE_OBJECT`] for `undefined` / `null`.
#[inline]
pub fn null_safe_addr(v: Raw) -> Raw {
    if is_nullish(v) {
        NULL_SAFE_OBJECT.as_ptr() as Raw
    } else {
        v
    }
}

/// `undefined` and `null` in a `boolean` slot (0 and 1 are `false` and
/// `true`): even, so that a boolean is truthy exactly when its low bit is
/// set.
pub const UNDEFINED_BOOL: u64 = 2;
pub const NULL_BOOL: u64 = 4;

/// The primitive tags (`tsl_mir::PrimKind::tag`) whose slots hold
/// `undefined` and `null` too.
pub const PRIM_F64: u8 = 0;
pub const PRIM_BOOL: u8 = 5;

/// `undefined` (or `null`) in the representation of a slot of primitive
/// tag `prim` ([`ElemLayout::prim`]; [`PRIM_REF`] for references); `None`
/// for the integer types (ts-lite extensions), which cannot hold it.
pub fn missing_value(prim: u8, null: bool) -> Option<Raw> {
    match (prim, null) {
        (PRIM_REF, false) => Some(UNDEFINED),
        (PRIM_REF, true) => Some(NULL),
        (PRIM_F64, false) => Some(UNDEFINED_F64),
        (PRIM_F64, true) => Some(NULL_F64),
        (PRIM_BOOL, false) => Some(UNDEFINED_BOOL),
        (PRIM_BOOL, true) => Some(NULL_BOOL),
        _ => None,
    }
}

/// The value an element read out of bounds gives for an element of
/// primitive tag `prim`: `undefined` in the slot's representation; `None`
/// for the integer types, whose reads fail.
pub fn missing_elem(prim: u8) -> Option<Raw> {
    missing_value(prim, false)
}

/// [`UNDEFINED`] or [`NULL`] when `raw`, a primitive of tag `prim`, is
/// that value in the primitive's representation.
#[inline]
pub fn prim_missing(prim: u8, raw: Raw) -> Option<Raw> {
    match (prim, raw) {
        (PRIM_F64, UNDEFINED_F64) | (PRIM_BOOL, UNDEFINED_BOOL) => Some(UNDEFINED),
        (PRIM_F64, NULL_F64) | (PRIM_BOOL, NULL_BOOL) => Some(NULL),
        _ => None,
    }
}

/// The primitive of tag `prim` a union value holds: the boxed value, or
/// `undefined` / `null` in the primitive's representation (0 for the
/// integer types).
///
/// # Safety
///
/// `raw` must be nullish or a live box of a primitive of tag `prim`.
#[inline]
pub unsafe fn unbox_prim(prim: u8, raw: Raw) -> Raw {
    if is_nullish(raw) {
        return missing_of(prim, raw);
    }
    // SAFETY: guaranteed by the caller.
    unsafe { *((raw as *const u8).add(8) as *const Raw) }
}

/// The missing value of tag `prim` for `undefined` / `null` value `raw`
/// (0 for the integer types).
#[cold]
#[inline(never)]
fn missing_of(prim: u8, raw: Raw) -> Raw {
    missing_value(prim, raw == NULL).unwrap_or(0)
}

/// `String(b)` of a boolean slot.
pub fn bool_text(raw: Raw) -> &'static str {
    match raw as u8 {
        0 => "false",
        2 => "undefined",
        4 => "null",
        _ => "true",
    }
}

/// Byte size of a reference stored in a class field or reference array slot.
pub const REF_SIZE: u8 = 8;

/// Reads a reference field at byte offset `off` inside a class instance `obj`.
///
/// # Safety
///
/// `obj` must be a live class instance with a reference field at `off`.
#[inline(always)]
pub unsafe fn read_ref_field(obj: Raw, off: u16) -> Raw {
    // SAFETY: guaranteed by the caller.
    unsafe { *((obj as *const u8).add(off as usize) as *const u64) }
}

/// Writes a reference `v` to byte offset `off` inside a class instance `obj`.
///
/// # Safety
///
/// `obj` must be a live class instance with a reference field at `off`.
#[inline(always)]
pub unsafe fn write_ref_field(obj: Raw, off: u16, v: Raw) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        *((obj as *mut u8).add(off as usize) as *mut u64) = v;
    }
}

/// Whether a reference is `null` or `undefined`.
#[inline]
pub fn is_nullish(v: Raw) -> bool {
    v <= NULL
}

/// What a `null` / `undefined` value was used for (`tsl_mir::NullOp`), in
/// [`RuntimeError::null_use`].
///
/// Checks encode the use in the low 2 bits of a byte and the kind of key
/// naming the property above them (`KEY_*`).
pub mod null_use {
    pub const USE: u8 = 0;
    pub const READ: u8 = 1;
    pub const WRITE: u8 = 2;
    pub const CALL: u8 = 3;
    pub const KEY_NONE: u8 = 0;
    /// A string index of the program.
    pub const KEY_NAME: u8 = 1;
    /// An element index in an `i32` (the interpreter's register).
    pub const KEY_INDEX_I32: u8 = 2;
    /// An element index in an `f64`.
    pub const KEY_INDEX_F64: u8 = 3;
}

/// Kinds of runtime errors, named after the TypeScript errors they become.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    RangeError,
    TypeError,
    /// Invalid JSON text or regular expression pattern.
    SyntaxError,
    /// An error returned by a Rust host function.
    HostError,
    /// The VM reached a state the compiler guarantees impossible.
    InternalError,
    /// Any other error thrown by TypeScript code.
    Error,
    /// Execution was stopped (interrupt, fuel or heap limit, design doc
    /// 6.7). TypeScript code cannot catch it.
    Interrupted,
    /// The program asked to end with this exit code (`process.exit`).
    /// TypeScript code cannot catch it.
    Exit(i32),
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ErrorKind::RangeError => "RangeError",
            ErrorKind::TypeError => "TypeError",
            ErrorKind::SyntaxError => "SyntaxError",
            ErrorKind::HostError => "HostError",
            ErrorKind::InternalError => "InternalError",
            ErrorKind::Error => "Error",
            ErrorKind::Interrupted => "Interrupted",
            ErrorKind::Exit(_) => "Exit",
        })
    }
}

/// An uncaught error while running TypeScript code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeError {
    pub kind: ErrorKind,
    /// The name of the TypeScript error (`RangeError`, a user class
    /// name, ...).
    pub name: String,
    pub message: String,
    /// Function names, innermost first.
    pub stack: Vec<String>,
}

impl RuntimeError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            name: kind.to_string(),
            message: message.into(),
            stack: Vec::new(),
        }
    }

    pub fn range(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::RangeError, message)
    }

    pub fn syntax(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::SyntaxError, message)
    }

    /// `x!` (or `a.pop()!` on an empty array) where `x` is `null` or
    /// `undefined`.
    pub fn nullish() -> Self {
        Self::new(
            ErrorKind::TypeError,
            "a null or undefined value was used where a non-null value is required",
        )
    }

    /// Using `value` (`null` or `undefined`) as an object, with
    /// JavaScript's message: `op` is a [`null_use`] code, `key` the
    /// property read or written, if known.
    pub fn null_use(value: Raw, op: u8, key: Option<&str>) -> Self {
        let what = if value == NULL { "null" } else { "undefined" };
        let message = match (op, key) {
            (null_use::READ, Some(k)) => {
                format!("Cannot read properties of {what} (reading '{k}')")
            }
            (null_use::WRITE, Some(k)) => {
                format!("Cannot set properties of {what} (setting '{k}')")
            }
            (null_use::WRITE, None) => format!("Cannot set properties of {what}"),
            (null_use::CALL, k) => format!("{} is not a function", k.unwrap_or(what)),
            _ => format!("Cannot read properties of {what}"),
        };
        Self::new(ErrorKind::TypeError, message)
    }

    pub fn host(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::HostError, message)
    }

    /// Stops execution (cannot be caught by TypeScript code).
    pub fn interrupted(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Interrupted, message)
    }

    pub fn is_interrupt(&self) -> bool {
        self.kind == ErrorKind::Interrupted
    }

    /// Ends the program with exit code `code` (cannot be caught by
    /// TypeScript code).
    pub fn exit(code: i32) -> Self {
        Self::new(ErrorKind::Exit(code), format!("process.exit({code})"))
    }

    /// Whether TypeScript `catch` / `finally` blocks let it pass: an
    /// interrupt or an exit.
    pub fn is_uncatchable(&self) -> bool {
        matches!(self.kind, ErrorKind::Interrupted | ErrorKind::Exit(_))
    }
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.name, self.message)?;
        for frame in &self.stack {
            write!(f, "\n    at {frame}")?;
        }
        Ok(())
    }
}

impl std::error::Error for RuntimeError {}

mod regex;
mod strfns;
pub mod string;
pub use strfns::{parse_int_raw, Console};
pub use string::{str_cmp, str_eq, str_len, str_ref, with_units, StrBuilder, Units};
pub use tsl_gc::{
    Config as GcConfig, Marker, ObjHeader, Stats as GcStats, TypeId as GcTypeId, TypeUsage,
};
pub use tsl_hir::Intrinsic;

/// The runtime heap: a garbage-collected heap plus the object types the
/// runtime defines.
///
/// Strings are described in [`string`].
pub struct Heap {
    gc: tsl_gc::Heap,
    /// One-byte sequential strings.
    str_one_ty: tsl_gc::TypeId,
    array_ty: tsl_gc::TypeId,
    /// Compiled regular expressions (C6b).
    regexes: regex::Regexes,
    leaf_buffer_ty: tsl_gc::TypeId,
    ref_buffer_ty: tsl_gc::TypeId,
    leaf_box_ty: tsl_gc::TypeId,
    ref_box_ty: tsl_gc::TypeId,
    /// Boxed primitives in unions, indexed by `PrimKind` order (f64, f32,
    /// i32, i64, u8, boolean).
    prim_tys: [tsl_gc::TypeId; 6],
    /// Host objects: a header followed by a `*mut dyn Any` owning a Rust
    /// value, dropped when the object is collected.
    host_ty: tsl_gc::TypeId,
    /// Dynamic objects (see `dynobj`).
    dyn_ty: tsl_gc::TypeId,
    /// Dictionaries (see `dict`).
    dict_ty: tsl_gc::TypeId,
    shapes: Shapes,
    /// Inline caches of dynamic property accesses, per site: the shape
    /// (with the top bit set) or class type id seen last, and its slot or
    /// field index. Generated code reads them ([`Heap::ics_ptr`]), so the
    /// vector is sized once and never grows.
    pub ics: Vec<[u32; 2]>,
    /// Two-byte sequential, cons and sliced strings (see [`string`]).
    str_two_ty: tsl_gc::TypeId,
    str_cons_ty: tsl_gc::TypeId,
    str_slice_ty: tsl_gc::TypeId,
    /// Weak reference cell (16B: header + weak target at +8).
    weak_ty: tsl_gc::TypeId,
    /// WeakMap ephemeron entry (24B: header + weak key at +8 + value at +16).
    ephemeron_ty: tsl_gc::TypeId,
    /// The type ids of the program's array types (see
    /// [`Heap::register_array_types`]); other arrays have `array_ty`.
    array_types: std::ops::Range<u32>,
    /// The type ids of closures (see [`Heap::register_closure`]), registered
    /// one after another.
    closure_types: std::ops::Range<u32>,
    /// The shared strings of one unit up to 0xFF (indexed by the unit),
    /// then the empty string; always live. Boxed: generated code reads it
    /// at a fixed address ([`Heap::unit_strings_ptr`]).
    single_chars: Box<[Raw; 257]>,
    /// A reused buffer for building strings ([`Heap::concat`]).
    scratch: StrBuilder,
    /// Dynamic areas (design doc 11.17): per object with properties beyond
    /// its layout, an ephemeron keyed by it whose value is a dynamic object
    /// holding them (see [`Heap::ext_area`]). An entry whose key was
    /// collected reads as absent (its ephemeron's key is cleared before
    /// the address can be reused) and is pruned later.
    ext: std::collections::HashMap<Raw, Raw>,
    /// The size of `ext` after it was last pruned.
    ext_pruned: usize,
    /// Per GC type id, whether it is a class type (see
    /// [`Heap::register_class`]): their objects' `aux` is free and holds
    /// [`EXT_BIT`].
    class_types: Vec<bool>,
}

/// The bit of a class instance's `aux` set when it may have a dynamic area
/// (a hint: [`Heap::ext_area`] is the truth).
pub const EXT_BIT: u32 = 1 << 31;

/// Drops the Rust value of a collected host object.
///
/// # Safety
///
/// `obj` must be a host object that is being collected.
unsafe fn finalize_host(obj: std::ptr::NonNull<tsl_gc::ObjHeader>) {
    // SAFETY: host objects hold a pointer made by `Box::into_raw`, which is
    // dropped exactly once.
    unsafe {
        let slot =
            (obj.as_ptr() as *mut u8).add(tsl_gc::HEADER_SIZE) as *mut *mut dyn std::any::Any;
        drop(Box::from_raw(slot.read()));
    }
}

/// The Rust value of a host object.
///
/// # Safety
///
/// `raw` must be a live host object; the result must not be used after the
/// object may have been collected, nor while another reference to the same
/// value is in use.
pub unsafe fn host_value<'a>(raw: Raw) -> &'a mut dyn std::any::Any {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let slot = (raw as *mut u8).add(tsl_gc::HEADER_SIZE) as *mut *mut dyn std::any::Any;
        &mut *slot.read()
    }
}

/// What a union value holds, from its runtime type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    Undefined,
    Null,
    Str,
    Array,
    /// A boxed primitive: index of its kind (f64, f32, i32, i64, u8,
    /// boolean).
    Prim(u8),
    /// Another object; its GC type id.
    Object(u32),
}

impl Default for Heap {
    fn default() -> Self {
        Self::new(GcConfig::default())
    }
}

impl Heap {
    pub fn new(config: GcConfig) -> Self {
        let mut gc = tsl_gc::Heap::new(config);
        let str_one_ty = gc.register_type(tsl_gc::Trace::Leaf);
        let array_ty = gc.register_type(tsl_gc::Trace::Fields(vec![8, 24].into_boxed_slice()));
        assert_eq!(array_ty.0, array::ARRAY_TY);
        let leaf_buffer_ty = gc.register_type(tsl_gc::Trace::Leaf);
        let ref_buffer_ty = gc.register_type(tsl_gc::Trace::Slots {
            start: tsl_gc::HEADER_SIZE as u32,
        });
        let leaf_box_ty = gc.register_type(tsl_gc::Trace::Leaf);
        let ref_box_ty = gc.register_type(tsl_gc::Trace::Fields(vec![8].into_boxed_slice()));
        let prim_tys: [tsl_gc::TypeId; 6] =
            std::array::from_fn(|_| gc.register_type(tsl_gc::Trace::Leaf));
        assert!((0..6).all(|i| prim_tys[i].0 == prim_tys[0].0 + i as u32));
        assert_eq!(leaf_box_ty.0 + 2, prim_tys[0].0);
        assert_eq!(ref_box_ty.0 + 1, prim_tys[0].0);
        let host_ty = gc.register_finalized_type(tsl_gc::Trace::Leaf, finalize_host);
        let dyn_ty = gc.register_type(tsl_gc::Trace::Fields(vec![8].into_boxed_slice()));
        let dict_ty = gc.register_type(tsl_gc::Trace::Fields(vec![8, 16, 24].into_boxed_slice()));
        let str_two_ty = gc.register_type(tsl_gc::Trace::Leaf);
        let str_cons_ty = gc.register_type(tsl_gc::Trace::Fields(vec![8, 16].into_boxed_slice()));
        let str_slice_ty = gc.register_type(tsl_gc::Trace::Fields(vec![8].into_boxed_slice()));
        let weak_ty = gc.register_type(tsl_gc::Trace::Leaf);
        let ephemeron_ty = gc.register_type(tsl_gc::Trace::Leaf);
        assert_eq!(
            [str_one_ty.0, str_two_ty.0, str_cons_ty.0, str_slice_ty.0],
            [
                string::STR_ONE_TY,
                string::STR_TWO_TY,
                string::STR_CONS_TY,
                string::STR_SLICE_TY
            ]
        );
        let mut heap = Self {
            gc,
            str_one_ty,
            array_ty,
            regexes: Default::default(),
            leaf_buffer_ty,
            ref_buffer_ty,
            leaf_box_ty,
            ref_box_ty,
            prim_tys,
            host_ty,
            dyn_ty,
            dict_ty,
            shapes: Shapes::default(),
            ics: Vec::new(),
            str_two_ty,
            str_cons_ty,
            str_slice_ty,
            weak_ty,
            ephemeron_ty,
            array_types: 0..0,
            closure_types: 0..0,
            single_chars: Box::new([0; 257]),
            scratch: StrBuilder::new(),
            ext: std::collections::HashMap::new(),
            ext_pruned: 0,
            class_types: Vec::new(),
        };
        heap.alloc_single_chars();
        heap
    }

    /// Allocates a host object owning `value`; `class` is stored in the
    /// header for diagnostics.
    pub fn alloc_host(&mut self, class: u32, value: Box<dyn std::any::Any>) -> Raw {
        let obj = self.gc.alloc(self.host_ty, tsl_gc::HEADER_SIZE + 16, class);
        let p: *mut dyn std::any::Any = Box::into_raw(value);
        // SAFETY: the object has room for the fat pointer after its header.
        unsafe {
            ((obj.as_ptr() as *mut u8).add(tsl_gc::HEADER_SIZE) as *mut *mut dyn std::any::Any)
                .write(p)
        };
        obj.as_ptr() as Raw
    }

    /// Whether `raw` is a host object.
    ///
    /// # Safety
    ///
    /// `raw` must be a live object of this heap.
    pub unsafe fn is_host(&self, raw: Raw) -> bool {
        // SAFETY: guaranteed by the caller.
        unsafe { type_id_of(raw) == self.host_ty.0 }
    }

    /// Registers the object type of a class whose reference fields are at
    /// `ptr_offsets`.
    pub fn register_class(&mut self, ptr_offsets: &[u32]) -> tsl_gc::TypeId {
        let trace = if ptr_offsets.is_empty() {
            tsl_gc::Trace::Leaf
        } else {
            tsl_gc::Trace::Fields(ptr_offsets.into())
        };
        let id = self.gc.register_type(trace);
        let i = id.0 as usize;
        if self.class_types.len() <= i {
            self.class_types.resize(i + 1, false);
        }
        self.class_types[i] = true;
        id
    }

    /// Registers `n` array types, traced as arrays: an array of one has
    /// that type id instead of the generic one (see [`set_array_type`]).
    /// Returns the first.
    pub fn register_array_types(&mut self, n: u32) -> u32 {
        let ids: Vec<u32> = (0..n)
            .map(|_| {
                self.gc
                    .register_type(tsl_gc::Trace::Fields(vec![8, 24].into_boxed_slice()))
                    .0
            })
            .collect();
        let first = ids.first().copied().unwrap_or(0);
        debug_assert!(ids.iter().enumerate().all(|(i, &t)| t == first + i as u32));
        self.array_types = first..first + n;
        first
    }

    /// The type id of array type `i` (see [`Heap::register_array_types`]).
    pub fn array_type_id(&self, i: u32) -> u32 {
        debug_assert!(i < self.array_types.len() as u32);
        self.array_types.start + i
    }

    /// The type id of array type 0 (the others follow).
    pub fn array_types_base(&self) -> u32 {
        self.array_types.start
    }

    /// The index among [`Heap::register_array_types`] of type id `t`.
    pub fn array_type_index(&self, t: u32) -> Option<u32> {
        self.array_types
            .contains(&t)
            .then(|| t - self.array_types.start)
    }

    /// Whether `t` is the type id of an array.
    pub fn is_array_type(&self, t: u32) -> bool {
        t == self.array_ty.0 || self.array_types.contains(&t)
    }

    /// Registers the object type of a closure capture environment whose 64-bit
    /// reference captures live at `ptr_offsets`.
    pub fn register_closure(&mut self, ptr_offsets: &[u32]) -> tsl_gc::TypeId {
        let trace = if ptr_offsets.is_empty() {
            tsl_gc::Trace::Leaf
        } else {
            tsl_gc::Trace::Fields(ptr_offsets.into())
        };
        let id = self.gc.register_type(trace);
        if self.closure_types.is_empty() {
            self.closure_types = id.0..id.0 + 1;
        } else {
            debug_assert_eq!(id.0, self.closure_types.end);
            self.closure_types.end = id.0 + 1;
        }
        id
    }

    /// Whether type id `t` is a closure's.
    pub fn is_closure_type(&self, t: u32) -> bool {
        self.closure_types.contains(&t)
    }

    /// The inline caches, for generated code (see [`Heap::ics`]).
    pub fn ics_ptr(&mut self) -> *mut [u32; 2] {
        self.ics.as_mut_ptr()
    }

    /// The GC type id of dynamic objects.
    pub fn dyn_type_id(&self) -> u32 {
        self.dyn_ty.0
    }

    /// The GC type id of boxed `f64`s; the other boxed primitives follow in
    /// `PrimKind` order (f64, f32, i32, i64, u8, boolean).
    pub fn prim_box_base(&self) -> u32 {
        self.prim_tys[0].0
    }

    /// The allocation runs, for inline allocation by generated code
    /// ([`tsl_gc::Heap::runs_ptr`]).
    pub fn runs_ptr(&mut self) -> *mut tsl_gc::Run {
        self.gc.runs_ptr()
    }

    /// Allocates a zeroed object of a registered class type.
    pub fn alloc_object(&mut self, ty: tsl_gc::TypeId, size: u32) -> Raw {
        self.gc.alloc(ty, size as usize, 0).as_ptr() as Raw
    }

    /// Allocates a zeroed object with `aux` in its header.
    pub fn alloc_object_aux(&mut self, ty: tsl_gc::TypeId, size: u32, aux: u32) -> Raw {
        self.gc.alloc(ty, size as usize, aux).as_ptr() as Raw
    }

    /// Allocates a box: a 16-byte object whose slot at offset 8 holds one
    /// raw value.
    pub fn alloc_box(&mut self, is_ref: bool) -> Raw {
        let ty = if is_ref {
            self.ref_box_ty
        } else {
            self.leaf_box_ty
        };
        self.gc.alloc(ty, 16, 0).as_ptr() as Raw
    }

    /// Boxes a primitive value (`kind` in `PrimKind` order) for a union.
    /// `undefined` / `null` in a `number` or `boolean` slot become those
    /// values.
    pub fn alloc_prim(&mut self, kind: u8, raw: Raw) -> Raw {
        if let Some(missing) = prim_missing(kind, raw) {
            return missing;
        }
        let obj = self.gc.alloc(self.prim_tys[kind as usize], 16, 0).as_ptr() as Raw;
        // SAFETY: the box has an 8-byte slot after its header.
        unsafe { *((obj as *mut u8).add(8) as *mut Raw) = raw };
        obj
    }

    /// Classifies a union value by its runtime type.
    ///
    /// # Safety
    ///
    /// `raw` must be 0 or a live object of this heap.
    pub unsafe fn kind_of(&self, raw: Raw) -> ValueKind {
        match raw {
            UNDEFINED => return ValueKind::Undefined,
            NULL => return ValueKind::Null,
            _ => {}
        }
        // SAFETY: guaranteed by the caller.
        let t = unsafe { type_id_of(raw) };
        if string::is_str_type(t) {
            ValueKind::Str
        } else if self.is_array_type(t) {
            ValueKind::Array
        } else if let Some(i) = t.checked_sub(self.prim_tys[0].0).filter(|&i| i < 6) {
            // The boxed primitive types are consecutive (see `Heap::new`).
            ValueKind::Prim(i as u8)
        } else {
            ValueKind::Object(t)
        }
    }

    /// Whether the caller should collect at its next safepoint.
    pub fn should_collect(&self) -> bool {
        self.gc.should_collect()
    }

    /// Collects garbage fully; `roots` must mark every live reference.
    pub fn collect(&mut self, mut roots: impl FnMut(&mut Marker<'_>)) {
        let (single, ext) = (&self.single_chars, &self.ext);
        self.gc.collect(|m| {
            // SAFETY: the single-character strings live as long as the heap;
            // the dynamic areas' ephemerons are live (their keys are weak).
            single.iter().for_each(|&s| unsafe { m.mark(s) });
            ext.values().for_each(|&e| unsafe { m.mark(e) });
            roots(m)
        });
        self.prune_ext();
    }

    /// Does some collection work at a safepoint (see [`tsl_gc::Heap::step`]).
    pub fn step(&mut self, mut roots: impl FnMut(&mut Marker<'_>)) {
        let (single, ext) = (&self.single_chars, &self.ext);
        self.gc.step(|m| {
            // SAFETY: as in `collect`.
            single.iter().for_each(|&s| unsafe { m.mark(s) });
            ext.values().for_each(|&e| unsafe { m.mark(e) });
            roots(m)
        })
    }

    /// Drops the dynamic areas of collected objects.
    fn prune_ext(&mut self) {
        // SAFETY: the table's ephemerons are live (marked as roots).
        self.ext
            .retain(|&k, &mut ep| unsafe { Heap::ephemeron_key(ep) } == k);
        self.ext_pruned = self.ext.len();
    }

    /// The dynamic area of `obj` (a dynamic object holding its properties
    /// beyond its layout), if it has one.
    ///
    /// # Safety
    ///
    /// `obj` must be a live object of this heap.
    pub unsafe fn ext_area(&self, obj: Raw) -> Option<Raw> {
        if self.ext.is_empty() {
            return None;
        }
        // SAFETY: guaranteed by the caller.
        let t = unsafe { type_id_of(obj) } as usize;
        if self.class_types.get(t) == Some(&true) && unsafe { aux_of(obj) } & EXT_BIT == 0 {
            return None;
        }
        let &ep = self.ext.get(&obj)?;
        // SAFETY: the table holds live ephemerons; a collected key reads
        // as cleared (the address may have been reused since).
        unsafe { (Heap::ephemeron_key(ep) == obj).then(|| Heap::ephemeron_val(ep)) }
    }

    /// Whether some object may have a dynamic area (reflection on any
    /// object needs to look only then).
    pub fn has_ext_areas(&self) -> bool {
        !self.ext.is_empty()
    }

    /// The dynamic area of `obj`, made when it has none; `None` for values
    /// that cannot have properties (primitives, strings).
    ///
    /// # Safety
    ///
    /// `obj` must be a valid reference value of this heap.
    pub unsafe fn ext_area_or_new(&mut self, obj: Raw) -> Option<Raw> {
        // SAFETY: guaranteed by the caller.
        unsafe {
            if !self.is_weak_target(obj) || self.is_dyn(obj) {
                return None;
            }
            if let Some(d) = self.ext_area(obj) {
                return Some(d);
            }
            if self.ext.len() >= 2 * self.ext_pruned + 16 {
                self.prune_ext();
            }
            let d = self.alloc_dyn(&[], &[]);
            let ep = self.alloc_ephemeron(obj, d).ok()?;
            self.ext.insert(obj, ep);
            let t = type_id_of(obj) as usize;
            if self.class_types.get(t) == Some(&true) {
                (*(obj as *mut tsl_gc::ObjHeader)).aux |= EXT_BIT;
            }
            Some(d)
        }
    }

    /// Whether incremental marking is in progress (the write barrier is
    /// on).
    pub fn is_marking(&self) -> bool {
        self.gc.is_marking()
    }

    /// The write barrier: call with each reference stored into a heap
    /// object (0 is ignored).
    ///
    /// # Safety
    ///
    /// `raw` must be `null`, `undefined` or a live object of this heap.
    pub unsafe fn shade(&mut self, raw: Raw) {
        // SAFETY: guaranteed by the caller.
        unsafe { self.gc.shade(raw) }
    }

    /// Full write barrier for storing reference `val` into heap object
    /// `container`.
    ///
    /// # Safety
    ///
    /// `container` and `val` must each be `null`, `undefined` or a live
    /// object of this heap.
    #[inline(always)]
    pub unsafe fn write_barrier(&mut self, container: Raw, val: Raw) {
        // SAFETY: guaranteed by the caller.
        unsafe { self.gc.write_barrier(container, val) }
    }

    pub fn stats(&self) -> GcStats {
        self.gc.stats()
    }

    /// Walks live heap objects and aggregates counts and bytes by [`GcTypeId`].
    pub fn dump_by_type(&self) -> Vec<TypeUsage> {
        self.gc.dump_by_type()
    }

    /// Human-readable name of a runtime-owned GC [`GcTypeId`], if `tid` is one.
    pub fn builtin_type_name(&self, tid: GcTypeId) -> Option<&'static str> {
        if tid == self.str_one_ty {
            Some("String(1B)")
        } else if tid == self.str_two_ty {
            Some("String(2B)")
        } else if tid == self.str_cons_ty {
            Some("String(cons)")
        } else if tid == self.str_slice_ty {
            Some("String(slice)")
        } else if self.is_array_type(tid.0) {
            Some("Array")
        } else if tid == self.leaf_buffer_ty {
            Some("ArrayBuffer(leaf)")
        } else if tid == self.ref_buffer_ty {
            Some("ArrayBuffer(ref)")
        } else if tid == self.leaf_box_ty {
            Some("Box(leaf)")
        } else if tid == self.ref_box_ty {
            Some("Box(ref)")
        } else if tid == self.prim_tys[0] {
            Some("Boxed(f64)")
        } else if tid == self.prim_tys[1] {
            Some("Boxed(f32)")
        } else if tid == self.prim_tys[2] {
            Some("Boxed(i32)")
        } else if tid == self.prim_tys[3] {
            Some("Boxed(i64)")
        } else if tid == self.prim_tys[4] {
            Some("Boxed(u8)")
        } else if tid == self.prim_tys[5] {
            Some("Boxed(bool)")
        } else if tid == self.host_ty {
            Some("HostObject")
        } else if tid == self.dyn_ty {
            Some("DynObject")
        } else if tid == self.dict_ty {
            Some("Dict")
        } else if tid == self.weak_ty {
            Some("WeakRef")
        } else if tid == self.ephemeron_ty {
            Some("Ephemeron")
        } else {
            None
        }
    }

    /// Returns whether `raw` is a valid weak target/key (non-null,
    /// non-primitive, non-string heap object).
    ///
    /// # Safety
    ///
    /// `raw` must be a valid reference value (`UNDEFINED`, `NULL`, or a live
    /// object).
    pub unsafe fn is_weak_target(&self, raw: Raw) -> bool {
        if raw < tsl_gc::MIN_ADDRESS {
            return false;
        }
        // SAFETY: `raw >= MIN_ADDRESS` is a live object of this heap.
        !matches!(
            unsafe { self.kind_of(raw) },
            ValueKind::Undefined | ValueKind::Null | ValueKind::Str | ValueKind::Prim(_)
        )
    }

    /// Allocates a `WeakRef` cell pointing weakly to `target`.
    ///
    /// # Safety
    ///
    /// `target` must be a valid reference value of this heap.
    pub unsafe fn alloc_weak_ref(&mut self, target: Raw) -> Result<Raw, RuntimeError> {
        if !unsafe { self.is_weak_target(target) } {
            return Err(RuntimeError::new(
                ErrorKind::TypeError,
                "Invalid value used as weak target",
            ));
        }
        Ok(self.gc.alloc_weak(self.weak_ty, target).as_ptr() as Raw)
    }

    /// Reads the current target of a `WeakRef` cell (`UNDEFINED` if collected).
    ///
    /// # Safety
    ///
    /// `cell` must be a live `WeakRef` cell allocated by
    /// [`Self::alloc_weak_ref`].
    #[inline]
    pub unsafe fn weak_ref_deref(cell: Raw) -> Raw {
        // SAFETY: `cell` stores `target` at offset `HEADER_SIZE`.
        unsafe { ((cell as *const u8).add(tsl_gc::HEADER_SIZE) as *const u64).read() }
    }

    /// Allocates a `WeakMap` ephemeron entry `(key, value)`.
    ///
    /// # Safety
    ///
    /// `key` and `value` must be valid reference values of this heap.
    pub unsafe fn alloc_ephemeron(&mut self, key: Raw, value: Raw) -> Result<Raw, RuntimeError> {
        if !unsafe { self.is_weak_target(key) } {
            return Err(RuntimeError::new(
                ErrorKind::TypeError,
                "Invalid value used as weak map key",
            ));
        }
        Ok(self
            .gc
            .alloc_ephemeron(self.ephemeron_ty, key, value)
            .as_ptr() as Raw)
    }

    /// Reads the weak key of an ephemeron (`UNDEFINED` if collected).
    ///
    /// # Safety
    ///
    /// `ep` must be a live ephemeron allocated by [`Self::alloc_ephemeron`].
    #[inline]
    pub unsafe fn ephemeron_key(ep: Raw) -> Raw {
        // SAFETY: `ep` stores `key` at offset `HEADER_SIZE`.
        unsafe { ((ep as *const u8).add(tsl_gc::HEADER_SIZE) as *const u64).read() }
    }

    /// Reads the value of an ephemeron (`UNDEFINED` if its key was collected).
    ///
    /// # Safety
    ///
    /// `ep` must be a live ephemeron allocated by [`Self::alloc_ephemeron`].
    #[inline]
    pub unsafe fn ephemeron_val(ep: Raw) -> Raw {
        // SAFETY: `ep` stores `value` at offset `HEADER_SIZE + 8`.
        unsafe { ((ep as *const u8).add(tsl_gc::HEADER_SIZE + 8) as *const u64).read() }
    }

    /// Updates the value of an ephemeron, applying the GC write barrier.
    ///
    /// # Safety
    ///
    /// `ep` must be a live ephemeron and `value` a valid reference value.
    #[inline]
    pub unsafe fn ephemeron_set_val(&mut self, ep: Raw, value: Raw) {
        self.gc.shade(value);
        // SAFETY: `ep` stores `value` at offset `HEADER_SIZE + 8`.
        unsafe { ((ep as *mut u8).add(tsl_gc::HEADER_SIZE + 8) as *mut u64).write(value) };
    }
}

/// The type id stored in an object's header.
///
/// # Safety
///
/// `raw` must be a live object of a [`Heap`].
pub unsafe fn type_id_of(raw: Raw) -> u32 {
    // SAFETY: guaranteed by the caller.
    unsafe { (*(raw as *const tsl_gc::ObjHeader)).type_id }
}

/// The `aux` field of an object's header.
///
/// # Safety
///
/// `raw` must be a live object of a [`Heap`].
pub unsafe fn aux_of(raw: Raw) -> u32 {
    // SAFETY: guaranteed by the caller.
    unsafe { (*(raw as *const tsl_gc::ObjHeader)).aux }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_round_trip_and_are_collected() {
        let mut heap = Heap::new(GcConfig {
            gc_percent: 100,
            min_heap: 0,
            incremental: true,
            memory_limit: 0,
            verify: false,
        });
        let a = heap.alloc_str("héllo");
        let b = heap.alloc_str(String::from("x"));
        let empty = heap.alloc_str("");
        // SAFETY: all come from `heap`, which is alive.
        unsafe {
            assert_eq!(str_ref(a), "héllo");
            assert_eq!(str_ref(b), "x");
            assert_eq!(str_ref(empty), "");
        }
        heap.collect(|m| unsafe { m.mark(a) });
        // "héllo" (one byte per unit) and the shared strings remain.
        assert_eq!(heap.stats().bytes_in_use, 16 + string::SHARED_BYTES);
        // SAFETY: `a` was kept alive.
        assert_eq!(unsafe { str_ref(a) }, "héllo");
    }
    fn ext_heap() -> Heap {
        Heap::new(GcConfig {
            gc_percent: 100,
            min_heap: 0,
            incremental: true,
            memory_limit: 0,
            verify: true,
        })
    }

    /// The value of data property `key` of `obj`'s dynamic area, as a
    /// string.
    unsafe fn ext_str(heap: &Heap, obj: Raw, key: &str) -> Option<String> {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let d = heap.ext_area(obj)?;
            heap.dyn_slot_value(d, key).map(|v| str_ref(v).to_string())
        }
    }

    #[test]
    fn dynamic_areas_live_and_die_with_their_objects() {
        let mut heap = ext_heap();
        let class = heap.register_class(&[8]);
        let kept = heap.alloc_object(class, 16);
        let lost = heap.alloc_object(class, 16);
        let plain = heap.alloc_object(class, 16);
        // SAFETY: all values come from `heap` and are rooted while used.
        unsafe {
            assert!(heap.ext_area(kept).is_none());
            assert!(!heap.has_ext_areas());
            for (obj, text) in [(kept, "kept"), (lost, "lost")] {
                let d = heap.ext_area_or_new(obj).unwrap();
                let v = heap.alloc_str(text);
                heap.dyn_put(d, "code", v).unwrap();
            }
            assert_eq!(aux_of(kept) & EXT_BIT, EXT_BIT);
            assert_eq!(aux_of(plain), 0);
            assert!(heap.ext_area(plain).is_none());
            heap.collect(|m| {
                m.mark(kept);
                m.mark(plain);
            });
            assert_eq!(ext_str(&heap, kept, "code").as_deref(), Some("kept"));
            // The collected object's entry is gone.
            assert_eq!(heap.ext.len(), 1);
            // A property added after a collection, in a young value.
            let d = heap.ext_area(kept).unwrap();
            let v = heap.alloc_str("again");
            heap.dyn_put(d, "other", v).unwrap();
            heap.dyn_put(d, "code", v).unwrap();
            heap.collect(|m| m.mark(kept));
            assert_eq!(ext_str(&heap, kept, "code").as_deref(), Some("again"));
            assert_eq!(ext_str(&heap, kept, "other").as_deref(), Some("again"));
            let props: Vec<String> = heap
                .dyn_props(heap.ext_area(kept).unwrap(), false)
                .into_iter()
                .map(|(k, _)| k)
                .collect();
            assert_eq!(props, ["code", "other"]);
            assert!(heap.dyn_delete(heap.ext_area(kept).unwrap(), "code"));
            assert_eq!(ext_str(&heap, kept, "code"), None);
            assert_eq!(ext_str(&heap, kept, "other").as_deref(), Some("again"));
        }
    }

    #[test]
    fn dynamic_areas_survive_incremental_and_minor_collections() {
        let mut heap = ext_heap();
        let class = heap.register_class(&[8]);
        let objs: Vec<Raw> = (0..200).map(|_| heap.alloc_object(class, 16)).collect();
        // SAFETY: all values come from `heap`; `objs` are rooted.
        unsafe {
            for (i, &o) in objs.iter().enumerate() {
                let d = heap.ext_area_or_new(o).unwrap();
                let v = heap.alloc_str(format!("v{i}"));
                heap.dyn_put(d, "k", v).unwrap();
                // Garbage, so that steps collect.
                for _ in 0..50 {
                    heap.alloc_str(format!("garbage{i}"));
                }
                if heap.should_collect() {
                    heap.step(|m| objs.iter().for_each(|&o| m.mark(o)));
                }
            }
            for _ in 0..20 {
                heap.step(|m| objs.iter().for_each(|&o| m.mark(o)));
            }
            heap.collect(|m| objs.iter().for_each(|&o| m.mark(o)));
            for (i, &o) in objs.iter().enumerate() {
                assert_eq!(ext_str(&heap, o, "k"), Some(format!("v{i}")));
            }
        }
    }

    #[test]
    fn values_without_properties_get_no_dynamic_area() {
        let mut heap = ext_heap();
        let s = heap.alloc_str("text");
        let n = heap.alloc_prim(0, 1.5f64.to_bits());
        // SAFETY: the values come from `heap`.
        unsafe {
            assert!(heap.ext_area_or_new(s).is_none());
            assert!(heap.ext_area_or_new(n).is_none());
            assert!(heap.ext_area_or_new(NULL).is_none());
            let d = heap.alloc_dyn(&[], &[]);
            assert!(heap.ext_area_or_new(d).is_none());
        }
    }
}
