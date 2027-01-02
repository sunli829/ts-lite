//! Helpers for `any`: members, elements and calls by name.

use super::{calls::call_func, env, raise, safepoint};
use crate::{
    bytecode::Program,
    diagnostics::names::{MemberName, CALL_MEMBER, NEW_MEMBER},
    interp::{
        dynamic::{class_field, dyn_get_field, property_key, read_class_field, PropertyKey, NO_IC},
        errors::no_itable,
        value::is_closure_type,
    },
    mir::items::Name,
    runtime::{
        aux_of, is_nullish,
        native::{pending, VmCtx},
        type_id_of, ErrorKind, Heap, Raw, RuntimeError, ValueKind,
    },
};

pub(super) unsafe extern "C" fn dyn_get(ctx: *mut VmCtx, obj: u64, name: u32, ic: u32) -> u64 {
    unsafe {
        let e = env(ctx);
        let name = &e.vm.prog.strings[name as usize];
        let r = dyn_get_ic(ctx, obj, name, ic);
        if (*ctx).pending != 0 {
            return 0;
        }
        safepoint(ctx, r)
    }
}

/// Property `name` of `obj` as JavaScript reads it, through cache `ic`.
/// Errors are left pending.
///
/// # Safety
///
/// As for [`dyn_call`].
pub(crate) unsafe fn dyn_get_ic(ctx: *mut VmCtx, obj: u64, name: &str, ic: u32) -> u64 {
    unsafe {
        let e = env(ctx);
        match crate::interp::dynamic::dyn_get_field(
            e.heap,
            &e.vm.prog,
            e.vm.first_class,
            obj,
            name,
            ic,
        ) {
            Some(v) => v,
            None => dyn_prop_named(ctx, obj, name),
        }
    }
}

/// A function a [`dyn_call`] comes to, and its arguments.
pub(crate) struct Direct {
    pub func: u32,
    pub args: [Raw; Direct::MOST],
    pub n: usize,
    /// What makes the result an `any` value: the tag to box it with, or one
    /// of the others.
    pub how: u8,
}

impl Direct {
    const MOST: usize = 8;
    /// There is no result.
    pub const VOID: u8 = u8::MAX;
    /// It is a reference.
    pub const REF: u8 = u8::MAX - 1;
}

/// What `dyn_call` with `name` and `args` comes to, when that is a method of
/// a class or a function in a property, and no code of the program has to
/// run to find out. Then the interpreter enters it as it does any function,
/// which takes a fraction of starting a run for it.
///
/// # Safety
///
/// `args` must be 0 or live objects of `heap`.
#[inline(never)]
pub(crate) unsafe fn direct_call(
    heap: &mut Heap,
    prog: &Program,
    (first_class, closure_range): (u32, (u32, u32)),
    name: Option<&str>,
    args: &[Raw],
) -> Option<Direct> {
    use crate::{
        interp::dynamic::checked_cast,
        mir::{DynParam, DynRet},
    };
    // SAFETY: guaranteed by the caller.
    unsafe {
        // (The name of most is the second argument.)
        let (given, rest) = match (name, args) {
            (Some(crate::mir::DYN_METHOD_NAME), [_, method, rest @ ..])
                if heap.kind_of(*method) == ValueKind::Str =>
            {
                (Some(crate::runtime::str_ref(*method)), rest)
            }
            _ => (name.map(Into::into), &args[1..]),
        };
        let name = given.as_deref();
        // (Others like that one; `toJSON` may be given the key.)
        if name.is_some_and(|n| n.starts_with('#') || n == "toJSON") {
            return None;
        }
        let is_closure = |heap: &Heap, f: Raw| match heap.kind_of(f) {
            ValueKind::Object(t) => is_closure_type(closure_range, t),
            _ => false,
        };
        let mut this = args[0];
        let ValueKind::Object(t) = heap.kind_of(this) else {
            return None;
        };
        let method = name.and_then(|n| prog.method_of_type(t, first_class, n));
        let func = match (method, name) {
            (Some(method), _) => method,
            (None, Some(name)) => {
                let of_class = !heap.is_dyn(this);
                this = dyn_get_field(heap, prog, first_class, this, name, NO_IC)?;
                if !of_class {
                    this = heap.function_of(this);
                }
                is_closure(heap, this).then(|| aux_of(this))?
            }
            (None, None) => {
                this = heap.function_of(this);
                is_closure(heap, this).then(|| aux_of(this))?
            }
        };
        let func = prog.dyn_sigs[func as usize].entry.unwrap_or(func);
        let sig = &prog.dyn_sigs[func as usize];
        let n = sig.params.len();
        if sig.rest || n == 0 || n > Direct::MOST {
            return None;
        }
        let mut all = [crate::runtime::UNDEFINED; Direct::MOST];
        for (to, &given) in all[1..n].iter_mut().zip(rest) {
            *to = given;
        }
        all[0] = this;
        for (a, p) in all.iter_mut().zip(&sig.params).skip(1) {
            match p {
                DynParam::Any => {}
                DynParam::Cast(i) => {
                    // (An error is made where the call is.)
                    let target = &prog.casts[*i as usize];
                    *a = checked_cast(heap, prog, first_class, *a, target).ok()?;
                }
                DynParam::Unsupported => return None,
            }
        }
        let how = match sig.ret {
            DynRet::Void => Direct::VOID,
            DynRet::Prim(kind) => kind.tag(),
            DynRet::Ref => Direct::REF,
        };
        Some(Direct {
            func,
            args: all,
            n,
            how,
        })
    }
}

