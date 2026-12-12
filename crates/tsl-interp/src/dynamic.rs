//! Operations on `any` values (design doc 3.9): checked conversions to
//! static types, property reads by name, and `+`.
//!
//! An `any` value has the representation of a union value: null, a string,
//! an array, an object, or a boxed primitive.

use tsl_bytecode::Program;
use tsl_mir::{CastTarget, DynParam, ElemKind};
use tsl_runtime::{
    array_get, array_len, array_prim, array_set, is_nullish, num, str_len, str_ref, ErrorKind,
    Heap, Raw, RuntimeError, ValueKind, NULL, PRIM_REF, UNDEFINED,
};

use crate::{field, instance_of, prim_index, union_to_str, union_to_string};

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
pub(crate) fn from_f64(kind: u8, x: f64) -> Raw {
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
        ValueKind::Undefined => "undefined",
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
        CastTarget::Undefined => "undefined".into(),
        CastTarget::Class(c) => prog.classes[*c as usize].name.clone(),
        CastTarget::OrNullish {
            inner,
            null,
            undefined,
        } => {
            let mut s = target_name(prog, inner);
            if *null {
                s.push_str(" | null");
            }
            if *undefined {
                s.push_str(" | undefined");
            }
            s
        }
        CastTarget::Array(None) => "any[]".into(),
        CastTarget::Iface(_, name) => name.clone(),
        CastTarget::Array(Some(e)) => match **e {
            CastTarget::OrNullish { .. } => format!("({})[]", target_name(prog, e)),
            _ => format!("{}[]", target_name(prog, e)),
        },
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
        CastTarget::Null if v == NULL => Ok(v),
        CastTarget::Undefined if v == UNDEFINED => Ok(v),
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
        CastTarget::Array(elem) if kind == ValueKind::Array => {
            // SAFETY: an array of the heap.
            let tag = unsafe { array_prim(v) };
            let ok = match elem.as_deref() {
                None => tag == PRIM_REF,
                Some(CastTarget::Prim(p)) => tag == prim_index(*p),
                Some(t) => {
                    tag == PRIM_REF
                        && (0..unsafe { array_len(v) } as i64).all(|i| {
                            // SAFETY: `i` is in bounds; elements are 0 or
                            // live objects.
                            let x = unsafe { array_get(v, i) }.unwrap_or(0);
                            (unsafe { checked_cast(heap, prog, first_class, x, t) }) == Ok(x)
                        })
                }
            };
            if ok {
                Ok(v)
            } else {
                Err(fail())
            }
        }
        CastTarget::Iface(i, _)
            if matches!(kind, ValueKind::Object(_))
                && crate::itable(prog, v, first_class, *i as u16).is_some() =>
        {
            Ok(v)
        }
        CastTarget::OrNullish { null: true, .. } if v == NULL => Ok(v),
        CastTarget::OrNullish {
            undefined: true, ..
        } if v == UNDEFINED => Ok(v),
        CastTarget::OrNullish { inner, .. } => {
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

/// Inline cache keys of dynamic objects have this bit set (class type ids
/// do not).
const DYN_KEY: u32 = 1 << 31;

/// The slot of `name` in dynamic object `obj`, through cache `ic`.
///
/// # Safety
///
/// `obj` must be a live dynamic object.
unsafe fn dyn_slot(heap: &mut Heap, obj: Raw, name: &str, ic: u32) -> Option<u32> {
    // SAFETY: guaranteed by the caller.
    let shape = unsafe { tsl_runtime::dyn_shape(obj) };
    let key = DYN_KEY | shape;
    if let Some(&[k, slot]) = heap.ics.get(ic as usize) {
        if k == key {
            return Some(slot);
        }
    }
    let slot = heap.shapes().slot(shape, name)?;
    if let Some(entry) = heap.ics.get_mut(ic as usize) {
        *entry = [key, slot];
    }
    Some(slot)
}

/// The index of field `name` in class `class` (type id `t`), through
/// cache `ic`.
fn class_field(
    heap: &mut Heap,
    class: &tsl_bytecode::Class,
    t: u32,
    name: &str,
    ic: u32,
) -> Option<usize> {
    if let Some(&[k, i]) = heap.ics.get(ic as usize) {
        if k == t {
            return Some(i as usize);
        }
    }
    let i = class.fields.iter().position(|f| f.0 == name)?;
    if let Some(entry) = heap.ics.get_mut(ic as usize) {
        *entry = [t, i as u32];
    }
    Some(i)
}

/// A dynamic object literal.
pub(crate) fn dyn_new(heap: &mut Heap, keys: &[&str], values: &[Raw]) -> Raw {
    heap.alloc_dyn(keys, values)
}

/// `delete obj.name`: removes a property of a dynamic object.
///
/// # Safety
///
/// `obj` must be 0 or a live object of `heap`.
pub(crate) unsafe fn dyn_delete(
    heap: &mut Heap,
    obj: Raw,
    name: &str,
) -> Result<bool, RuntimeError> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let kind = heap.kind_of(obj);
        if is_nullish(obj) || !heap.is_dyn(obj) {
            return Err(RuntimeError::new(
                ErrorKind::TypeError,
                format!("cannot delete property `{name}` of {}", describe(kind)),
            ));
        }
        let shape = tsl_runtime::dyn_shape(obj);
        let Some(removed) = heap.shapes().slot(shape, name) else {
            return Ok(true);
        };
        let new_shape = heap.shapes().without(shape, name);
        let old = tsl_runtime::dyn_slots(obj);
        let values: Vec<Raw> = (0..array_len(old) as i64)
            .filter(|i| *i != removed as i64)
            .map(|i| array_get(old, i).unwrap_or(0))
            .collect();
        let layout = tsl_runtime::ElemLayout {
            size: 8,
            is_ref: true,
            prim: PRIM_REF,
        };
        let slots = heap.alloc_array(layout, values.len() as u32);
        for (i, v) in values.iter().enumerate() {
            array_set(slots, i as i64, *v);
        }
        heap.set_dyn_shaded(obj, new_shape, slots);
        Ok(true)
    }
}

