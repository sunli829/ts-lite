//! Reading values of any type from Rust: the own properties of an object
//! ([`own_fields`], what `JSON.stringify` writes) and [`ValueRef`], a value
//! as host functions see it without converting it.

use std::borrow::Cow;

use tsl_bytecode::Program;
use tsl_mir::{ClassKind, ElemKind};
use tsl_runtime::{
    array_get, array_len, array_prim, str_ref, DynProp, Heap, Raw, ValueKind, PRIM_REF,
};

use crate::field;

/// What [`own_fields`] found `raw` to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Own {
    /// An object; its properties were visited.
    Object,
    /// A tuple; its elements were visited in order.
    Tuple,
    /// A `bigint`, or a typed array of them.
    BigInt,
    /// No object with properties (a function, a class used as a value).
    Other,
}

/// The kind of the elements of an array of primitives `tag`.
pub(crate) fn elem_of_prim(tag: u8) -> ElemKind {
    match tag {
        0 => ElemKind::F64,
        1 => ElemKind::F32,
        2 => ElemKind::I32,
        3 => ElemKind::I64,
        4 => ElemKind::U8,
        5 => ElemKind::Bool,
        _ => ElemKind::Ref,
    }
}

/// Field `off` of `raw`, of kind `elem`.
///
/// # Safety
///
/// `raw` must be a live object with such a field.
unsafe fn read(raw: Raw, off: u32, elem: ElemKind) -> Raw {
    let off = off as u16;
    // SAFETY: guaranteed by the caller.
    unsafe {
        if elem.is_ref() {
            return tsl_runtime::read_ref_field(raw, off);
        }
        match elem.size() {
            1 => field::<u8>(raw, off) as Raw,
            4 => field::<u32>(raw, off) as Raw,
            _ => field::<u64>(raw, off),
        }
    }
}

/// The class of `raw`, an instance of the program's.
///
/// # Safety
///
/// `raw` must be a live object of `heap` that is no string or array.
unsafe fn class_of(prog: &Program, first_class: u32, t: u32) -> Option<&tsl_bytecode::Class> {
    prog.classes.get(t.checked_sub(first_class)? as usize)
}

/// Visits the own enumerable data properties of object `raw` in order
/// (those of its class that are `undefined` are left out: an optional
/// property an object literal omits is one).
///
/// # Safety
///
/// `raw` must be a live object of `heap` (of kind [`ValueKind::Object`]).
pub(crate) unsafe fn own_fields(
    heap: &Heap,
    prog: &Program,
    first_class: u32,
    raw: Raw,
    f: &mut dyn FnMut(&str, ElemKind, Raw),
) -> Own {
    // SAFETY: guaranteed by the caller; the offsets are of its class.
    unsafe {
        if heap.is_dyn(raw) {
            let slots = tsl_runtime::dyn_slots(raw);
            for (i, k) in heap.dyn_keys(raw).iter().enumerate() {
                // (Accessors and properties that are not enumerable.)
                if [
                    tsl_runtime::GETTER_KEY,
                    tsl_runtime::SETTER_KEY,
                    tsl_runtime::HIDDEN_KEY,
                ]
                .iter()
                .any(|p| k.starts_with(*p))
                {
                    continue;
                }
                f(k, ElemKind::Ref, array_get(slots, i as i64).unwrap_or(0));
            }
            return Own::Object;
        }
        if heap.is_dict(raw) {
            let (keys, values) = tsl_runtime::dict_entries(raw);
            let elem = elem_of_prim(tsl_runtime::dict_value_prim(raw));
            for i in 0..array_len(keys) as i64 {
                // (The place of a deleted entry: 0.)
                let k = array_get(keys, i).unwrap_or(0);
                if k != 0 {
                    f(&str_ref(k), elem, array_get(values, i).unwrap_or(0));
                }
            }
            return Own::Object;
        }
        let ValueKind::Object(t) = heap.kind_of(raw) else {
            return Own::Other;
        };
        let Some(class) = class_of(prog, first_class, t) else {
            return Own::Other;
        };
        match class.kind {
            ClassKind::ClassValue => return Own::Other,
            ClassKind::BigInt => return Own::BigInt,
            ClassKind::TypedArray(k) if k.is_bigint() => return Own::BigInt,
            // Its elements under `"0"`, `"1"`, ...
            ClassKind::TypedArray(kind) => {
                let slot = |name: &str| {
                    let (_, off, elem, _) = class.fields.iter().find(|f| f.0 == name)?;
                    Some(read(raw, *off, *elem))
                };
                if let (Some(bytes), Some(offset), Some(len)) =
                    (slot("__bytes"), slot("__offset"), slot("__len"))
                {
                    let values = tsl_runtime::bytes::typed_array_values(
                        kind,
                        bytes,
                        offset as u32,
                        len as u32,
                    );
                    for (i, x) in values.into_iter().enumerate() {
                        f(&i.to_string(), ElemKind::F64, x.to_bits());
                    }
                }
            }
            // No own enumerable properties.
            ClassKind::RegExp | ClassKind::ArrayBuffer | ClassKind::DataView => {}
            // A tuple (type `[A, B]`, fields `0`, `1`, ...).
            ClassKind::Tuple => {
                let mut items: Vec<_> = class
                    .fields
                    .iter()
                    .filter(|f| !tsl_bytecode::is_hidden_field(&f.0))
                    .collect();
                items.sort_by_key(|f| f.0.parse::<usize>().unwrap_or(usize::MAX));
                for (name, off, elem, _) in items {
                    f(name, *elem, read(raw, *off, *elem));
                }
                return Own::Tuple;
            }
            _ => {
                for (name, off, elem, _) in &class.fields {
                    let v = read(raw, *off, *elem);
                    // (Most of an object whose type has many optional
                    // properties; then ES private fields and hidden method
                    // fields.)
                    let absent = match elem {
                        ElemKind::F64 => v == tsl_runtime::UNDEFINED_F64,
                        e => e.is_ref() && v == tsl_runtime::UNDEFINED,
                    };
                    if !absent && !tsl_bytecode::is_hidden_field(name) {
                        f(name, *elem, v);
                    }
                }
            }
        }
        // Then the enumerable data properties of its dynamic area (design
        // doc 11.17: `const o: any = {}; o.k = v`), in the order they were
        // added.
        if let Some(d) = heap.ext_area(raw) {
            for (name, p) in heap.dyn_props(d, false) {
                if matches!(p, DynProp::Data(_)) && !class.fields.iter().any(|f| f.0 == name) {
                    let v = heap.dyn_slot_value(d, &name).unwrap_or(0);
                    f(&name, ElemKind::Ref, v);
                }
            }
        }
        Own::Object
    }
}