/// Calls `args[0]` (an `any` value), or its method `name`, with the other
/// arguments converted to the parameter types; returns the result as
/// `any`. Errors are left pending.
///
/// # Safety
///
/// As for [`env`]; the arguments are `any` values.
pub(crate) unsafe fn dyn_call(ctx: *mut VmCtx, name: Option<&str>, args: &[u64]) -> u64 {
    unsafe {
        // `reflect.callMethod(o, name, ...)`: the method name is the
        // second argument, a string (`crate::mir::DYN_METHOD_NAME`).
        if name == Some(crate::mir::DYN_METHOD_NAME) {
            if args.len() < 2 || env(ctx).heap.kind_of(args[1]) != ValueKind::Str {
                raise(
                    ctx,
                    RuntimeError::new(ErrorKind::TypeError, "a method name must be a string"),
                );
                return 0;
            }
            let method = crate::runtime::str_ref(args[1]).into_owned();
            let mut rest = Vec::with_capacity(args.len() - 1);
            rest.push(args[0]);
            rest.extend_from_slice(&args[2..]);
            return dyn_call(ctx, Some(&method), &rest);
        }
        // `f(...args)`, `o.name(...args)`: see `crate::mir::DYN_SPREAD_NAME`.
        if let (Some(crate::mir::DYN_SPREAD_NAME), [callee, method, fixed @ .., last]) =
            (name, args)
        {
            let method =
                (!is_nullish(*method)).then(|| crate::runtime::str_ref(*method).into_owned());
            let heap = &mut *env(ctx).heap;
            let given = match heap.kind_of(*last) {
                ValueKind::Array => crate::runtime::array_len(*last) as usize,
                _ => 0,
            };
            // (Few, as of most calls, need no memory of their own.)
            let n = 1 + fixed.len() + given;
            let mut few = [crate::runtime::UNDEFINED; 8];
            let mut many = Vec::new();
            let all = match few.get_mut(..n) {
                Some(all) => all,
                None => {
                    many.resize(n, crate::runtime::UNDEFINED);
                    &mut many[..]
                }
            };
            all[0] = *callee;
            all[1..][..fixed.len()].copy_from_slice(fixed);
            for (i, to) in (0..).zip(&mut all[1 + fixed.len()..]) {
                match crate::interp::dynamic::dyn_element(heap, *last, i) {
                    Some(Ok(item)) => *to = item,
                    Some(Err(err)) => {
                        raise(ctx, err);
                        return 0;
                    }
                    None => {}
                }
            }
            return dyn_call(ctx, method.as_deref(), all);
        }
        if name == Some(crate::mir::DYN_GET_NAME) && args.len() == 2 {
            return dyn_prop(ctx, args[0], args[1]);
        }
        if name == Some(crate::mir::DYN_SET_NAME) && args.len() == 3 {
            return dyn_assign(ctx, args[0], args[1], args[2]);
        }
        let e = env(ctx);
        let prog: &Program = &e.vm.prog;
        let callee = args[0];
        let kind = e.heap.kind_of(callee);
        let type_error = |ctx, m: String| {
            raise(ctx, RuntimeError::new(ErrorKind::TypeError, m));
            0
        };
        // A function-valued property of the value's dynamic area (design
        // doc 11.17), when its class has no such member.
        let mut callee = callee;
        let mut kind = kind;
        // (Most calls: a method the class has.)
        let own_method =
            name.and_then(|n| prog.method_of_type(type_id_of_object(kind)?, e.vm.first_class, n));
        if let (Some(n), ValueKind::Object(_) | ValueKind::Array, None) = (name, kind, own_method) {
            if !e.heap.is_dyn(callee) && !class_has_member(prog, e.vm.first_class, kind, n) {
                if let Some(f) = crate::interp::dynamic::ext_data(e.heap, callee, n) {
                    if matches!(e.heap.kind_of(f), ValueKind::Object(t) if is_closure_type(e.vm.closure_range, t))
                    {
                        callee = f;
                        kind = e.heap.kind_of(f);
                    }
                }
            }
        }
        // A method of a dynamic object or a dictionary is a function-valued
        // property.
        if let (Some(n), ValueKind::Object(_)) = (name, kind) {
            if e.heap.is_dyn(callee) || e.heap.is_dict(callee) {
                match crate::interp::dynamic::dyn_get(
                    e.heap,
                    prog,
                    e.vm.first_class,
                    callee,
                    n,
                    u32::MAX,
                ) {
                    Ok(f) => {
                        callee = f;
                        kind = e.heap.kind_of(f);
                    }
                    Err(err) => {
                        raise(ctx, err);
                        return 0;
                    }
                }
                if !matches!(kind, ValueKind::Object(t) if is_closure_type(e.vm.closure_range, t)) {
                    return type_error(ctx, format!("`{n}` is not a function"));
                }
            }
        }
        // A function with properties (an object whose function is its
        // `#call` field): its function.
        if let (None, ValueKind::Object(t)) = (name, kind) {
            if let Some(class) = prog.class_of_type(t, e.vm.first_class) {
                if let Some((_, off, _, _)) = class.fields.iter().find(|f| f.0 == CALL_MEMBER) {
                    callee = crate::runtime::read_ref_field(callee, *off as u16);
                    kind = e.heap.kind_of(callee);
                }
            }
        }
        let orig_name = name;
        let name = if callee != args[0] { None } else { name };
        let class = type_id_of_object(kind).and_then(|t| prog.class_of_type(t, e.vm.first_class));
        let func = match (name, class, kind) {
            _ if own_method.is_some() => own_method.expect("a method"),
            (Some(n), Some(class), _)
                if n != NEW_MEMBER
                    || class.methods.iter().any(|m| m.0 == n)
                    || class.fields.iter().any(|f| f.0 == n) =>
            {
                match prog.method_of_type(type_id_of(callee), e.vm.first_class, n) {
                    Some(method) => method,
                    None => {
                        // Also check closure-valued fields (e.g. object literal
                        // methods `n#fn` or function fields `n`).
                        let is_field = |f: &str| f.method_of().unwrap_or(f) == n;
                        let field_val = class
                            .fields
                            .iter()
                            .find(|(fname, _, elem, _)| elem.is_ref() && is_field(fname))
                            .map(|(_, off, _, _)| {
                                crate::runtime::read_ref_field(callee, *off as u16)
                            });
                        if let Some(fv) = field_val {
                            if let ValueKind::Object(ct) = e.heap.kind_of(fv) {
                                if is_closure_type(e.vm.closure_range, ct) {
                                    callee = fv;
                                    aux_of(fv)
                                } else {
                                    return type_error(ctx, format!("`{n}` is not a function"));
                                }
                            } else {
                                return type_error(ctx, format!("`{n}` is not a function"));
                            }
                        } else {
                            // Any other property (an accessor, say): read,
                            // then called, as in JavaScript.
                            // A getter may collect garbage: the arguments
                            // are pinned across it.
                            let pinned: Vec<Option<u32>> = {
                                let mut pins = e.vm.pins.lock().expect("pins");
                                args[1..]
                                    .iter()
                                    .map(|v| (!is_nullish(*v)).then(|| pins.pin(*v)))
                                    .collect()
                            };
                            let fv = dyn_prop_named(ctx, callee, n);
                            let rest: Vec<u64> = {
                                let mut pins = env(ctx).vm.pins.lock().expect("pins");
                                pinned
                                    .iter()
                                    .zip(&args[1..])
                                    .map(|(slot, v)| match slot {
                                        Some(s) => {
                                            let now = pins.get(*s);
                                            pins.unpin(*s);
                                            now
                                        }
                                        None => *v,
                                    })
                                    .collect()
                            };
                            if (*ctx).pending != pending::NONE {
                                return 0;
                            }
                            let e = env(ctx);
                            match e.heap.kind_of(fv) {
                                ValueKind::Object(ct)
                                    if is_closure_type(e.vm.closure_range, ct) =>
                                {
                                    let mut call = Vec::with_capacity(args.len());
                                    call.push(fv);
                                    call.extend(rest);
                                    return dyn_call(ctx, None, &call);
                                }
                                _ if fv == crate::runtime::UNDEFINED => {
                                    return type_error(
                                        ctx,
                                        format!("`{n}` is not a method of class `{}`", class.name),
                                    )
                                }
                                _ => return type_error(ctx, format!("`{n}` is not a function")),
                            }
                        }
                    }
                }
            }
            (Some(NEW_MEMBER), _, k) => {
                return type_error(
                    ctx,
                    format!(
                        "{} is not a constructor",
                        crate::interp::dynamic::describe(k)
                    ),
                )
            }
            (Some(n), _, k @ (ValueKind::Null | ValueKind::Undefined)) => {
                return type_error(
                    ctx,
                    format!(
                        "Cannot read properties of {} (reading '{n}')",
                        crate::interp::dynamic::describe(k)
                    ),
                )
            }
            (Some(n), _, k) => {
                return type_error(
                    ctx,
                    format!(
                        "`{n}` is not a method of {}",
                        crate::interp::dynamic::describe(k)
                    ),
                )
            }
            (None, _, ValueKind::Object(t)) if is_closure_type(e.vm.closure_range, t) => {
                // (The function an adapter stands for: called as it is, not
                // with arguments of the types it was once used with.)
                let own = e.heap.function_of(callee);
                if matches!(e.heap.kind_of(own), ValueKind::Object(t) if is_closure_type(e.vm.closure_range, t))
                {
                    callee = own;
                }
                aux_of(callee)
            }
            (None, _, k) => {
                return type_error(
                    ctx,
                    format!("{} is not a function", crate::interp::dynamic::describe(k)),
                )
            }
        };
        let func = prog.dyn_sigs[func as usize].entry.unwrap_or(func);
        let sig = &prog.dyn_sigs[func as usize];
        let call_args = if orig_name == Some("toJSON") && sig.params.len() == 1 && args.len() == 2 {
            &args[..1]
        } else {
            args
        };
        // As in JavaScript: extra arguments are dropped, missing ones are
        // `undefined` (which any value may be at run time); a rest
        // parameter gets those from its position on, as an `any[]` (then
        // converted as the parameter is).
        let n = sig.params.len();
        let mut few = [crate::runtime::UNDEFINED; 8];
        let mut many = Vec::new();
        let all = match few.get_mut(..n) {
            Some(all) => all,
            None => {
                many.resize(n, crate::runtime::UNDEFINED);
                &mut many[..]
            }
        };
        let given = call_args.len().min(n);
        all[..given].copy_from_slice(&call_args[..given]);
        if sig.rest && n > 0 {
            let extra = call_args.get(n - 1..).unwrap_or(&[]);
            let e = env(ctx);
            let arr = e.heap.alloc_array(
                crate::interp::dynamic::any_elem_layout(),
                extra.len() as u32,
            );
            for (i, &v) in extra.iter().enumerate() {
                // SAFETY: `arr` was just allocated with this length.
                crate::runtime::array_set(arr, i as i64, v);
            }
            all[n - 1] = arr;
        }
        if let Some(this) = all.first_mut() {
            *this = callee;
        }
        for (a, p) in all.iter_mut().zip(&sig.params).skip(1) {
            match p {
                crate::mir::DynParam::Any => {}
                crate::mir::DynParam::Cast(i) => {
                    let e = env(ctx);
                    match crate::interp::dynamic::checked_cast(
                        e.heap,
                        prog,
                        e.vm.first_class,
                        *a,
                        &prog.casts[*i as usize],
                    ) {
                        Ok(v) => *a = v,
                        Err(err) => {
                            raise(ctx, err);
                            return 0;
                        }
                    }
                }
                crate::mir::DynParam::Unsupported => {
                    return type_error(
                        ctx,
                        format!(
                            "`{}` cannot be called by reflection (parameter type)",
                            prog.infos[func as usize].name
                        ),
                    )
                }
            }
        }
        let r = call_func(ctx, func, all);
        if (*ctx).pending != 0 {
            return 0;
        }
        let boxed = match sig.ret {
            crate::mir::DynRet::Void => 0,
            crate::mir::DynRet::Prim(k) => env(ctx).heap.alloc_prim(k.tag(), r),
            crate::mir::DynRet::Ref => r,
        };
        safepoint(ctx, boxed)
    }
}