/// No inline cache (property names known only at run time).
const NO_IC: u32 = u32::MAX;

/// `obj.name` on an `any` value: properties of dynamic objects, fields of
/// class instances, `length` of strings and arrays, otherwise `null`.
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
    ic: u32,
) -> Result<Raw, RuntimeError> {
    // SAFETY: guaranteed by the caller.
    let kind = unsafe { heap.kind_of(obj) };
    // SAFETY: as above.
    if !is_nullish(obj) && unsafe { heap.is_dyn(obj) } {
        // SAFETY: a dynamic object.
        return Ok(match unsafe { dyn_slot(heap, obj, name, ic) } {
            Some(slot) => {
                unsafe { array_get(tsl_runtime::dyn_slots(obj), slot as i64) }.unwrap_or(0)
            }
            None => 0,
        });
    }
    if !is_nullish(obj) && unsafe { heap.is_dict(obj) } {
        // SAFETY: a dictionary object.
        return Ok(unsafe {
            match tsl_runtime::dict_get(obj, tsl_runtime::StrBuilder::from(name).units()) {
                Some(v) => match tsl_runtime::dict_value_prim(obj) {
                    PRIM_REF => v,
                    tag => heap.alloc_prim(tag, v),
                },
                None => 0,
            }
        });
    }
    let number = |heap: &mut Heap, x: f64| heap.alloc_prim(0, x.to_bits());
    match kind {
        ValueKind::Undefined | ValueKind::Null => Err(RuntimeError::new(
            ErrorKind::TypeError,
            format!("cannot read property `{name}` of {}", describe(kind)),
        )),
        // SAFETY: strings and arrays of the heap.
        ValueKind::Str if name == "length" => {
            let n = unsafe { str_len(obj) };
            Ok(number(heap, n as f64))
        }
        ValueKind::Array if name == "length" => {
            let n = unsafe { array_len(obj) };
            Ok(number(heap, n as f64))
        }
        ValueKind::Object(t) if t >= first_class && t - first_class < prog.classes.len() as u32 => {
            let class = &prog.classes[(t - first_class) as usize];
            if let Some(rest) = class.name.strip_prefix("#class:") {
                if name == "name" {
                    let short = rest.rsplit('.').next().unwrap_or(rest);
                    return Ok(heap.alloc_str(short));
                }
            }
            let Some(i) = class_field(heap, class, t, name, ic) else {
                return Ok(0);
            };
            let (_, off, elem, _) = &class.fields[i];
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
                    ElemKind::Ref | ElemKind::NullableRef => tsl_runtime::read_ref_field(obj, off),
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
pub(crate) unsafe fn dyn_add(heap: &mut Heap, a: Raw, b: Raw) -> Result<Raw, RuntimeError> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let (ka, kb) = (heap.kind_of(a), heap.kind_of(b));
        if ka == ValueKind::Str || kb == ValueKind::Str {
            let (sa, sb) = (union_to_str(heap, a), union_to_str(heap, b));
            return heap.str_concat(sa, sb);
        }
        let number = |k: ValueKind, v: Raw| match k {
            ValueKind::Null => 0.0,
            ValueKind::Undefined => f64::NAN,
            ValueKind::Prim(p) => to_f64(p, field::<u64>(v, 8)),
            _ => f64::NAN,
        };
        let x = number(ka, a) + number(kb, b);
        Ok(heap.alloc_prim(0, x.to_bits()))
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
    ic: u32,
) -> Result<(), RuntimeError> {
    // SAFETY: guaranteed by the caller.
    let kind = unsafe { heap.kind_of(obj) };
    let type_error = |m: String| Err(RuntimeError::new(ErrorKind::TypeError, m));
    // SAFETY: as above.
    if !is_nullish(obj) && unsafe { heap.is_dyn(obj) } {
        // SAFETY: a dynamic object; its slots array holds references.
        unsafe {
            let slots = tsl_runtime::dyn_slots(obj);
            match dyn_slot(heap, obj, name, ic) {
                Some(slot) => {
                    heap.array_set_shaded(slots, slot as i64, v);
                }
                None => {
                    let shape = heap.shapes().add(tsl_runtime::dyn_shape(obj), name);
                    heap.array_push(slots, v);
                    heap.set_dyn_shaded(obj, shape, slots);
                }
            }
        }
        return Ok(());
    }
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
    let Some(i) = class_field(heap, class, t, name, ic) else {
        return type_error(format!(
            "cannot add property `{name}` to an object of class `{}`",
            class.name
        ));
    };
    let (_, off, elem, cast) = &class.fields[i];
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
            ElemKind::I64 | ElemKind::F64 => crate::set_field::<u64>(obj, off, raw),
            ElemKind::Ref | ElemKind::NullableRef => {
                heap.write_barrier(obj, raw);
                tsl_runtime::write_ref_field(obj, off, raw);
            }
        }
    }
    Ok(())
}

