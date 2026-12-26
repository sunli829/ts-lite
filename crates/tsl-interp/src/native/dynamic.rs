//! Helpers for `any`: members, elements and calls by name.

use tsl_bytecode::Program;
use tsl_diagnostics::names::{MemberName, CALL_MEMBER};
use tsl_runtime::{
    aux_of, is_nullish,
    native::{pending, VmCtx},
    type_id_of, ErrorKind, RuntimeError, ValueKind,
};

use super::{calls::call_func, env, raise, safepoint};
use crate::{errors::no_itable, value::is_closure_type};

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
        match crate::dynamic::dyn_get_field(e.heap, &e.vm.prog, e.vm.first_class, obj, name, ic) {
            Some(v) => v,
            None => dyn_prop_named(ctx, obj, name),
        }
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
        // second argument, a string (`tsl_mir::DYN_METHOD_NAME`).
        if name == Some(tsl_mir::DYN_METHOD_NAME) {
            if args.len() < 2 || env(ctx).heap.kind_of(args[1]) != ValueKind::Str {
                raise(
                    ctx,
                    RuntimeError::new(ErrorKind::TypeError, "a method name must be a string"),
                );
                return 0;
            }
            let method = tsl_runtime::str_ref(args[1]).into_owned();
            let mut rest = Vec::with_capacity(args.len() - 1);
            rest.push(args[0]);
            rest.extend_from_slice(&args[2..]);
            return dyn_call(ctx, Some(&method), &rest);
        }
        if name == Some(tsl_mir::DYN_GET_NAME) && args.len() == 2 {
            return dyn_prop(ctx, args[0], args[1]);
        }
        if name == Some(tsl_mir::DYN_SET_NAME) && args.len() == 3 {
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
        let own_method = name.and_then(|n| {
            let class = prog.class_of_type(type_id_of_object(kind)?, e.vm.first_class)?;
            let (_, slot) = class.methods.iter().find(|m| m.0 == n)?;
            Some(class.vtable[*slot as usize])
        });
        if let (Some(n), ValueKind::Object(_) | ValueKind::Array, None) = (name, kind, own_method) {
            if !e.heap.is_dyn(callee) && !class_has_member(prog, e.vm.first_class, kind, n) {
                if let Some(f) = crate::dynamic::ext_data(e.heap, callee, n) {
                    if matches!(e.heap.kind_of(f), ValueKind::Object(t) if is_closure_type(e.vm.closure_range, t))
                    {
                        callee = f;
                        kind = e.heap.kind_of(f);
                    }
                }
            }
        }
        // A method of a dynamic object is a function-valued property.
        if let (Some(n), ValueKind::Object(_)) = (name, kind) {
            if e.heap.is_dyn(callee) {
                match crate::dynamic::dyn_get(e.heap, prog, e.vm.first_class, callee, n, u32::MAX) {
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
                    callee = tsl_runtime::read_ref_field(callee, *off as u16);
                    kind = e.heap.kind_of(callee);
                }
            }
        }
        let orig_name = name;
        let name = if callee != args[0] { None } else { name };
        let class = type_id_of_object(kind).and_then(|t| prog.class_of_type(t, e.vm.first_class));
        let func = match (name, class, kind) {
            _ if own_method.is_some() => own_method.expect("a method"),
            (Some(n), Some(class), _) => {
                match class.methods.iter().find(|m| m.0 == n) {
                    Some((_, slot)) => class.vtable[*slot as usize],
                    None => {
                        // Also check closure-valued fields (e.g. object literal
                        // methods `n#fn` or function fields `n`).
                        let is_field = |f: &str| f.method_of().unwrap_or(f) == n;
                        let field_val = class
                            .fields
                            .iter()
                            .find(|(fname, _, elem, _)| elem.is_ref() && is_field(fname))
                            .map(|(_, off, _, _)| tsl_runtime::read_ref_field(callee, *off as u16));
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
                                _ if fv == tsl_runtime::UNDEFINED => {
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
            (Some(n), _, k @ (ValueKind::Null | ValueKind::Undefined)) => {
                return type_error(
                    ctx,
                    format!(
                        "Cannot read properties of {} (reading '{n}')",
                        crate::dynamic::describe(k)
                    ),
                )
            }
            (Some(n), _, k) => {
                return type_error(
                    ctx,
                    format!("`{n}` is not a method of {}", crate::dynamic::describe(k)),
                )
            }
            (None, _, ValueKind::Object(t)) if is_closure_type(e.vm.closure_range, t) => {
                aux_of(callee)
            }
            (None, _, k) => {
                return type_error(
                    ctx,
                    format!("{} is not a function", crate::dynamic::describe(k)),
                )
            }
        };
        let sig = &prog.funcs[func as usize].dyn_sig;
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
        let mut few = [tsl_runtime::UNDEFINED; 8];
        let mut many = Vec::new();
        let all = match few.get_mut(..n) {
            Some(all) => all,
            None => {
                many.resize(n, tsl_runtime::UNDEFINED);
                &mut many[..]
            }
        };
        let given = call_args.len().min(n);
        all[..given].copy_from_slice(&call_args[..given]);
        if sig.rest && n > 0 {
            let extra = call_args.get(n - 1..).unwrap_or(&[]);
            let e = env(ctx);
            let arr = e
                .heap
                .alloc_array(crate::dynamic::any_elem_layout(), extra.len() as u32);
            for (i, &v) in extra.iter().enumerate() {
                // SAFETY: `arr` was just allocated with this length.
                tsl_runtime::array_set(arr, i as i64, v);
            }
            all[n - 1] = arr;
        }
        if let Some(this) = all.first_mut() {
            *this = callee;
        }
        for (a, p) in all.iter_mut().zip(&sig.params).skip(1) {
            match p {
                tsl_mir::DynParam::Any => {}
                tsl_mir::DynParam::Cast(i) => {
                    let e = env(ctx);
                    match crate::dynamic::checked_cast(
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
                tsl_mir::DynParam::Unsupported => {
                    return type_error(
                        ctx,
                        format!(
                            "`{}` cannot be called by reflection (parameter type)",
                            prog.funcs[func as usize].name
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
            tsl_mir::DynRet::Void => 0,
            tsl_mir::DynRet::Prim(k) => env(ctx).heap.alloc_prim(k.tag(), r),
            tsl_mir::DynRet::Ref => r,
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
        if e.heap.kind_of(key) != ValueKind::Str {
            return match crate::dynamic::dyn_index(e.heap, prog, e.vm.first_class, obj, key) {
                Ok(v) => v,
                Err(err) => {
                    raise(ctx, err);
                    0
                }
            };
        }
        let name = tsl_runtime::str_ref(key);
        let field =
            crate::dynamic::dyn_get_field(e.heap, prog, e.vm.first_class, obj, &name, u32::MAX);
        if let Some(v) = field {
            return v;
        }
        let name = name.into_owned();
        // An array index written as a string (`for (const k in xs) xs[k]`).
        if e.heap.kind_of(obj) == ValueKind::Array {
            if let Ok(i) = name.parse::<u32>() {
                if i.to_string() == name {
                    let index = e
                        .heap
                        .alloc_prim(tsl_runtime::PRIM_F64, f64::from(i).to_bits());
                    return match crate::dynamic::dyn_index(
                        e.heap,
                        prog,
                        e.vm.first_class,
                        obj,
                        index,
                    ) {
                        Ok(v) => v,
                        Err(err) => {
                            raise(ctx, err);
                            0
                        }
                    };
                }
            }
        }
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
                let getter = |m: &&(String, u32)| m.0.getter_of() == Some(name);
                if let Some(m) = class.methods.iter().find(getter) {
                    return dyn_call(ctx, Some(&m.0), &[obj]);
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
            if let Some(tsl_runtime::DynProp::Accessor { get, .. }) =
                e.heap.shapes().prop(tsl_runtime::dyn_shape(d), name)
            {
                return match get {
                    Some(g) => {
                        let f = tsl_runtime::array_get(tsl_runtime::dyn_slots(d), g as i64)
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
        match crate::dynamic::dyn_get(e.heap, prog, e.vm.first_class, obj, name, u32::MAX) {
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
        if e.heap.kind_of(key) != ValueKind::Str {
            raise(
                ctx,
                RuntimeError::new(
                    ErrorKind::TypeError,
                    "elements cannot be set through `any` (yet)",
                ),
            );
            return 0;
        }
        let name = tsl_runtime::str_ref(key).into_owned();
        dyn_assign_named(ctx, obj, &name, value)
    }
}

/// `obj[name] = value` (see [`dyn_assign`]); gives `value`.
///
/// # Safety
///
/// As for [`dyn_call`].
unsafe fn dyn_assign_named(ctx: *mut VmCtx, obj: u64, name: &str, value: u64) -> u64 {
    unsafe {
        let e = env(ctx);
        let prog: &Program = &e.vm.prog;
        match crate::dynamic::dyn_set(e.heap, prog, e.vm.first_class, obj, name, value) {
            Ok(crate::dynamic::SetOutcome::Done) => value,
            Ok(crate::dynamic::SetOutcome::Setter(f)) => {
                dyn_call(ctx, None, &[f, value]);
                value
            }
            Ok(crate::dynamic::SetOutcome::Method(m)) => {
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
unsafe fn from_any(ctx: *mut VmCtx, v: u64, p: &tsl_mir::DynParam, what: &str) -> u64 {
    unsafe {
        let e = env(ctx);
        let prog: &Program = &e.vm.prog;
        match p {
            tsl_mir::DynParam::Any => v,
            tsl_mir::DynParam::Cast(i) => {
                match crate::dynamic::checked_cast(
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
            tsl_mir::DynParam::Unsupported
                if v == tsl_runtime::UNDEFINED || v == tsl_runtime::NULL =>
            {
                v
            }
            tsl_mir::DynParam::Unsupported => {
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
fn to_any(heap: &mut tsl_runtime::Heap, r: tsl_mir::DynRet, v: u64) -> u64 {
    match r {
        tsl_mir::DynRet::Void => 0,
        tsl_mir::DynRet::Prim(k) => heap.alloc_prim(k.tag(), v),
        tsl_mir::DynRet::Ref => v,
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
        let v = dyn_prop_named(ctx, obj, &f.name);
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
    cast: &tsl_mir::DynParam,
    v: u64,
    r: u64,
) {
    unsafe {
        if r == v || (*ctx).pending != 0 || tsl_runtime::is_nullish(r) {
            return;
        }
        let e = env(ctx);
        let prog: &Program = &e.vm.prog;
        let tsl_mir::DynParam::Cast(i) = cast else {
            return;
        };
        let mut t = &prog.casts[*i as usize];
        while let tsl_mir::CastTarget::Rec(j) = t {
            t = &prog.casts[*j as usize];
        }
        if matches!(t, tsl_mir::CastTarget::Prim(_)) || !e.heap.is_dyn(obj) {
            return;
        }
        let shape = tsl_runtime::dyn_shape(obj);
        if matches!(
            e.heap.shapes().prop(shape, name),
            Some(tsl_runtime::DynProp::Data(_))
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
        if classes.contains(&class) || v == tsl_runtime::UNDEFINED || v == tsl_runtime::NULL {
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
            let v = dyn_prop_named(ctx, args[0], prop);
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
            let tag = tsl_runtime::array_prim(rest);
            for i in 0..tsl_runtime::array_len(rest) as i64 {
                let v = tsl_runtime::array_get(rest, i).unwrap_or(0);
                all.push(if tag == tsl_runtime::PRIM_REF {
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
        let name = (name != u32::MAX).then(|| prog.strings[name as usize].as_str());
        dyn_call(ctx, name, args)
    }
}

pub(super) unsafe extern "C" fn dyn_index(ctx: *mut VmCtx, obj: u64, i: u64) -> u64 {
    unsafe {
        let e = env(ctx);
        match crate::dynamic::dyn_index(e.heap, &e.vm.prog, e.vm.first_class, obj, i) {
            Ok(r) => safepoint(ctx, r),
            Err(err) => {
                raise(ctx, err);
                0
            }
        }
    }
}