/// The type id of an object that is not a string or an array.
fn type_id_of_object(kind: ValueKind) -> Option<u32> {
    match kind {
        ValueKind::Object(t) => Some(t),
        _ => None,
    }
}

/// Whether the class of a value of `kind` has a method or field `n`.
fn class_has_member(prog: &Program, first_class: u32, kind: ValueKind, n: &str) -> bool {
    let ValueKind::Object(t) = kind else {
        return false;
    };
    let Some(class) = prog.class_of_type(t, first_class) else {
        return false;
    };
    class.methods.iter().any(|m| m.0 == n)
        || class
            .fields
            .iter()
            .any(|f| f.0.method_of().unwrap_or(&f.0) == n)
}

/// What `Heap::keyed` has for a name that says nothing of the objects of a
/// class: reading it gives `undefined`.
const NO_MEMBER: u32 = u32::MAX;

/// The names of the first elements of a tuple.
const FEW: [&str; 4] = ["0", "1", "2", "3"];

/// `obj[key]` on `any` values as JavaScript reads it (design doc 11.17):
/// array elements, fields, getters of classes, properties of dynamic
/// objects and of dynamic areas (an accessor calls its getter). Errors
/// are left pending.
///
/// # Safety
///
/// As for [`dyn_call`].
unsafe fn dyn_prop(ctx: *mut VmCtx, obj: u64, key: u64) -> u64 {
    unsafe {
        let e = env(ctx);
        let prog: &Program = &e.vm.prog;
        if !is_nullish(obj) && !is_nullish(key) {
            let t = crate::runtime::type_id_of(obj);
            match e.heap.keyed(t, key) {
                Some(NO_MEMBER) if e.heap.ext_area(obj).is_none() => {
                    return crate::runtime::UNDEFINED;
                }
                Some(NO_MEMBER) | None => {}
                Some(at) => return read_class_field(e.heap, obj, at),
            }
            if e.heap.kind_of(key) == ValueKind::Str {
                let name = crate::runtime::str_ref(key);
                let class = prog.class_of_type(t, e.vm.first_class);
                if let Some(class) = class.filter(|_| !e.heap.is_dyn(obj)) {
                    if let Some(at) = class_field(e.heap, class, t, &name, NO_IC) {
                        e.heap.keep_keyed(t, key, at);
                        return read_class_field(e.heap, obj, at);
                    }
                    let getter = |m: &(Name, u32)| m.0.getter_of() == Some(&*name);
                    // (Nor an element of a typed array.)
                    let named = crate::runtime::array_index(&name).is_none()
                        && !matches!(&*name, "name" | "length");
                    if named && !class.methods.iter().any(getter) {
                        e.heap.keep_keyed(t, key, NO_MEMBER);
                    }
                } else if let Some(v) =
                    dyn_get_field(e.heap, prog, e.vm.first_class, obj, &name, NO_IC)
                {
                    return v;
                }
            }
        }
        let name = match property_key(e.heap, key) {
            PropertyKey::Index(i) => match crate::interp::dynamic::dyn_element(e.heap, obj, i) {
                Some(Ok(v)) => return v,
                Some(Err(err)) => {
                    raise(ctx, err);
                    return 0;
                }
                // (Of a tuple, mostly.)
                None => match FEW.get(i as usize) {
                    Some(&name) => return dyn_get_ic(ctx, obj, name, NO_IC),
                    None => i.to_string(),
                },
            },
            PropertyKey::Name(name) => name,
        };
        dyn_prop_named(ctx, obj, &name)
    }
}