pub(crate) fn describe_kind(kind: ValueKind) -> &'static str {
    describe(kind)
}

/// A number (an `any` value) as an index.
///
/// # Safety
///
/// `i` must be 0 or a live object of `heap`.
unsafe fn index_of(heap: &mut Heap, prog: &Program, fc: u32, i: Raw) -> Result<i64, RuntimeError> {
    let target = CastTarget::Prim(tsl_mir::PrimKind::F64);
    // SAFETY: guaranteed by the caller.
    let x = f64::from_bits(unsafe { checked_cast(heap, prog, fc, i, &target) }?);
    if x.fract() != 0.0 || !(i32::MIN as f64..=i32::MAX as f64).contains(&x) {
        return Err(RuntimeError::range(format!(
            "index {} is not a valid integer index",
            num::f64_to_string(x)
        )));
    }
    Ok(x as i64)
}

fn kind_of_tag(tag: u8) -> tsl_mir::PrimKind {
    use tsl_mir::PrimKind as P;
    match tag {
        0 => P::F64,
        1 => P::F32,
        2 => P::I32,
        3 => P::I64,
        4 => P::U8,
        _ => P::Bool,
    }
}

/// `obj[i]` on `any` values: elements of arrays (boxed when primitive);
/// with a string `i`, the property of that name.
///
/// # Safety
///
/// `obj` and `i` must be 0 or live objects of `heap`.
pub(crate) unsafe fn dyn_index(
    heap: &mut Heap,
    prog: &Program,
    first_class: u32,
    obj: Raw,
    i: Raw,
) -> Result<Raw, RuntimeError> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        // `obj["name"]`: a property, as `obj.name`.
        if heap.kind_of(i) == ValueKind::Str {
            let name = str_ref(i);
            return dyn_get(heap, prog, first_class, obj, &name, NO_IC);
        }
        let kind = heap.kind_of(obj);
        if kind != ValueKind::Array {
            return Err(RuntimeError::new(
                ErrorKind::TypeError,
                format!("{} cannot be indexed through `any`", describe(kind)),
            ));
        }
        let index = index_of(heap, prog, first_class, i)?;
        let Some(raw) = array_get(obj, index) else {
            return Err(crate::array_index_error(obj, index));
        };
        Ok(match array_prim(obj) {
            PRIM_REF => raw,
            tag => heap.alloc_prim(tag, raw),
        })
    }
}

