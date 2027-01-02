//! Values whose type is known at run time only.

use super::{
    dynamic,
    fields::{field, itable},
};
use crate::{
    bytecode::{ConvOp, PrimKind, Program, TypeTest},
    runtime::{
        array_get, array_len, aux_of, is_nullish, num, str_eq, str_len, str_ref, type_id_of, Heap,
        Raw, ValueKind,
    },
};

/// JavaScript's `typeof` of a value of `kind`; closures have GC type ids in
/// `closures`.
/// `typeof` of a primitive of kind `k` (raw `raw`).
#[inline(never)]
pub(crate) fn prim_typeof(k: PrimKind, raw: u64) -> &'static str {
    match crate::runtime::prim_missing(k.tag(), raw) {
        Some(crate::runtime::UNDEFINED) => "undefined",
        Some(_) => "object",
        None if k == PrimKind::Bool => "boolean",
        None => "number",
    }
}

/// A type test on a primitive of kind `k` (raw `raw`).
#[inline(never)]
pub(crate) fn prim_type_test(k: PrimKind, raw: u64, test: TypeTest) -> bool {
    match (crate::runtime::prim_missing(k.tag(), raw), test) {
        (None, test) => test.on_prim(k),
        (Some(m), TypeTest::Undefined) => m == crate::runtime::UNDEFINED,
        (Some(m), TypeTest::Null) => m == crate::runtime::NULL,
        (Some(_), TypeTest::Nullish) => true,
        (Some(_), _) => false,
    }
}

pub(crate) fn typeof_tag(
    prog: &Program,
    first_class: u32,
    kind: ValueKind,
    closures: (u32, u32),
) -> &'static str {
    match kind {
        ValueKind::Undefined => "undefined",
        ValueKind::Str => "string",
        ValueKind::Prim(BOOL_TAG) => "boolean",
        ValueKind::Prim(_) => "number",
        ValueKind::Object(t) if is_closure_type(closures, t) => "function",
        ValueKind::Object(t) if t >= first_class => {
            let class = prog.class_of_type(t, first_class);
            class.map_or("object", |c| c.type_of.name())
        }
        ValueKind::Null | ValueKind::Array | ValueKind::Object(_) => "object",
    }
}

/// Whether `obj` (possibly null, possibly not a class instance) is an
/// instance of `class` or a subclass.
#[inline]
pub(crate) fn instance_of(
    prog: &Program,
    obj: Raw,
    first_class: u32,
    n_classes: u32,
    class: u32,
) -> bool {
    if is_nullish(obj) {
        return false;
    }
    // SAFETY: reference registers hold live objects.
    let t = unsafe { type_id_of(obj) };
    if t < first_class || t >= first_class + n_classes {
        return false;
    }
    let k = t - first_class;
    k == class || prog.instances[class as usize].binary_search(&k).is_ok()
}

/// The number of the class of `obj`, if it is an instance of one (or a
/// number past the classes).
#[inline]
pub(crate) fn class_number(obj: Raw, first_class: u32) -> Option<u32> {
    if is_nullish(obj) {
        return None;
    }
    // SAFETY: reference registers hold live objects.
    unsafe { type_id_of(obj) }.checked_sub(first_class)
}

/// `===` on union values.
///
/// # Safety
///
/// Both values must be 0 or live objects of `heap`.
#[inline]
pub(crate) unsafe fn value_eq(heap: &Heap, a: Raw, b: Raw) -> bool {
    if a == b {
        return true;
    }
    // SAFETY: guaranteed by the caller.
    unsafe {
        match (heap.kind_of(a), heap.kind_of(b)) {
            (ValueKind::Str, ValueKind::Str) => str_eq(a, b),
            (ValueKind::Prim(x), ValueKind::Prim(y)) if x == y => {
                let (va, vb) = (field::<u64>(a, 8), field::<u64>(b, 8));
                match x {
                    F64_TAG => f64::from_bits(va) == f64::from_bits(vb),
                    F32_TAG => f32::from_bits(va as u32) == f32::from_bits(vb as u32),
                    _ => va == vb,
                }
            }
            // Numbers of different kinds (from `any`) compare by value.
            (ValueKind::Prim(x), ValueKind::Prim(y)) if x != BOOL_TAG && y != BOOL_TAG => {
                dynamic::to_f64(x, field::<u64>(a, 8)) == dynamic::to_f64(y, field::<u64>(b, 8))
            }
            (ValueKind::Object(x), ValueKind::Object(y))
                if heap.is_closure_type(x) || heap.is_closure_type(y) =>
            {
                heap.same_function(a, b)
            }
            (ValueKind::Object(x), ValueKind::Object(y)) if x == y => heap.same_bigint(x, a, b),
            _ => false,
        }
    }
}