/// A value of the VM as Rust reads it: the argument of a host function's
/// `any` parameter, looked into in place. (Getters are not called: an
/// accessor property is not there.)
#[derive(Clone, Copy)]
pub struct ValueRef<'a> {
    heap: &'a Heap,
    prog: &'a Program,
    first_class: u32,
    elem: ElemKind,
    raw: Raw,
}

/// What a [`ValueRef`] is.
#[derive(Debug, Clone, PartialEq)]
pub enum ValueView<'a> {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    Str(Cow<'a, str>),
    /// An array or a tuple ([`ValueRef::len`], [`ValueRef::item`]).
    Array,
    /// An object ([`ValueRef::field`], [`ValueRef::each_field`]).
    Object,
    /// A function, a class, or a value of the runtime's own.
    Other,
}

impl<'a> ValueRef<'a> {
    /// # Safety
    ///
    /// `raw` must be a value of kind `elem` of `heap` (references: 0 or
    /// live), which must not collect or change while the value is used.
    pub(crate) unsafe fn new(
        heap: &'a Heap,
        prog: &'a Program,
        first_class: u32,
        elem: ElemKind,
        raw: Raw,
    ) -> Self {
        Self {
            heap,
            prog,
            first_class,
            elem,
            raw,
        }
    }

    fn at(self, elem: ElemKind, raw: Raw) -> Self {
        Self { elem, raw, ..self }
    }

    /// The object, or 0 for a primitive.
    fn object(&self) -> Raw {
        if self.elem.is_ref() {
            self.raw
        } else {
            0
        }
    }