/// `obj[i] = v` on `any` values: elements of arrays of primitives (the
/// value converted to the element type); writing at the length appends.
/// With a string `i`, the property of that name.
///
/// # Safety
///
/// All must be 0 or live objects of `heap`.
pub(crate) unsafe fn dyn_set_index(
    heap: &mut Heap,
    prog: &Program,
    first_class: u32,
    obj: Raw,
    i: Raw,
    v: Raw,
) -> Result<(), RuntimeError> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        if heap.kind_of(i) == ValueKind::Str {
            let name = str_ref(i);
            return dyn_set(heap, prog, first_class, obj, &name, v, NO_IC);
        }
        let kind = heap.kind_of(obj);
        if kind != ValueKind::Array {
            return Err(RuntimeError::new(
                ErrorKind::TypeError,
                format!("{} cannot be indexed through `any`", describe(kind)),
            ));
        }
        let tag = array_prim(obj);
        if tag == PRIM_REF {
            return Err(RuntimeError::new(
                ErrorKind::TypeError,
                "elements of an array of references cannot be set through `any`",
            ));
        }
        let index = index_of(heap, prog, first_class, i)?;
        let raw = checked_cast(
            heap,
            prog,
            first_class,
            v,
            &CastTarget::Prim(kind_of_tag(tag)),
        )?;
        if !heap.array_set_shaded(obj, index, raw) {
            if index == array_len(obj) as i64 {
                heap.array_push(obj, raw);
            } else {
                return Err(crate::array_index_error(obj, index));
            }
        }
        Ok(())
    }
}

/// A dictionary literal: `keys` are string values.
pub(crate) fn dict_new(
    heap: &mut Heap,
    layout: tsl_runtime::ElemLayout,
    keys: &[Raw],
    values: &[Raw],
) -> Raw {
    let d = heap.alloc_dict(layout);
    for (k, v) in keys.iter().zip(values) {
        // SAFETY: a new dictionary; `k` is a live string; `v` a value of
        // the value type.
        unsafe { heap.dict_set(d, *k, *v) };
    }
    d
}

/// `d[key]` as a union value: the value (boxed when primitive) or `null`.
///
/// # Safety
///
/// `d` must be a live dictionary and `key` a live string.
pub(crate) unsafe fn dict_get(heap: &mut Heap, d: Raw, key: Raw) -> Raw {
    // SAFETY: guaranteed by the caller.
    unsafe {
        match tsl_runtime::dict_get(d, heap.units(key)) {
            None => 0,
            Some(v) => match tsl_runtime::dict_value_prim(d) {
                PRIM_REF => v,
                tag => heap.alloc_prim(tag, v),
            },
        }
    }
}

/// `d[key] = v`.
///
/// # Safety
///
/// `d` must be a live dictionary, `key` a live string and `v` a value of
/// the value type.
pub(crate) unsafe fn dict_set(heap: &mut Heap, d: Raw, key: Raw, v: Raw) {
    // SAFETY: guaranteed by the caller.
    unsafe { heap.dict_set(d, key, v) }
}

/// A thrown value as an error object: `Error` instances as they are, other
/// values wrapped in an `Error` with their string form as the message.
///
/// # Safety
///
/// `v` must be 0 or a live object of `heap`.
pub(crate) unsafe fn to_error(
    heap: &mut Heap,
    prog: &Program,
    class_types: &[tsl_runtime::GcTypeId],
    first_class: u32,
    v: Raw,
) -> Raw {
    let info = prog.errors.as_ref().expect("error classes");
    if instance_of(prog, v, first_class, prog.classes.len() as u32, info.error) {
        return v;
    }
    // SAFETY: guaranteed by the caller.
    let message = unsafe { union_to_string(heap, v) };
    let err = RuntimeError::new(ErrorKind::Error, message);
    crate::make_error(heap, prog, class_types, info, &err)
}