/// `String(x)` of a union value: a string as it is, other values
/// formatted by [`union_to_string`].
///
/// # Safety
///
/// `v` must be 0 or a live object of `heap`.
pub(crate) unsafe fn union_to_str(heap: &mut Heap, v: Raw) -> Raw {
    // SAFETY: guaranteed by the caller.
    unsafe {
        if heap.kind_of(v) == ValueKind::Str {
            return v;
        }
        let text = union_to_string(heap, v);
        heap.alloc_str(text)
    }
}

/// Formats a union value like JavaScript's `String(x)` (as Rust text).
///
/// # Safety
///
/// `v` must be 0 or a live object of `heap`.
pub(crate) unsafe fn union_to_string(heap: &Heap, v: Raw) -> String {
    // SAFETY: guaranteed by the caller.
    unsafe {
        match heap.kind_of(v) {
            ValueKind::Undefined => "undefined".to_string(),
            ValueKind::Null => "null".to_string(),
            ValueKind::Str => str_ref(v).to_string(),
            ValueKind::Prim(k) => {
                let x = field::<u64>(v, 8);
                match k {
                    0 => num::f64_to_string(f64::from_bits(x)),
                    1 => num::f32_to_string(f32::from_bits(x as u32)),
                    2 | 4 => (x as u32 as i32).to_string(),
                    3 => (x as i64).to_string(),
                    _ => (x != 0).to_string(),
                }
            }
            ValueKind::Array => {
                let mut seen = Vec::new();
                array_to_string(heap, v, &mut seen)
            }
            ValueKind::Object(_) => "[object Object]".to_string(),
        }
    }
}

/// `String(array)`: the elements joined with `,` (`null` / `undefined` and
/// an array already being converted are empty), as `Array.prototype.join`.
///
/// # Safety
///
/// `v` must be a live array of `heap`.
pub(crate) unsafe fn array_to_string(heap: &Heap, v: Raw, seen: &mut Vec<Raw>) -> String {
    // SAFETY: guaranteed by the caller; elements of reference arrays are 0
    // or live objects.
    unsafe {
        if seen.contains(&v) {
            return String::new();
        }
        seen.push(v);
        let p = crate::runtime::array_prim(v);
        let mut out = String::new();
        for i in 0..array_len(v) as i64 {
            if i > 0 {
                out.push(',');
            }
            let x = array_get(v, i).unwrap_or(0);
            if p != crate::runtime::PRIM_REF && crate::runtime::prim_missing(p, x).is_some() {
                // (`undefined` and `null` join as nothing.)
                continue;
            }
            match p {
                crate::runtime::PRIM_REF => match heap.kind_of(x) {
                    ValueKind::Undefined | ValueKind::Null => {}
                    ValueKind::Array => out.push_str(&array_to_string(heap, x, seen)),
                    _ => out.push_str(&union_to_string(heap, x)),
                },
                0 => out.push_str(&num::f64_to_string(f64::from_bits(x))),
                1 => out.push_str(&num::f32_to_string(f32::from_bits(x as u32))),
                2 => out.push_str(&(x as u32 as i32).to_string()),
                3 => out.push_str(&(x as i64).to_string()),
                4 => out.push_str(&(x as u8).to_string()),
                _ => out.push_str(crate::runtime::bool_text(x)),
            }
        }
        seen.pop();
        out
    }
}

