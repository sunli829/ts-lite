//! Operations on `any` values (design doc 3.9): checked conversions to
//! static types and property reads by name or index.
//!
//! An `any` value has the representation of a union value: null, a string,
//! an array, an object, or a boxed primitive.

use tsl_bytecode::Program;
use tsl_mir::{CastTarget, ClassKind, ElemKind, PrimKind};
use tsl_runtime::{
    array_get, array_len, array_prim, is_nullish, num, str_len, str_ref, ErrorKind, Heap, Raw,
    RuntimeError, ValueKind, NULL, PRIM_REF, UNDEFINED,
};

use crate::{field, instance_of, BOOL_TAG, F64_TAG};

/// A primitive's value as a number.
pub(crate) fn to_f64(kind: u8, raw: Raw) -> f64 {
    match PrimKind::ALL[kind as usize] {
        PrimKind::F64 => f64::from_bits(raw),
        PrimKind::F32 => f32::from_bits(raw as u32) as f64,
        PrimKind::I32 => raw as u32 as i32 as f64,
        PrimKind::I64 => raw as i64 as f64,
        PrimKind::U8 => (raw & 0xff) as f64,
        PrimKind::Bool => (raw != 0) as i32 as f64,
    }
}

/// A number as a raw primitive of `kind` (with the explicit conversion
/// functions' semantics).
pub(crate) fn from_f64(kind: u8, x: f64) -> Raw {
    match PrimKind::ALL[kind as usize] {
        PrimKind::F64 => x.to_bits(),
        PrimKind::F32 => (x as f32).to_bits() as Raw,
        PrimKind::I32 => num::f64_to_i32(x) as u32 as Raw,
        PrimKind::I64 => num::f64_to_i64(x) as Raw,
        PrimKind::U8 | PrimKind::Bool => (num::f64_to_i32(x) & 0xff) as Raw,
    }
}

pub(crate) fn describe(kind: ValueKind) -> &'static str {
    match kind {
        ValueKind::Undefined => "undefined",
        ValueKind::Null => "null",
        ValueKind::Str => "a string",
        ValueKind::Array => "an array",
        ValueKind::Prim(BOOL_TAG) => "a boolean",
        ValueKind::Prim(_) => "a number",
        ValueKind::Object(_) => "an object",
    }
}

