//! Helpers for strings, arrays, objects and values of any type.

use tsl_bytecode::{PrimKind, TypeTest};
use tsl_runtime::{
    array_pop, array_set,
    native::{type_test as tt, VmCtx},
    str_cmp, ElemLayout, RuntimeError,
};

use super::{
    checked,
    dynamic::{iface_get_dyn, iface_set_dyn},
    env, raise, safepoint,
};
use crate::{
    errors::array_index_error,
    value::{instance_of, union_to_str, union_truthy, value_eq},
};

// SAFETY (all helpers): native code passes its own context, and references
// that are live objects of the heap of the right kind (the type checker
// guarantees the kinds); the context's `env` is set by the interpreter for
// the duration of the native call.

pub(super) unsafe extern "C" fn concat(
    ctx: *mut VmCtx,
    parts: *const u64,
    n: u32,
    kinds: u64,
) -> u64 {
    unsafe {
        let parts = std::slice::from_raw_parts(parts, n as usize);
        let r = env(ctx).heap.concat(parts, kinds);
        checked(ctx, r)
    }
}

pub(super) unsafe extern "C" fn prim_to_str(ctx: *mut VmCtx, kind: u32, v: u64) -> u64 {
    unsafe {
        // `kind` is a primitive tag; `Heap::prim_string` takes it plus 1.
        let s = env(ctx).heap.prim_string(kind as u64 + 1, v);
        safepoint(ctx, s)
    }
}

pub(super) unsafe extern "C" fn union_to_str_h(ctx: *mut VmCtx, v: u64) -> u64 {
    unsafe {
        let s = union_to_str(env(ctx).heap, v);
        safepoint(ctx, s)
    }
}

pub(super) unsafe extern "C" fn union_truthy_h(ctx: *mut VmCtx, v: u64) -> u32 {
    unsafe { union_truthy(env(ctx).heap, v) as u32 }
}

pub(super) unsafe extern "C" fn str_to_f64(s: u64) -> f64 {
    unsafe { tsl_runtime::string::str_number(s) }
}

pub(super) unsafe extern "C" fn str_cmp_h(a: u64, b: u64) -> i32 {
    unsafe { str_cmp(a, b) as i32 }
}

pub(super) unsafe extern "C" fn hash_str_h(s: u64) -> u32 {
    unsafe { tsl_runtime::string::hash_str(s) }
}

pub(super) unsafe extern "C" fn parse_int_h(s: u64, radix: f64) -> f64 {
    unsafe { tsl_runtime::parse_int_raw(s, radix) }
}

pub(super) unsafe extern "C" fn regex_exec_parts_h(
    ctx: *mut VmCtx,
    handle: f64,
    text: u64,
    start: f64,
    sticky: u32,
    out_span: u64,
) -> u64 {
    unsafe {
        let r = env(ctx)
            .heap
            .regex_exec_parts(handle, text, start, sticky != 0, out_span);
        checked(ctx, r)
    }
}

pub(super) unsafe extern "C" fn str_code_unit(ctx: *mut VmCtx, s: u64, i: f64) -> f64 {
    unsafe { env(ctx).heap.char_code_at(s, i) }
}

pub(super) unsafe extern "C" fn str_code_point_str(ctx: *mut VmCtx, s: u64, i: i32) -> u64 {
    unsafe {
        let r = env(ctx).heap.code_point_string(s, i);
        checked(ctx, r)
    }
}

pub(super) unsafe extern "C" fn str_char_len(ctx: *mut VmCtx, s: u64, i: i32) -> i32 {
    unsafe {
        match env(ctx).heap.code_point_len(s, i) {
            Ok(n) => n,
            Err(err) => {
                raise(ctx, err);
                0
            }
        }
    }
}

pub(super) unsafe extern "C" fn str_index(ctx: *mut VmCtx, s: u64, x: f64) -> u64 {
    unsafe {
        let r = env(ctx).heap.str_index(s, x);
        checked(ctx, r)
    }
}