/// Truthiness of a union value.
///
/// # Safety
///
/// `v` must be 0 or a live object of `heap`.
#[inline]
pub(crate) unsafe fn union_truthy(heap: &Heap, v: Raw) -> bool {
    // SAFETY: guaranteed by the caller.
    unsafe {
        match heap.kind_of(v) {
            ValueKind::Undefined | ValueKind::Null => false,
            ValueKind::Str => str_len(v) != 0,
            ValueKind::Prim(k) => {
                let x = field::<u64>(v, 8);
                match k {
                    0 => {
                        let f = f64::from_bits(x);
                        f != 0.0 && !f.is_nan()
                    }
                    1 => {
                        let f = f32::from_bits(x as u32);
                        f != 0.0 && !f.is_nan()
                    }
                    _ => x != 0,
                }
            }
            ValueKind::Object(t) => heap.bigint(t, v).is_none_or(|[small, _]| small != 0),
            _ => true,
        }
    }
}

/// Tags of boxed primitives (see [`PrimKind::tag`]), for patterns.
pub(crate) const F64_TAG: u8 = PrimKind::F64.tag();

pub(crate) const F32_TAG: u8 = PrimKind::F32.tag();

pub(crate) const BOOL_TAG: u8 = PrimKind::Bool.tag();

/// Whether GC type id `t` is a closure's (closures have the type ids in
/// `closures`, a half-open range).
pub(crate) fn is_closure_type(closures: (u32, u32), t: u32) -> bool {
    t >= closures.0 && t < closures.1
}

/// Whether `v` passes `test`; closures have GC type ids in `closures`.
///
/// # Safety
///
/// `v` must be 0 or a live object of `heap`.
#[inline]
pub(crate) unsafe fn type_test(
    prog: &Program,
    heap: &Heap,
    first_class: u32,
    closures: (u32, u32),
    v: Raw,
    test: TypeTest,
) -> bool {
    // SAFETY: guaranteed by the caller.
    let kind = unsafe { heap.kind_of(v) };
    let is_closure = |t: u32| is_closure_type(closures, t);
    let is_object = matches!(kind, ValueKind::Object(t) if !is_closure(t));
    match test {
        TypeTest::Null => kind == ValueKind::Null,
        TypeTest::Undefined => kind == ValueKind::Undefined,
        TypeTest::Nullish => is_nullish(v),
        TypeTest::Prim(p) => kind == ValueKind::Prim(p.tag()),
        TypeTest::Number => matches!(kind, ValueKind::Prim(t) if t != BOOL_TAG),
        TypeTest::Str => kind == ValueKind::Str,
        TypeTest::Array => kind == ValueKind::Array,
        // SAFETY: an array of the heap.
        TypeTest::RefElems => {
            (unsafe { crate::runtime::array_prim(v) }) == crate::runtime::PRIM_REF
        }
        // SAFETY: as above.
        TypeTest::RefArray => {
            kind == ValueKind::Array
                && unsafe { crate::runtime::array_prim(v) } == crate::runtime::PRIM_REF
        }
        // SAFETY: as above.
        TypeTest::PrimArray(p) => {
            kind == ValueKind::Array && unsafe { crate::runtime::array_prim(v) } == p.tag()
        }
        // SAFETY: an object of the heap.
        TypeTest::Dict => is_object && unsafe { heap.is_dict(v) },
        // SAFETY: as above.
        TypeTest::DictOf { ty, prim } => {
            is_object && unsafe { heap.is_dict(v) && heap.dict_of(v, ty, prim) }
        }
        TypeTest::Function => matches!(kind, ValueKind::Object(t) if is_closure(t)),
        TypeTest::TypeOf(t) => typeof_tag(prog, first_class, kind, closures) == t.name(),
        TypeTest::FnType(i) => {
            // SAFETY: a closure's word names its function.
            matches!(kind, ValueKind::Object(t) if is_closure(t))
                && prog.dyn_sigs[unsafe { aux_of(v) } as usize]
                    .types
                    .contains(&i)
        }
        TypeTest::Class(c) => instance_of(prog, v, first_class, prog.classes.len() as u32, c),
        TypeTest::Object => is_object,
        TypeTest::Iface(i) => {
            (is_object || matches!(kind, ValueKind::Str | ValueKind::Array))
                && itable(prog, heap, v, first_class, i as u16).is_some()
        }
    }
}

