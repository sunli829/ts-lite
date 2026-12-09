//! Operations on `any` values (design doc 3.9): checked conversions to
//! static types, property reads by name, and `+`.
//!
//! An `any` value has the representation of a union value: null, a string,
//! an array, an object, or a boxed primitive.

use tsl_bytecode::Program;
use tsl_mir::{CastTarget, DynParam, ElemKind};
use tsl_runtime::{array_len, num, str_ref, ErrorKind, Heap, Raw, RuntimeError, ValueKind};

use crate::{field, instance_of, prim_index, union_to_string};

/// A primitive's value as a number.
pub(crate) fn to_f64(kind: u8, raw: Raw) -> f64 {
    match kind {
        0 => f64::from_bits(raw),
        1 => f32::from_bits(raw as u32) as f64,
        2 => raw as u32 as i32 as f64,
        3 => raw as i64 as f64,
        4 => (raw & 0xff) as f64,
        _ => (raw != 0) as i32 as f64,
    }
}

/// A number as a raw primitive of `kind` (with the explicit conversion
/// functions' semantics).
fn from_f64(kind: u8, x: f64) -> Raw {
    match kind {
        0 => x.to_bits(),
        1 => (x as f32).to_bits() as Raw,
        2 => num::f64_to_i32(x) as u32 as Raw,
        3 => num::f64_to_i64(x) as Raw,
        _ => (num::f64_to_i32(x) & 0xff) as Raw,
    }
}

fn describe(kind: ValueKind) -> &'static str {
    match kind {
        ValueKind::Null => "null",
        ValueKind::Str => "a string",
        ValueKind::Array => "an array",
        ValueKind::Prim(5) => "a boolean",
        ValueKind::Prim(_) => "a number",
        ValueKind::Object(_) => "an object",
    }
}

fn target_name(prog: &Program, t: &CastTarget) -> String {
    match t {
        CastTarget::Prim(p) => match prim_index(*p) {
            0 => "number".into(),
            1 => "f32".into(),
            2 => "i32".into(),
            3 => "i64".into(),
            4 => "u8".into(),
            _ => "boolean".into(),
        },
        CastTarget::Str => "string".into(),
        CastTarget::Null => "null".into(),
        CastTarget::Class(c) => prog.classes[*c as usize].name.clone(),
        CastTarget::OrNull(inner) => format!("{} | null", target_name(prog, inner)),
    }
}

/// Converts `v` (an `any` value) to `target`.
///
/// # Safety
///
/// `v` must be 0 or a live object of `heap`.
pub(crate) unsafe fn checked_cast(
    heap: &mut Heap,
    prog: &Program,
    first_class: u32,
    v: Raw,
    target: &CastTarget,
) -> Result<Raw, RuntimeError> {
    // SAFETY: guaranteed by the caller.
    let kind = unsafe { heap.kind_of(v) };
    let fail = || {
        RuntimeError::new(
            ErrorKind::TypeError,
            format!(
                "cannot convert {} to `{}`",
                describe(kind),
                target_name(prog, target)
            ),
        )
    };
    match target {
        CastTarget::Null if v == 0 => Ok(0),
        CastTarget::Str if kind == ValueKind::Str => Ok(v),
        CastTarget::Class(c)
            if instance_of(prog, v, first_class, prog.classes.len() as u32, *c) =>
        {
            Ok(v)
        }
        CastTarget::Prim(p) => {
            let ValueKind::Prim(k) = kind else {
                return Err(fail());
            };
            let want = prim_index(*p);
            // SAFETY: a boxed primitive holds its value after the header.
            let raw = unsafe { field::<u64>(v, 8) };
            if k == want {
                Ok(raw)
            } else if k == 5 || want == 5 {
                Err(fail())
            } else {
                Ok(from_f64(want, to_f64(k, raw)))
            }
        }
        CastTarget::OrNull(_) if v == 0 => Ok(0),
        CastTarget::OrNull(inner) => {
            // SAFETY: as above.
            let raw = unsafe { checked_cast(heap, prog, first_class, v, inner) }?;
            match **inner {
                CastTarget::Prim(p) if kind != ValueKind::Prim(prim_index(p)) => {
                    Ok(heap.alloc_prim(prim_index(p), raw))
                }
                _ => Ok(v),
            }
        }
        _ => Err(fail()),
    }
}