/// Property `name` of `obj` as JavaScript reads it (see [`dyn_prop`]).
///
/// # Safety
///
/// As for [`dyn_call`].
unsafe fn dyn_prop_named(ctx: *mut VmCtx, obj: u64, name: &str) -> u64 {
    unsafe {
        let e = env(ctx);
        let prog: &Program = &e.vm.prog;
        let kind = e.heap.kind_of(obj);
        let class = type_id_of_object(kind).and_then(|t| prog.class_of_type(t, e.vm.first_class));
        if let Some(class) = class.filter(|_| !e.heap.is_dyn(obj)) {
            if !class.fields.iter().any(|f| f.0 == name) {
                let getter = |m: &&(Name, u32)| m.0.getter_of() == Some(name);
                if let Some(m) = class.methods.iter().find(getter) {
                    return dyn_call(ctx, Some(&m.0), &[obj]);
                }
                if let Some((view, i)) =
                    crate::interp::dynamic::view_element(prog, class, obj, name)
                {
                    if let Some(v) = view.get(e.heap, i) {
                        return v;
                    }
                    if class.methods.iter().any(|m| m.0 == "__get") {
                        let i = e
                            .heap
                            .alloc_prim(crate::mir::PrimKind::I32.tag(), u64::from(i));
                        return dyn_call(ctx, Some("__get"), &[obj, i]);
                    }
                }
            }
        }
        let area = if !is_nullish(obj) && e.heap.is_dyn(obj) {
            Some(obj)
        } else if matches!(kind, ValueKind::Object(_) | ValueKind::Array)
            && !class_has_member(prog, e.vm.first_class, kind, name)
        {
            e.heap.ext_area(obj)
        } else {
            None
        };
        if let Some(d) = area {
            if let Some(crate::runtime::DynProp::Accessor { get, .. }) =
                e.heap.shapes().prop(crate::runtime::dyn_shape(d), name)
            {
                return match get {
                    Some(g) => {
                        let f = crate::runtime::array_get(crate::runtime::dyn_slots(d), g as i64)
                            .unwrap_or(0);
                        if is_nullish(f) {
                            0
                        } else {
                            dyn_call(ctx, None, &[f])
                        }
                    }
                    None => 0,
                };
            }
        }
        let e = env(ctx);
        match crate::interp::dynamic::dyn_get(e.heap, prog, e.vm.first_class, obj, name, u32::MAX) {
            Ok(v) => v,
            Err(err) => {
                raise(ctx, err);
                0
            }
        }
    }
}