pub(super) unsafe extern "C" fn array_new(
    ctx: *mut VmCtx,
    size: u32,
    is_ref: u32,
    prim: u32,
    items: *const u64,
    n: u32,
    ty: u32,
) -> u64 {
    unsafe {
        let layout = ElemLayout {
            size: size as u8,
            is_ref: is_ref != 0,
            prim: prim as u8,
        };
        let heap = &mut env(ctx).heap;
        let arr = heap.alloc_array(layout, n);
        tsl_runtime::set_array_type(arr, heap.array_type_id(ty));
        for (k, &v) in std::slice::from_raw_parts(items, n as usize)
            .iter()
            .enumerate()
        {
            array_set(arr, k as i64, v);
        }
        safepoint(ctx, arr)
    }
}

pub(super) unsafe extern "C" fn array_tag(ctx: *mut VmCtx, arr: u64, ty: u32) {
    unsafe {
        let heap = &env(ctx).heap;
        tsl_runtime::set_array_type(arr, heap.array_type_id(ty));
    }
}

pub(super) unsafe extern "C" fn array_store_check(
    ctx: *mut VmCtx,
    arr: u64,
    index: i32,
    v: u64,
    ty: u32,
) {
    unsafe {
        let e = env(ctx);
        if let Err(err) = crate::dynamic::array_store_check(
            e.heap,
            &e.vm.prog,
            e.vm.first_class,
            arr,
            index as i64,
            v,
            ty,
        ) {
            raise(ctx, err);
        }
    }
}

pub(super) unsafe extern "C" fn array_index_fail(ctx: *mut VmCtx, arr: u64, index: i64) {
    unsafe { raise(ctx, array_index_error(arr, index)) }
}

pub(super) unsafe extern "C" fn array_set_slow(ctx: *mut VmCtx, arr: u64, index: i64, v: u64) {
    unsafe {
        if env(ctx).heap.array_set_shaded(arr, index, v) {
            return;
        }
        match env(ctx).heap.array_set_grow(arr, index, v) {
            Ok(true) => {
                safepoint(ctx, 0);
            }
            Ok(false) => raise(ctx, array_index_error(arr, index)),
            Err(e) => raise(ctx, e),
        }
    }
}

pub(super) unsafe extern "C" fn array_push(ctx: *mut VmCtx, arr: u64, v: u64) -> u32 {
    unsafe {
        let len = match env(ctx).heap.array_push(arr, v) {
            Ok(len) => len,
            Err(e) => {
                raise(ctx, e);
                return 0;
            }
        };
        safepoint(ctx, 0);
        len
    }
}

pub(super) unsafe extern "C" fn array_pop_h(ctx: *mut VmCtx, arr: u64) -> u64 {
    unsafe {
        match array_pop(arr) {
            Some(v) => v,
            // (An empty array gives `undefined`.)
            None => match tsl_runtime::missing_elem(tsl_runtime::layout_of(arr).prim) {
                Some(m) => m,
                None => {
                    raise(ctx, RuntimeError::nullish());
                    0
                }
            },
        }
    }
}

pub(super) unsafe extern "C" fn new_object(ctx: *mut VmCtx, class: u32) -> u64 {
    unsafe {
        let e = env(ctx);
        let c = &e.vm.prog.classes[class as usize];
        let obj = e
            .heap
            .alloc_object(e.vm.class_types[class as usize], c.size);
        crate::machine::init_fields(obj, &c.init);
        safepoint(ctx, obj)
    }
}

pub(super) unsafe extern "C" fn null_fail(
    ctx: *mut VmCtx,
    value: u64,
    what: u32,
    name: u32,
    index: f64,
) {
    use tsl_runtime::null_use as null_key;
    unsafe {
        let key = match (what >> 2) as u8 {
            null_key::KEY_NAME => Some(env(ctx).vm.prog.strings[name as usize].clone()),
            null_key::KEY_INDEX_I32 | null_key::KEY_INDEX_F64 => {
                Some(tsl_runtime::num::f64_to_string(index))
            }
            _ => None,
        };
        raise(
            ctx,
            RuntimeError::null_use(value, (what & 3) as u8, key.as_deref()),
        )
    }
}