#[inline]
pub(crate) fn convert(op: ConvOp, v: Raw, heap: &mut Heap) -> Raw {
    let i32_ = |v: Raw| v as u32 as i32;
    let f64_ = f64::from_bits;
    let f32_ = |v: Raw| f32::from_bits(v as u32);
    let from_i32 = |x: i32| x as u32 as u64;
    let from_f32 = |x: f32| x.to_bits() as u64;
    match op {
        ConvOp::I32ToI64 => i32_(v) as i64 as u64,
        ConvOp::I32ToF32 => from_f32(i32_(v) as f32),
        ConvOp::I32ToF64 => (i32_(v) as f64).to_bits(),
        ConvOp::I64ToI32 => from_i32(v as i64 as i32),
        ConvOp::I64ToF32 => from_f32(v as i64 as f32),
        ConvOp::I64ToF64 => (v as i64 as f64).to_bits(),
        ConvOp::F32ToF64 => (f32_(v) as f64).to_bits(),
        ConvOp::F64ToF32 => from_f32(f64_(v) as f32),
        ConvOp::F64ToI32 => from_i32(num::f64_to_i32(f64_(v))),
        ConvOp::F64ToI64 => num::f64_to_i64(f64_(v)) as u64,
        ConvOp::F32ToI32 => from_i32(num::f64_to_i32(f32_(v) as f64)),
        ConvOp::F32ToI64 => num::f64_to_i64(f32_(v) as f64) as u64,
        ConvOp::U32ToF64 => (v as u32 as f64).to_bits(),
        ConvOp::WrapU8 => v & 0xff,
        ConvOp::BoolToI32 => v,
        ConvOp::RefToBool => !is_nullish(v) as u64,
        ConvOp::NullSafeAddr => crate::runtime::null_safe_addr(v),
        // SAFETY: union registers hold 0 or live objects of `heap`.
        ConvOp::UnionToStr => unsafe { union_to_str(heap, v) },
        // SAFETY: union registers hold 0 or live objects of `heap`.
        ConvOp::UnionToBool => (unsafe { union_truthy(heap, v) }) as u64,
        ConvOp::I32ToBool => (i32_(v) != 0) as u64,
        ConvOp::I64ToBool => (v != 0) as u64,
        ConvOp::F32ToBool => {
            let x = f32_(v);
            (x != 0.0 && !x.is_nan()) as u64
        }
        ConvOp::F64ToBool => {
            let x = f64_(v);
            (x != 0.0 && !x.is_nan()) as u64
        }
        // SAFETY: string registers hold references from `heap`.
        ConvOp::StrToBool => (unsafe { crate::runtime::string::str_truthy(v) }) as u64,
        ConvOp::BoolToStr => heap.prim_string(PrimKind::Bool.tag() as u64 + 1, v),
        ConvOp::I32ToStr => heap.prim_string(PrimKind::I32.tag() as u64 + 1, v),
        ConvOp::I64ToStr => heap.prim_string(PrimKind::I64.tag() as u64 + 1, v),
        ConvOp::F32ToStr => heap.prim_string(PrimKind::F32.tag() as u64 + 1, v),
        ConvOp::F64ToStr => heap.prim_string(PrimKind::F64.tag() as u64 + 1, v),
        // SAFETY: string registers hold references from `heap`.
        ConvOp::StrToF64 => unsafe { crate::runtime::string::str_number(v) }.to_bits(),
    }
}

/// The missing element of array `arr` (a read past its end), if its
/// elements can hold one.
///
/// # Safety
///
/// `arr` must be a live array.
#[cold]
#[inline(never)]
pub(crate) unsafe fn missing_elem_of(arr: Raw) -> Option<Raw> {
    // SAFETY: guaranteed by the caller.
    crate::runtime::missing_elem(unsafe { crate::runtime::layout_of(arr) }.prim)
}