/// `obj[key] = value` on `any` values (see `dynamic::dyn_set`); gives
/// `value`. Errors are left pending.
///
/// # Safety
///
/// As for [`dyn_call`].
unsafe fn dyn_assign(ctx: *mut VmCtx, obj: u64, key: u64, value: u64) -> u64 {
    unsafe {
        let e = env(ctx);
        let prog: &Program = &e.vm.prog;
        let is_array = e.heap.kind_of(obj) == ValueKind::Array;
        let done = match property_key(e.heap, key) {
            PropertyKey::Index(i) if is_array => crate::interp::dynamic::dyn_set_element(
                e.heap,
                prog,
                e.vm.first_class,
                obj,
                i,
                value,
            ),
            PropertyKey::Index(i) => return dyn_assign_named(ctx, obj, &i.to_string(), value),
            PropertyKey::Name(name) => return dyn_assign_named(ctx, obj, &name, value),
        };
        match done {
            Ok(()) => value,
            Err(err) => {
                raise(ctx, err);
                0
            }
        }
    }
}

/// `obj[name] = value` (see [`dyn_assign`]); gives `value`.
///
/// # Safety
///
/// As for [`dyn_call`].
pub(crate) unsafe fn dyn_assign_named(ctx: *mut VmCtx, obj: u64, name: &str, value: u64) -> u64 {
    unsafe {
        let e = env(ctx);
        let prog: &Program = &e.vm.prog;
        match crate::interp::dynamic::dyn_set(e.heap, prog, e.vm.first_class, obj, name, value) {
            Ok(crate::interp::dynamic::SetOutcome::Done) => value,
            Ok(crate::interp::dynamic::SetOutcome::Setter(f)) => {
                dyn_call(ctx, None, &[f, value]);
                value
            }
            Ok(crate::interp::dynamic::SetOutcome::Method(m)) => {
                dyn_call(ctx, Some(&m), &[obj, value]);
                value
            }
            Err(err) => {
                raise(ctx, err);
                0
            }
        }
    }
}