pub(super) unsafe extern "C" fn instance_of_h(ctx: *mut VmCtx, obj: u64, class: u32) -> u32 {
    unsafe {
        let e = env(ctx);
        instance_of(
            &e.vm.prog,
            obj,
            e.vm.first_class,
            e.vm.prog.classes.len() as u32,
            class,
        ) as u32
    }
}

pub(super) unsafe extern "C" fn iface_get(
    ctx: *mut VmCtx,
    obj: u64,
    iface: u32,
    member: u32,
) -> u64 {
    unsafe {
        let e = env(ctx);
        match crate::fields::iface_read(
            &e.vm.prog,
            e.heap,
            e.vm.first_class,
            obj,
            iface as u16,
            member as u16,
        ) {
            Some(v) => v,
            None => iface_get_dyn(ctx, obj, iface, member),
        }
    }
}

pub(super) unsafe extern "C" fn iface_set(
    ctx: *mut VmCtx,
    obj: u64,
    iface: u32,
    member: u32,
    v: u64,
) {
    unsafe {
        let e = env(ctx);
        let written = crate::fields::iface_write(
            &e.vm.prog,
            e.heap,
            e.vm.first_class,
            obj,
            iface as u16,
            member as u16,
            v,
        );
        if !written {
            iface_set_dyn(ctx, obj, iface, member, v);
        }
    }
}

pub(super) unsafe extern "C" fn intrinsic(
    ctx: *mut VmCtx,
    op: u32,
    args: *const u64,
    n: u32,
) -> u64 {
    unsafe {
        let e = env(ctx);
        let args = std::slice::from_raw_parts(args, n as usize);
        let console = e
            .data
            .get_mut(&std::any::TypeId::of::<tsl_runtime::Console>())
            .and_then(|b| b.downcast_mut::<tsl_runtime::Console>());
        let op = tsl_runtime::Intrinsic::ALL[op as usize];
        let result =
            match crate::reflect::program_intrinsic(op, e.heap, &e.vm.prog, e.vm.first_class, args)
            {
                Some(r) => r,
                None => e.heap.intrinsic(op, args, console),
            };
        match result {
            // Only a reference result is a root at the safepoint.
            Ok(v) if crate::json::returns_ref(op, &e.vm.prog, args) => safepoint(ctx, v),
            Ok(v) => {
                safepoint(ctx, 0);
                v
            }
            Err(err) => {
                raise(ctx, err);
                0
            }
        }
    }
}

pub(super) unsafe extern "C" fn math(op: u32, a: f64, b: f64) -> f64 {
    tsl_mir::eval_math(tsl_mir::MathOp::ALL[op as usize], a, b)
}

/// The write barrier of generated code.
pub(super) unsafe extern "C" fn shade(ctx: *mut VmCtx, v: u64) {
    // SAFETY: `ctx` is the running machine's context.
    unsafe { env(ctx).heap.shade(v) }
}

pub(super) unsafe extern "C" fn box_new(ctx: *mut VmCtx, is_ref: u32) -> u64 {
    unsafe {
        let b = env(ctx).heap.alloc_box(is_ref != 0);
        safepoint(ctx, b)
    }
}

pub(super) unsafe extern "C" fn box_prim(ctx: *mut VmCtx, kind: u32, v: u64) -> u64 {
    unsafe {
        let b = env(ctx).heap.alloc_prim(kind as u8, v);
        safepoint(ctx, b)
    }
}

pub(super) unsafe extern "C" fn typeof_prim(ctx: *mut VmCtx, kind: u32, v: u64) -> u64 {
    unsafe {
        let tag = crate::value::prim_typeof(PrimKind::ALL[kind as usize], v);
        let s = env(ctx).heap.alloc_str(tag);
        safepoint(ctx, s)
    }
}