/// `obj.name` on an `any` value: fields of class instances, `length` of
/// strings and arrays, otherwise `null`.
///
/// # Safety
///
/// `obj` must be 0 or a live object of `heap`.
pub(crate) unsafe fn dyn_get(
    heap: &mut Heap,
    prog: &Program,
    first_class: u32,
    obj: Raw,
    name: &str,
) -> Result<Raw, RuntimeError> {
    // SAFETY: guaranteed by the caller.
    let kind = unsafe { heap.kind_of(obj) };
    let number = |heap: &mut Heap, x: f64| heap.alloc_prim(0, x.to_bits());
    match kind {
        ValueKind::Null => Err(RuntimeError::new(
            ErrorKind::TypeError,
            format!("cannot read property `{name}` of null"),
        )),
        // SAFETY: strings and arrays of the heap.
        ValueKind::Str if name == "length" => {
            let n = unsafe { str_ref(obj) }.len();
            Ok(number(heap, n as f64))
        }
        ValueKind::Array if name == "length" => {
            let n = unsafe { array_len(obj) };
            Ok(number(heap, n as f64))
        }
        ValueKind::Object(t) if t >= first_class && t - first_class < prog.classes.len() as u32 => {
            let class = &prog.classes[(t - first_class) as usize];
            let Some((_, off, elem, _)) = class.fields.iter().find(|f| f.0 == name) else {
                return Ok(0);
            };
            let off = *off as u16;
            // SAFETY: the class layout has this field.
            unsafe {
                Ok(match elem {
                    ElemKind::U8 => heap.alloc_prim(4, field::<u8>(obj, off) as Raw),
                    ElemKind::Bool => heap.alloc_prim(5, field::<u8>(obj, off) as Raw),
                    ElemKind::I32 => heap.alloc_prim(2, field::<u32>(obj, off) as Raw),
                    ElemKind::F32 => heap.alloc_prim(1, field::<u32>(obj, off) as Raw),
                    ElemKind::I64 => heap.alloc_prim(3, field::<u64>(obj, off)),
                    ElemKind::F64 => heap.alloc_prim(0, field::<u64>(obj, off)),
                    ElemKind::Ref | ElemKind::NullableRef => field::<u64>(obj, off),
                })
            }
        }
        _ => Ok(0),
    }
}

/// `a + b` on `any` values: concatenation when either is a string,
/// otherwise numeric addition (`null` is 0, `true` is 1, objects are NaN).
///
/// # Safety
///
/// Both must be 0 or live objects of `heap`.
pub(crate) unsafe fn dyn_add(heap: &mut Heap, a: Raw, b: Raw) -> Raw {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let (ka, kb) = (heap.kind_of(a), heap.kind_of(b));
        if ka == ValueKind::Str || kb == ValueKind::Str {
            let text = union_to_string(heap, a) + &union_to_string(heap, b);
            return heap.alloc_str(text);
        }
        let number = |k: ValueKind, v: Raw| match k {
            ValueKind::Null => 0.0,
            ValueKind::Prim(p) => to_f64(p, field::<u64>(v, 8)),
            _ => f64::NAN,
        };
        let x = number(ka, a) + number(kb, b);
        heap.alloc_prim(0, x.to_bits())
    }
}

/// `obj.name = v` on an `any` object: a declared field of a class
/// instance, with the value converted to the field's type.
///
/// # Safety
///
/// `obj` and `v` must be 0 or live objects of `heap`.
pub(crate) unsafe fn dyn_set(
    heap: &mut Heap,
    prog: &Program,
    first_class: u32,
    obj: Raw,
    name: &str,
    v: Raw,
) -> Result<(), RuntimeError> {
    // SAFETY: guaranteed by the caller.
    let kind = unsafe { heap.kind_of(obj) };
    let type_error = |m: String| Err(RuntimeError::new(ErrorKind::TypeError, m));
    let ValueKind::Object(t) = kind else {
        return type_error(format!(
            "cannot set property `{name}` of {}",
            describe(kind)
        ));
    };
    if t < first_class || t - first_class >= prog.classes.len() as u32 {
        return type_error(format!(
            "cannot set property `{name}` of {}",
            describe(kind)
        ));
    }
    let class = &prog.classes[(t - first_class) as usize];
    let Some((_, off, elem, cast)) = class.fields.iter().find(|f| f.0 == name) else {
        return type_error(format!(
            "cannot add property `{name}` to an object of class `{}`",
            class.name
        ));
    };
    let raw = match cast {
        DynParam::Any => v,
        // SAFETY: as above.
        DynParam::Cast(i) => {
            unsafe { checked_cast(heap, prog, first_class, v, &prog.casts[*i as usize]) }?
        }
        DynParam::Unsupported => {
            return type_error(format!("field `{name}` cannot be set through `any`"))
        }
    };
    let off = *off as u16;
    // SAFETY: the class layout has this field.
    unsafe {
        match elem {
            ElemKind::U8 | ElemKind::Bool => crate::set_field::<u8>(obj, off, raw as u8),
            ElemKind::I32 | ElemKind::F32 => crate::set_field::<u32>(obj, off, raw as u32),
            _ => crate::set_field::<u64>(obj, off, raw),
        }
    }
    Ok(())
}

pub(crate) fn describe_kind(kind: ValueKind) -> &'static str {
    describe(kind)
}