/// `v` (an `any` value) converted as `p` says. Errors are left pending.
///
/// # Safety
///
/// As for [`dyn_call`].
unsafe fn from_any(ctx: *mut VmCtx, v: u64, p: &crate::mir::DynParam, what: &str) -> u64 {
    unsafe {
        let e = env(ctx);
        let prog: &Program = &e.vm.prog;
        match p {
            crate::mir::DynParam::Any => v,
            crate::mir::DynParam::Cast(i) => {
                match crate::interp::dynamic::checked_cast(
                    e.heap,
                    prog,
                    e.vm.first_class,
                    v,
                    &prog.casts[*i as usize],
                ) {
                    Ok(v) => v,
                    Err(err) => {
                        raise(ctx, err);
                        0
                    }
                }
            }
            // (A property absent from the object reads as `undefined`.)
            crate::mir::DynParam::Unsupported
                if v == crate::runtime::UNDEFINED || v == crate::runtime::NULL =>
            {
                v
            }
            crate::mir::DynParam::Unsupported => {
                raise(
                    ctx,
                    RuntimeError::new(
                        ErrorKind::TypeError,
                        format!("`{what}` cannot be read by name (its type)"),
                    ),
                );
                0
            }
        }
    }
}

/// `v` (a value of the representation `r` describes) as `any`.
fn to_any(heap: &mut crate::runtime::Heap, r: crate::mir::DynRet, v: u64) -> u64 {
    match r {
        crate::mir::DynRet::Void => 0,
        crate::mir::DynRet::Prim(k) => heap.alloc_prim(k.tag(), v),
        crate::mir::DynRet::Ref => v,
    }
}