fn target_name(prog: &Program, t: &CastTarget) -> String {
    match t {
        CastTarget::Prim(p) => match p.tag() {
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
        CastTarget::Class(c) | CastTarget::Tuple { class: c, .. } => {
            prog.classes[*c as usize].name.clone()
        }
        CastTarget::Func { name, .. } => name.clone(),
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
        CastTarget::Dict(None) => "Record<string, any>".into(),
        CastTarget::Dict(Some(v)) => format!("Record<string, {}>", target_name(prog, v)),
        CastTarget::Iface(_, name) => name.clone(),
        CastTarget::Array(Some(e)) => match **e {
            CastTarget::OrNullish { .. } | CastTarget::Union(_) => {
                format!("({})[]", target_name(prog, e))
            }
            CastTarget::StrIn(ref v) if v.len() > 1 => format!("({})[]", target_name(prog, e)),
            _ => format!("{}[]", target_name(prog, e)),
        },
        CastTarget::StrIn(values) => values
            .iter()
            .map(|v| format!("{v:?}"))
            .collect::<Vec<_>>()
            .join(" | "),
        CastTarget::Union(members) => members
            .iter()
            .map(|m| target_name(prog, m))
            .collect::<Vec<_>>()
            .join(" | "),
        // (A recursive type's elements: named by the array of them.)
        CastTarget::Rec(_) => "...".into(),
    }
}

/// Checks the write of `v` at `index` of array `arr` through a site of
/// array type `ty` (`tsl_mir::Inst::ArrayStoreCheck`): when the array has
/// another type (a `Dog[]` used as an `Animal[]`), `v` must be a value of
/// its element type (of its element at `index` for a tuple), with the same
/// representation.
///
/// # Safety
///
/// `arr` must be a live array of `heap`, `v` 0 or a live object of it.
pub(crate) unsafe fn array_store_check(
    heap: &mut Heap,
    prog: &Program,
    first_class: u32,
    arr: Raw,
    index: i64,
    v: Raw,
    ty: u32,
) -> Result<(), RuntimeError> {
    // SAFETY: guaranteed by the caller.
    let tid = unsafe { tsl_runtime::type_id_of(arr) };
    if tid == tsl_runtime::ARRAY_TY || tid == heap.array_type_id(ty) {
        return Ok(());
    }
    let Some(k) = heap.array_type_index(tid) else {
        return Ok(());
    };
    let Some((elem, by_index)) = prog.array_checks.get(k as usize) else {
        return Ok(());
    };
    let check = usize::try_from(index)
        .ok()
        .and_then(|i| by_index.get(i).copied())
        .unwrap_or(*elem);
    let Some(t) = check else {
        return Ok(());
    };
    // SAFETY: as above.
    if unsafe { checked_cast(heap, prog, first_class, v, &prog.casts[t as usize]) } == Ok(v) {
        return Ok(());
    }
    // SAFETY: as above.
    let kind = unsafe { heap.kind_of(v) };
    let what = match kind {
        ValueKind::Object(t)
            if t >= first_class && ((t - first_class) as usize) < prog.classes.len() =>
        {
            let class = &prog.classes[(t - first_class) as usize];
            if class.kind == ClassKind::Plain {
                format!("a `{}`", class.name)
            } else {
                describe(kind).to_string()
            }
        }
        // SAFETY: a live string.
        ValueKind::Str => format!("{:?}", &*unsafe { tsl_runtime::str_ref(v) }),
        _ => describe(kind).to_string(),
    };
    let name = &prog.array_types[k as usize];
    let at = if by_index.is_empty() {
        String::new()
    } else {
        format!(" at index {index}")
    };
    Err(RuntimeError::new(
        ErrorKind::TypeError,
        format!(
            "cannot store {what} in a `{name}`{at} (used as `{}`)",
            prog.array_types[ty as usize]
        ),
    ))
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
    if tsl_runtime::is_nullish(v) {
        // Every slot but an integer one holds `undefined` and `null` (as
        // in JavaScript, where the conversion does nothing).
        match target {
            CastTarget::Prim(p) => {
                if let Some(m) = tsl_runtime::missing_value(p.tag(), v == NULL) {
                    return Ok(m);
                }
            }
            CastTarget::Str
            | CastTarget::Class(_)
            | CastTarget::Tuple { .. }
            | CastTarget::Array(_)
            | CastTarget::Dict(_)
            | CastTarget::Iface(..) => {
                return Ok(v);
            }
            _ => {}
        }
    }
    match target {
        // SAFETY: as above.
        CastTarget::Rec(i) => unsafe {
            checked_cast(heap, prog, first_class, v, &prog.casts[*i as usize])
        },
        CastTarget::Null if v == NULL => Ok(v),
        CastTarget::Undefined if v == UNDEFINED => Ok(v),
        CastTarget::Str if kind == ValueKind::Str => Ok(v),
        CastTarget::StrIn(values)
            if kind == ValueKind::Str && {
                // SAFETY: a live string.
                let s = unsafe { tsl_runtime::str_ref(v) };
                values.iter().any(|x| *x == *s)
            } =>
        {
            Ok(v)
        }
        CastTarget::Union(members) => {
            for m in members {
                // SAFETY: as above.
                if let Ok(raw) = unsafe { checked_cast(heap, prog, first_class, v, m) } {
                    return Ok(match m {
                        // (Primitives of a union are boxed.)
                        CastTarget::Prim(p) if kind != ValueKind::Prim(p.tag()) => {
                            heap.alloc_prim(p.tag(), raw)
                        }
                        CastTarget::Prim(_) => v,
                        _ => raw,
                    });
                }
            }
            Err(fail())
        }
        CastTarget::Class(c) | CastTarget::Tuple { class: c, .. }
            if instance_of(prog, v, first_class, prog.classes.len() as u32, *c) =>
        {
            Ok(v)
        }
        // An array (as from `JSON.parse`) converts into a new tuple object,
        // its elements converted (a missing one `undefined`).
        CastTarget::Tuple { class, elems } if kind == ValueKind::Array => {
            // SAFETY: a live array.
            let (len, tag) = unsafe { (array_len(v), array_prim(v)) };
            let mut values = Vec::with_capacity(elems.len());
            for (i, t) in elems.iter().enumerate() {
                let x = if (i as u32) < len {
                    // SAFETY: `i` is in bounds.
                    let x = unsafe { array_get(v, i as i64) }.unwrap_or(0);
                    if tag == PRIM_REF {
                        x
                    } else {
                        heap.alloc_prim(tag, x)
                    }
                } else {
                    UNDEFINED
                };
                values.push(match t {
                    None => x,
                    // SAFETY: `x` is 0 or a live object.
                    Some(t) => unsafe { checked_cast(heap, prog, first_class, x, t) }
                        .map_err(|_| fail())?,
                });
            }
            let meta = &prog.classes[*class as usize];
            let obj = heap.alloc_object(tsl_runtime::GcTypeId(first_class + class), meta.size);
            // SAFETY: a new object of the class; the offsets are inside it.
            unsafe {
                crate::init_fields(obj, &meta.init);
                for (i, y) in values.into_iter().enumerate() {
                    let name = i.to_string();
                    if let Some((_, off, ek, _)) = meta.fields.iter().find(|f| f.0 == name) {
                        crate::json::write_field(obj, *off, *ek, y);
                    }
                }
            }
            Ok(obj)
        }
        // A closure whose function is called as the target's are (the same
        // parameters' and result's machine types, or a prefix of the
        // parameters).
        CastTarget::Func { params, ret, .. } if matches!(kind, ValueKind::Object(t) if heap.is_closure_type(t)) =>
        {
            // SAFETY: a live closure.
            let f = &prog.funcs[unsafe { tsl_runtime::aux_of(v) } as usize];
            // (Fewer parameters, as in JavaScript: calls pass the rest,
            // which the callee does not read.)
            let same_params = !f.param_tys.is_empty()
                && f.param_tys.len() <= params.len() + 1
                && f.param_tys[1..] == params[..f.param_tys.len() - 1];
            if same_params && (ret.is_none() || f.ret == *ret) {
                Ok(v)
            } else {
                Err(fail())
            }
        }
        CastTarget::Prim(p) => {
            let ValueKind::Prim(k) = kind else {
                return Err(fail());
            };
            let want = p.tag();
            // SAFETY: a boxed primitive holds its value after the header.
            let raw = unsafe { field::<u64>(v, 8) };
            if k == want {
                Ok(raw)
            } else if k == BOOL_TAG || want == BOOL_TAG {
                Err(fail())
            } else {
                Ok(from_f64(want, to_f64(k, raw)))
            }
        }
        CastTarget::Array(elem) if kind == ValueKind::Array => {
            // SAFETY: an array of the heap.
            let tag = unsafe { array_prim(v) };
            match elem.as_deref() {
                None if tag == PRIM_REF => Ok(v),
                // An array of numbers (or booleans) as `any[]`: a new array
                // of the boxed elements.
                None => {
                    // SAFETY: a live array.
                    let n = unsafe { array_len(v) } as i64;
                    let mut items = Vec::with_capacity(n as usize);
                    for i in 0..n {
                        // SAFETY: `i` is in bounds.
                        let x = unsafe { array_get(v, i) }.unwrap_or(0);
                        items.push(heap.alloc_prim(tag, x));
                    }
                    let arr = heap.alloc_array(elem_layout(None), n as u32);
                    for (i, y) in items.into_iter().enumerate() {
                        // SAFETY: `arr` was just allocated with this length.
                        unsafe { tsl_runtime::array_set(arr, i as i64, y) };
                    }
                    Ok(arr)
                }
                Some(CastTarget::Prim(p)) if tag == p.tag() => Ok(v),
                // The elements of an `any[]` (boxed, or objects of another
                // representation, as from `JSON.parse`) convert into a new
                // array of the target's representation.
                Some(t) if tag == PRIM_REF => {
                    // SAFETY: a live array.
                    let n = unsafe { array_len(v) } as i64;
                    let mut items = Vec::with_capacity(n as usize);
                    let mut same = !matches!(t, CastTarget::Prim(_));
                    for i in 0..n {
                        // SAFETY: `i` is in bounds; elements are 0 or live
                        // objects.
                        let x = unsafe { array_get(v, i) }.unwrap_or(0);
                        // SAFETY: as above.
                        let y = unsafe { checked_cast(heap, prog, first_class, x, t) }
                            .map_err(|_| fail())?;
                        same &= y == x;
                        items.push(y);
                    }
                    if same {
                        return Ok(v);
                    }
                    let arr = heap.alloc_array(elem_layout(Some(t)), n as u32);
                    for (i, y) in items.into_iter().enumerate() {
                        // SAFETY: `arr` was just allocated with this length.
                        unsafe { tsl_runtime::array_set(arr, i as i64, y) };
                    }
                    Ok(arr)
                }
                _ => Err(fail()),
            }
        }
        // A dynamic object (as from `JSON.parse`) converts into a new
        // dictionary of its (enumerable data) properties.
        // SAFETY: an object of the heap.
        CastTarget::Dict(value) if unsafe { heap.is_dyn(v) } => {
            // SAFETY: a live dynamic object.
            let props = unsafe { heap.dyn_props(v, false) };
            let mut keys = Vec::with_capacity(props.len());
            let mut values = Vec::with_capacity(props.len());
            for (name, p) in props {
                if !matches!(p, tsl_runtime::DynProp::Data(_)) {
                    return Err(fail());
                }
                // SAFETY: as above.
                let x = unsafe { heap.dyn_slot_value(v, &name) }.unwrap_or(UNDEFINED);
                let y = match value.as_deref() {
                    None => x,
                    // SAFETY: `x` is 0 or a live object.
                    Some(t) => unsafe { checked_cast(heap, prog, first_class, x, t) }
                        .map_err(|_| fail())?,
                };
                keys.push(heap.alloc_str(&name));
                values.push(y);
            }
            Ok(dict_new(
                heap,
                elem_layout(value.as_deref()),
                &keys,
                &values,
            ))
        }
        // SAFETY: an object of the heap.
        CastTarget::Dict(value) if unsafe { heap.is_dict(v) } => {
            // SAFETY: a live dictionary; its arrays are live.
            let (keys, values) = unsafe { tsl_runtime::dict_entries(v) };
            let tag = unsafe { array_prim(values) };
            let ok = match value.as_deref() {
                None => tag == PRIM_REF,
                Some(CastTarget::Prim(p)) => tag == p.tag(),
                Some(t) => {
                    tag == PRIM_REF
                        && (0..unsafe { array_len(values) } as i64).all(|i| {
                            // SAFETY: `i` is in bounds of both arrays;
                            // elements are 0 or live objects.
                            if unsafe { array_get(keys, i) }.unwrap_or(0) == 0 {
                                return true;
                            }
                            let x = unsafe { array_get(values, i) }.unwrap_or(0);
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
        // An object literal (of an object type converted to an interface
        // with a dictionary property, read by name) converts into a new
        // dictionary of its properties.
        CastTarget::Dict(value)
            if matches!(kind, ValueKind::Object(t)
                if t >= first_class
                    && ((t - first_class) as usize) < prog.classes.len()
                    && prog.classes[(t - first_class) as usize].kind
                        == ClassKind::ObjectLiteral) =>
        {
            let ValueKind::Object(t) = kind else {
                unreachable!()
            };
            let class = &prog.classes[(t - first_class) as usize];
            let mut keys = Vec::with_capacity(class.fields.len());
            let mut values = Vec::with_capacity(class.fields.len());
            for (name, ..) in &class.fields {
                if name.contains('#') {
                    continue;
                }
                // SAFETY: a live object of the heap.
                let x = unsafe { dyn_get(heap, prog, first_class, v, name, u32::MAX) }?;
                let y = match value.as_deref() {
                    None => x,
                    // SAFETY: `x` is 0 or a live object.
                    Some(t) => unsafe { checked_cast(heap, prog, first_class, x, t) }
                        .map_err(|_| fail())?,
                };
                keys.push(heap.alloc_str(name));
                values.push(y);
            }
            Ok(dict_new(
                heap,
                elem_layout(value.as_deref()),
                &keys,
                &values,
            ))
        }
        CastTarget::Iface(i, _)
            if matches!(
                kind,
                ValueKind::Object(_) | ValueKind::Str | ValueKind::Array
            ) && crate::itable(prog, heap, v, first_class, *i as u16).is_some() =>
        {
            Ok(v)
        }
        // An open interface (design doc 11.17): any object, its properties
        // read by name and checked when read.
        CastTarget::Iface(i, _)
            if matches!(kind, ValueKind::Object(_))
                && prog.ifaces.get(*i as usize).is_some_and(|m| m.open) =>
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
                CastTarget::Prim(p) if kind != ValueKind::Prim(p.tag()) => {
                    Ok(heap.alloc_prim(p.tag(), raw))
                }
                CastTarget::Prim(_) => Ok(v),
                // (A new object when converted.)
                _ => Ok(raw),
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

/// Field `name` of class `class` (type id `t`), through cache `ic`: as
/// inline caches keep it, its place (see `tsl_runtime::native::field_code`)
/// and above that its primitive's tag.
fn class_field(
    heap: &mut Heap,
    class: &tsl_bytecode::Class,
    t: u32,
    name: &str,
    ic: u32,
) -> Option<u32> {
    if let Some(&[k, at]) = heap.ics.get(ic as usize) {
        if k == t {
            return Some(at);
        }
    }
    let (_, off, elem, _) = class.fields.iter().find(|f| f.0 == name)?;
    let code = tsl_runtime::native::field_code(*off as u16, elem.size(), elem.is_ref());
    let at = (elem.prim_tag() as u32) << 24 | code;
    if let Some(entry) = heap.ics.get_mut(ic as usize) {
        *entry = [t, at];
    }
    Some(at)
}

/// The field at `at` (see [`class_field`]) of `obj`, as an `any` value.
///
/// # Safety
///
/// `obj` must be a live object of a class with that field.
unsafe fn read_class_field(heap: &mut Heap, obj: Raw, at: u32) -> Raw {
    let (tag, off) = ((at >> 24) as u8, at as u16);
    // SAFETY: guaranteed by the caller.
    unsafe {
        match at >> 16 & 0xff {
            1 => heap.alloc_prim(tag, field::<u8>(obj, off) as Raw),
            4 => heap.alloc_prim(tag, field::<u32>(obj, off) as Raw),
            8 => heap.alloc_prim(tag, field::<u64>(obj, off)),
            _ => tsl_runtime::read_ref_field(obj, off),
        }
    }
}

/// Property `name` of `obj` through cache `ic`, when it is a field of its
/// class or a data property of a dynamic object: what most reads find.
///
/// # Safety
///
/// `obj` must be 0 or a live object of `heap`.
pub(crate) unsafe fn dyn_get_field(
    heap: &mut Heap,
    prog: &Program,
    first_class: u32,
    obj: Raw,
    name: &str,
    ic: u32,
) -> Option<Raw> {
    if is_nullish(obj) {
        return None;
    }
    // SAFETY: guaranteed by the caller.
    unsafe {
        if heap.is_dyn(obj) {
            let slot = dyn_slot(heap, obj, name, ic)?;
            return array_get(tsl_runtime::dyn_slots(obj), slot as i64);
        }
        let t = tsl_runtime::type_id_of(obj);
        let class = prog.classes.get(t.checked_sub(first_class)? as usize)?;
        let at = class_field(heap, class, t, name, ic)?;
        Some(read_class_field(heap, obj, at))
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
    let number = |heap: &mut Heap, x: f64| heap.alloc_prim(F64_TAG, x.to_bits());
    match kind {
        ValueKind::Undefined | ValueKind::Null => Err(RuntimeError::new(
            ErrorKind::TypeError,
            format!(
                "Cannot read properties of {} (reading '{name}')",
                describe(kind)
            ),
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
            if let Some(rest) = class
                .name
                .strip_prefix("#class:")
                .filter(|_| class.kind == ClassKind::ClassValue)
            {
                if name == "name" {
                    let short = rest.rsplit('.').next().unwrap_or(rest);
                    return Ok(heap.alloc_str(short));
                }
            }
            let Some(at) = class_field(heap, class, t, name, ic) else {
                // SAFETY: a live object.
                return Ok(unsafe { ext_data(heap, obj, name) }.unwrap_or(0));
            };
            // SAFETY: a field of the object's class.
            Ok(unsafe { read_class_field(heap, obj, at) })
        }
        // SAFETY: a live object.
        ValueKind::Object(_) | ValueKind::Array => {
            Ok(unsafe { ext_data(heap, obj, name) }.unwrap_or(0))
        }
        _ => Ok(0),
    }
}

/// Data property `name` of the dynamic area of `obj` (design doc 11.17),
/// if it has one (an accessor property is not data: see `dyn_prop`).
///
/// # Safety
///
/// `obj` must be a live object of `heap`.
pub(crate) unsafe fn ext_data(heap: &Heap, obj: Raw, name: &str) -> Option<Raw> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let d = heap.ext_area(obj)?;
        heap.dyn_slot_value(d, name)
    }
}

/// What remains to do for `dyn_set`: nothing, or calling a setter.
pub(crate) enum SetOutcome {
    Done,
    /// A setter function (a closure taking the value).
    Setter(Raw),
    /// A setter method of the object's class (`set#name`).
    Method(String),
}

/// `obj.name = value` on an `any` value: a field of a class instance by
/// name (the value checked and converted to the field's type), a property
/// of a dynamic object or of the object's dynamic area (design doc 11.17),
/// an entry of a dictionary; strings and primitives cannot have
/// properties.
///
/// # Safety
///
/// `obj` and `value` must be 0 or live objects of `heap`.
pub(crate) unsafe fn dyn_set(
    heap: &mut Heap,
    prog: &Program,
    first_class: u32,
    obj: Raw,
    name: &str,
    value: Raw,
) -> Result<SetOutcome, RuntimeError> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let kind = heap.kind_of(obj);
        let type_error = |m: String| Err(RuntimeError::new(ErrorKind::TypeError, m));
        match kind {
            ValueKind::Undefined | ValueKind::Null | ValueKind::Str | ValueKind::Prim(_) => {
                return type_error(format!(
                    "cannot set property `{name}` of {}",
                    describe(kind)
                ));
            }
            _ => {}
        }
        if heap.is_dict(obj) {
            let key = heap.alloc_str(name);
            let v = match tsl_runtime::dict_value_prim(obj) {
                PRIM_REF => value,
                tag => checked_cast(
                    heap,
                    prog,
                    first_class,
                    value,
                    &CastTarget::Prim(PrimKind::ALL[tag as usize]),
                )?,
            };
            heap.dict_set(obj, key, v);
            return Ok(SetOutcome::Done);
        }
        let area = if heap.is_dyn(obj) {
            obj
        } else {
            if let ValueKind::Object(t) = kind {
                if t >= first_class && t - first_class < prog.classes.len() as u32 {
                    let class = &prog.classes[(t - first_class) as usize];
                    // (Not a method's function: what the object was made
                    // with, as `tsl_mir::resolve_flows` relies on.)
                    let own = |f: &&(String, u32, ElemKind, tsl_mir::DynParam)| {
                        f.0 == name && !tsl_mir::is_method_field(name)
                    };
                    if let Some((_, off, elem, param)) = class.fields.iter().find(own) {
                        let raw = match param {
                            tsl_mir::DynParam::Any => value,
                            tsl_mir::DynParam::Cast(i) => checked_cast(
                                heap,
                                prog,
                                first_class,
                                value,
                                &prog.casts[*i as usize],
                            )?,
                            tsl_mir::DynParam::Unsupported => {
                                return type_error(format!(
                                    "field `{name}` of class `{}` cannot be set by reflection",
                                    class.name
                                ));
                            }
                        };
                        let off = *off as u16;
                        match elem {
                            ElemKind::U8 | ElemKind::Bool => {
                                crate::set_field::<u8>(obj, off, raw as u8)
                            }
                            ElemKind::I32 | ElemKind::F32 => {
                                crate::set_field::<u32>(obj, off, raw as u32)
                            }
                            ElemKind::I64 | ElemKind::F64 => crate::set_field::<u64>(obj, off, raw),
                            ElemKind::Ref | ElemKind::NullableRef => {
                                heap.write_barrier(obj, raw);
                                tsl_runtime::write_ref_field(obj, off, raw);
                            }
                        }
                        return Ok(SetOutcome::Done);
                    }
                    let setter = format!("set#{name}");
                    if class.methods.iter().any(|m| m.0 == setter) {
                        return Ok(SetOutcome::Method(setter));
                    }
                }
            }
            match heap.ext_area_or_new(obj) {
                Some(d) => d,
                None => {
                    return type_error(format!(
                        "cannot set property `{name}` of {}",
                        describe(kind)
                    ))
                }
            }
        };
        let shape = tsl_runtime::dyn_shape(area);
        match heap.shapes().prop(shape, name) {
            Some(tsl_runtime::DynProp::Accessor { set: Some(s), .. }) => {
                let f = array_get(tsl_runtime::dyn_slots(area), s as i64).unwrap_or(0);
                Ok(SetOutcome::Setter(f))
            }
            Some(tsl_runtime::DynProp::Accessor { set: None, .. }) => type_error(format!(
                "cannot set property `{name}`, which has only a getter"
            )),
            _ => {
                heap.dyn_put(area, name, value)?;
                Ok(SetOutcome::Done)
            }
        }
    }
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
                format!("{} cannot be indexed by reflection", describe(kind)),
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

/// A dictionary literal: `keys` are string values.
/// The element layout of an array (or dictionary) of `elem` values (any
/// value for `None`).
/// The element layout of an `any[]`.
pub(crate) fn any_elem_layout() -> tsl_runtime::ElemLayout {
    elem_layout(None)
}

fn elem_layout(elem: Option<&CastTarget>) -> tsl_runtime::ElemLayout {
    match elem {
        Some(CastTarget::Prim(p)) => {
            let size = match p {
                PrimKind::U8 | PrimKind::Bool => 1,
                PrimKind::I32 | PrimKind::F32 => 4,
                PrimKind::I64 | PrimKind::F64 => 8,
            };
            tsl_runtime::ElemLayout {
                size,
                is_ref: false,
                prim: p.tag(),
            }
        }
        _ => tsl_runtime::ElemLayout {
            size: 8,
            is_ref: true,
            prim: PRIM_REF,
        },
    }
}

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