    /// The object's class, when it is an instance of one.
    fn class(&self) -> Option<&'a tsl_bytecode::Class> {
        // SAFETY: a live value (see `new`).
        unsafe {
            match self.heap.kind_of(self.object()) {
                ValueKind::Object(t) => class_of(self.prog, self.first_class, t),
                _ => None,
            }
        }
    }

    pub fn view(&self) -> ValueView<'a> {
        let prim = |elem: ElemKind, raw: Raw| match (elem, raw) {
            (ElemKind::F64, tsl_runtime::UNDEFINED_F64) => ValueView::Undefined,
            (ElemKind::F64, tsl_runtime::NULL_F64) => ValueView::Null,
            (ElemKind::F64, r) => ValueView::Number(f64::from_bits(r)),
            (ElemKind::F32, r) => ValueView::Number(f32::from_bits(r as u32) as f64),
            (ElemKind::I32, r) => ValueView::Number(r as u32 as i32 as f64),
            (ElemKind::I64, r) => ValueView::Number(r as i64 as f64),
            (ElemKind::U8, r) => ValueView::Number((r as u8) as f64),
            (_, r) => match r & 0xff {
                0 => ValueView::Bool(false),
                1 => ValueView::Bool(true),
                tsl_runtime::NULL_BOOL => ValueView::Null,
                _ => ValueView::Undefined,
            },
        };
        if !self.elem.is_ref() {
            return prim(self.elem, self.raw);
        }
        // SAFETY: a live value (see `new`).
        unsafe {
            match self.heap.kind_of(self.raw) {
                ValueKind::Undefined => ValueView::Undefined,
                ValueKind::Null => ValueView::Null,
                ValueKind::Str => ValueView::Str(str_ref(self.raw)),
                ValueKind::Prim(k) => prim(elem_of_prim(k), field::<u64>(self.raw, 8)),
                ValueKind::Array => ValueView::Array,
                ValueKind::Object(_) => {
                    if self.heap.is_dyn(self.raw) || self.heap.is_dict(self.raw) {
                        return ValueView::Object;
                    }
                    match self.class().map(|c| c.kind) {
                        None | Some(ClassKind::ClassValue | ClassKind::BigInt) => ValueView::Other,
                        Some(ClassKind::Tuple) => ValueView::Array,
                        Some(_) => ValueView::Object,
                    }
                }
            }
        }
    }

    /// The length of an array or a tuple, else 0.
    pub fn len(&self) -> usize {
        // SAFETY: a live value (see `new`).
        unsafe {
            if self.heap.kind_of(self.object()) == ValueKind::Array {
                return array_len(self.raw) as usize;
            }
        }
        match self.class() {
            Some(c) if c.kind == ClassKind::Tuple => c
                .fields
                .iter()
                .filter(|f| !tsl_bytecode::is_hidden_field(&f.0))
                .count(),
            _ => 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Element `i` of an array or a tuple.
    pub fn item(&self, i: usize) -> Option<Self> {
        // SAFETY: a live value (see `new`).
        unsafe {
            if self.heap.kind_of(self.object()) == ValueKind::Array {
                let raw = array_get(self.raw, i as i64)?;
                return Some(self.at(
                    match array_prim(self.raw) {
                        PRIM_REF => ElemKind::Ref,
                        tag => elem_of_prim(tag),
                    },
                    raw,
                ));
            }
        }
        self.class().filter(|c| c.kind == ClassKind::Tuple)?;
        self.field(&i.to_string())
    }

    /// Data property `name` of an object (`undefined` ones too).
    pub fn field(&self, name: &str) -> Option<Self> {
        let raw = self.object();
        // SAFETY: a live value (see `new`).
        unsafe {
            if !matches!(self.heap.kind_of(raw), ValueKind::Object(_)) {
                return None;
            }
            if self.heap.is_dyn(raw) {
                return self
                    .heap
                    .dyn_slot_value(raw, name)
                    .map(|v| self.at(ElemKind::Ref, v));
            }
            if self.heap.is_dict(raw) {
                let elem = elem_of_prim(tsl_runtime::dict_value_prim(raw));
                return tsl_runtime::dict_get(raw, tsl_runtime::StrBuilder::from(name).units())
                    .map(|v| self.at(elem, v));
            }
            if let Some((_, off, elem, _)) = self.class()?.fields.iter().find(|f| f.0 == name) {
                return Some(self.at(*elem, read(raw, *off, *elem)));
            }
            crate::dynamic::ext_data(self.heap, raw, name).map(|v| self.at(ElemKind::Ref, v))
        }
    }

    /// Visits the own enumerable data properties of an object, in order.
    /// One that is `undefined` may be left out (an optional property an
    /// object literal omits is one).
    pub fn each_field(&self, mut f: impl FnMut(&str, ValueRef<'a>)) {
        let raw = self.object();
        // SAFETY: a live value (see `new`).
        unsafe {
            if matches!(self.heap.kind_of(raw), ValueKind::Object(_)) {
                own_fields(
                    self.heap,
                    self.prog,
                    self.first_class,
                    raw,
                    &mut |k, elem, v| {
                        f(k, self.at(elem, v));
                    },
                );
            }
        }
    }
}