/// Reads field `member` of interface `iface` from `obj`, whose class has
/// no itable for it (design doc 11.17): the property of that name (a
/// field, an accessor or a property of the object's dynamic area), checked
/// to be of the field's type. Errors are left pending.
///
/// # Safety
///
/// As for [`dyn_call`]; `obj` is a live object.
pub(crate) unsafe fn iface_get_dyn(ctx: *mut VmCtx, obj: u64, iface: u32, member: u32) -> u64 {
    unsafe {
        let prog: &Program = &env(ctx).vm.prog;
        let Some(f) = prog
            .ifaces
            .get(iface as usize)
            .and_then(|m| m.fields.get(member as usize))
        else {
            raise(ctx, no_itable());
            return 0;
        };
        let v = named_prop(ctx, obj, &f.name);
        if (*ctx).pending != 0 {
            return 0;
        }
        if let Some(classes) = &f.classes {
            return fn_read(ctx, obj, v, classes, f.adapter, &f.name);
        }
        let r = from_any(ctx, v, &f.cast, &f.name);
        keep_converted(ctx, obj, &f.name, &f.cast, v, r);
        r
    }
}

/// Property `name` of `obj`, read through an interface: a `TypeError` when
/// it is a method of its class, which is no value here (and not `undefined`
/// either). Errors are left pending.
///
/// # Safety
///
/// As for [`iface_get_dyn`].
unsafe fn named_prop(ctx: *mut VmCtx, obj: u64, name: &str) -> u64 {
    unsafe {
        let v = dyn_prop_named(ctx, obj, name);
        if v != crate::runtime::UNDEFINED || (*ctx).pending != 0 {
            return v;
        }
        let e = env(ctx);
        let class = type_id_of_object(e.heap.kind_of(obj));
        let method = class.and_then(|t| e.vm.prog.method_of_type(t, e.vm.first_class, name));
        if method.is_some() {
            raise(
                ctx,
                RuntimeError::new(
                    ErrorKind::TypeError,
                    format!("method `{name}` cannot be read as a function of another type"),
                ),
            );
        }
        v
    }
}

/// After property `name` of `obj` (value `v`) was read by name as `r`
/// through `cast`: when the conversion made a new object (a dictionary
/// or array of another representation, from a dynamic object as from
/// `JSON.parse`), it replaces the property's value, so that later reads
/// see the same object (and writes to it are kept).
///
/// # Safety
///
/// As for [`iface_get_dyn`].
unsafe fn keep_converted(
    ctx: *mut VmCtx,
    obj: u64,
    name: &str,
    cast: &crate::mir::DynParam,
    v: u64,
    r: u64,
) {
    unsafe {
        if r == v || (*ctx).pending != 0 || crate::runtime::is_nullish(r) {
            return;
        }
        let e = env(ctx);
        let prog: &Program = &e.vm.prog;
        let crate::mir::DynParam::Cast(i) = cast else {
            return;
        };
        let mut t = &prog.casts[*i as usize];
        while let crate::mir::CastTarget::Rec(j) = t {
            t = &prog.casts[*j as usize];
        }
        if matches!(t, crate::mir::CastTarget::Prim(_)) || !e.heap.is_dyn(obj) {
            return;
        }
        let shape = crate::runtime::dyn_shape(obj);
        if matches!(
            e.heap.shapes().prop(shape, name),
            Some(crate::runtime::DynProp::Data(_))
        ) {
            dyn_assign_named(ctx, obj, name, r);
        }
    }
}

/// Value `v` of property `name` of `obj`, read by name for a function
/// type (which cannot be checked): as it is from objects of `classes`,
/// whose fields of that name hold such values; otherwise `undefined` or
/// `null`, or what `adapter` makes of it (a function of the type calling
/// `v` with its arguments and result converted; for an open interface).
/// Errors are left pending.
///
/// # Safety
///
/// As for [`iface_get_dyn`].
unsafe fn fn_read(
    ctx: *mut VmCtx,
    obj: u64,
    v: u64,
    classes: &[u32],
    adapter: Option<u32>,
    name: &str,
) -> u64 {
    unsafe {
        let class = type_id_of(obj).wrapping_sub(env(ctx).vm.first_class);
        if classes.contains(&class) || v == crate::runtime::UNDEFINED || v == crate::runtime::NULL {
            return v;
        }
        if let Some(f) = adapter {
            return call_func(ctx, f, &[v]);
        }
        raise(
            ctx,
            RuntimeError::new(
                ErrorKind::TypeError,
                format!("`{name}` cannot be read by name: its function type cannot be checked"),
            ),
        );
        0
    }
}