pub(super) unsafe extern "C" fn type_test(ctx: *mut VmCtx, v: u64, test: u32, arg: u32) -> u32 {
    let test = match test {
        tt::PRIM => TypeTest::Prim(PrimKind::ALL[arg as usize]),
        tt::NUMBER => TypeTest::Number,
        tt::STR => TypeTest::Str,
        tt::ARRAY => TypeTest::Array,
        tt::REF_ARRAY => TypeTest::RefArray,
        tt::FUNCTION => TypeTest::Function,
        tt::FN_TYPE => TypeTest::FnType(arg),
        tt::TYPE_OF => TypeTest::TypeOf(tsl_mir::TypeOfTag::ALL[arg as usize]),
        tt::CLASS => TypeTest::Class(arg),
        tt::IFACE => TypeTest::Iface(arg),
        _ => TypeTest::Object,
    };
    unsafe {
        let e = env(ctx);
        crate::value::type_test(
            &e.vm.prog,
            e.heap,
            e.vm.first_class,
            e.vm.closure_range,
            v,
            test,
        ) as u32
    }
}

pub(super) unsafe extern "C" fn type_of(ctx: *mut VmCtx, v: u64) -> u64 {
    unsafe {
        let e = env(ctx);
        let tag = crate::value::typeof_tag(
            &e.vm.prog,
            e.vm.first_class,
            e.heap.kind_of(v),
            e.vm.closure_range,
        );
        let s = e.heap.alloc_str(tag);
        safepoint(ctx, s)
    }
}

pub(super) unsafe extern "C" fn value_eq_h(ctx: *mut VmCtx, a: u64, b: u64) -> u32 {
    unsafe { value_eq(env(ctx).heap, a, b) as u32 }
}

pub(super) unsafe extern "C" fn checked_cast(ctx: *mut VmCtx, v: u64, t: u32) -> u64 {
    unsafe {
        let e = env(ctx);
        let target = &e.vm.prog.casts[t as usize];
        match crate::dynamic::checked_cast(e.heap, &e.vm.prog, e.vm.first_class, v, target) {
            Ok(r) => {
                let is_ref = !matches!(target, tsl_mir::CastTarget::Prim(_));
                safepoint(ctx, if is_ref { r } else { 0 });
                r
            }
            Err(err) => {
                raise(ctx, err);
                0
            }
        }
    }
}

pub(super) unsafe extern "C" fn dict_new(
    ctx: *mut VmCtx,
    size: u32,
    is_ref: u32,
    prim: u32,
    keys: u32,
    values: *const u64,
    n: u32,
) -> u64 {
    unsafe {
        let e = env(ctx);
        let layout = ElemLayout {
            size: size as u8,
            is_ref: is_ref != 0,
            prim: prim as u8,
        };
        let keys: Vec<u64> = e.vm.prog.key_lists[keys as usize]
            .iter()
            .map(|k| e.vm.strings[*k as usize])
            .collect();
        let values = std::slice::from_raw_parts(values, n as usize);
        let d = crate::dynamic::dict_new(e.heap, layout, &keys, values);
        safepoint(ctx, d)
    }
}

pub(super) unsafe extern "C" fn dict_get_h(ctx: *mut VmCtx, d: u64, key: u64) -> u64 {
    unsafe {
        let r = crate::dynamic::dict_get(env(ctx).heap, d, key);
        safepoint(ctx, r)
    }
}

pub(super) unsafe extern "C" fn dict_set_h(ctx: *mut VmCtx, d: u64, key: u64, v: u64) {
    unsafe {
        crate::dynamic::dict_set(env(ctx).heap, d, key, v);
        safepoint(ctx, 0);
    }
}

pub(super) unsafe extern "C" fn dict_delete_h(ctx: *mut VmCtx, d: u64, key: u64) -> u32 {
    unsafe { tsl_runtime::dict_delete(d, env(ctx).heap.units(key)) as u32 }
}

pub(super) unsafe extern "C" fn dict_has(ctx: *mut VmCtx, d: u64, key: u64) -> u32 {
    unsafe { tsl_runtime::dict_get(d, env(ctx).heap.units(key)).is_some() as u32 }
}

pub(super) unsafe extern "C" fn dict_keys(ctx: *mut VmCtx, d: u64) -> u64 {
    unsafe {
        let r = env(ctx).heap.dict_keys(d);
        safepoint(ctx, r)
    }
}