/// Writes `v` (a value of the field's type) to field `member` of
/// interface `iface` of `obj`, whose class has no itable for it: to the
/// property of that name. Errors are left pending.
///
/// # Safety
///
/// As for [`iface_get_dyn`].
pub(crate) unsafe fn iface_set_dyn(ctx: *mut VmCtx, obj: u64, iface: u32, member: u32, v: u64) {
    unsafe {
        let e = env(ctx);
        let prog: &Program = &e.vm.prog;
        let Some(f) = prog
            .ifaces
            .get(iface as usize)
            .and_then(|m| m.fields.get(member as usize))
        else {
            raise(ctx, no_itable());
            return;
        };
        let v = to_any(e.heap, f.boxed, v);
        dyn_assign_named(ctx, obj, &f.name, v);
    }
}

/// Calls method `method` of interface `iface` on `args[0]`, whose class
/// has no itable for it: the method or function-valued property of that
/// name (`get#x` / `set#x` read and write property `x`), the arguments as
/// `any` and the result checked to be of the return type. Errors are left
/// pending.
///
/// # Safety
///
/// As for [`iface_get_dyn`]; `args` are values of the parameter types.
pub(crate) unsafe fn call_iface_dyn(ctx: *mut VmCtx, iface: u32, method: u32, args: &[u64]) -> u64 {
    unsafe {
        let e = env(ctx);
        let prog: &Program = &e.vm.prog;
        let Some(m) = prog
            .ifaces
            .get(iface as usize)
            .and_then(|i| i.methods.get(method as usize))
        else {
            raise(ctx, no_itable());
            return 0;
        };
        let convert = |ctx: *mut VmCtx, r: u64, what: &str| match &m.ret {
            _ if (*ctx).pending != 0 => 0,
            Some(p) => from_any(ctx, r, p, what),
            None => 0,
        };
        if let Some(prop) = m.name.getter_of() {
            let v = named_prop(ctx, args[0], prop);
            if let (Some(classes), 0) = (&m.classes, (*ctx).pending) {
                return fn_read(ctx, args[0], v, classes, m.adapter, prop);
            }
            let r = convert(ctx, v, prop);
            if let Some(p) = &m.ret {
                keep_converted(ctx, args[0], prop, p, v, r);
            }
            return r;
        }
        let mut all = Vec::with_capacity(args.len());
        all.push(args[0]);
        for (a, &p) in args[1..].iter().zip(&m.params) {
            all.push(to_any(e.heap, p, *a));
        }
        if let Some(prop) = m.name.setter_of() {
            if let Some(&v) = all.get(1) {
                dyn_assign_named(ctx, args[0], prop, v);
            }
            return 0;
        }
        // (The callee gets the arguments of a rest parameter one by one, and
        // makes an array of its own type of them.)
        if let Some(rest) = m.rest.then(|| all.pop()).flatten() {
            let tag = crate::runtime::array_prim(rest);
            for i in 0..crate::runtime::array_len(rest) as i64 {
                let v = crate::runtime::array_get(rest, i).unwrap_or(0);
                all.push(if tag == crate::runtime::PRIM_REF {
                    v
                } else {
                    e.heap.alloc_prim(tag, v)
                });
            }
        }
        let r = dyn_call(ctx, Some(&m.name), &all);
        convert(ctx, r, &m.name)
    }
}

pub(super) unsafe extern "C" fn dyn_call_h(
    ctx: *mut VmCtx,
    name: u32,
    args: *const u64,
    n: u32,
) -> u64 {
    unsafe {
        let args = std::slice::from_raw_parts(args, n as usize);
        let prog: &Program = &env(ctx).vm.prog;
        let name = (name != u32::MAX).then(|| &prog.strings[name as usize]);
        dyn_call(ctx, name, args)
    }
}

pub(super) unsafe extern "C" fn dyn_index(ctx: *mut VmCtx, obj: u64, i: u64) -> u64 {
    unsafe {
        let e = env(ctx);
        match crate::interp::dynamic::dyn_index(e.heap, &e.vm.prog, e.vm.first_class, obj, i) {
            Ok(r) => safepoint(ctx, r),
            Err(err) => {
                raise(ctx, err);
                0
            }
        }
    }
}
