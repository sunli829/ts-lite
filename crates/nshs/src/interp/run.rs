//! The interpreter loop.

use native::Env;

use super::{
    arrays, dynamic,
    enter::{
        host_call, in_env, invoke_native, outer_frames, run_safepoint, Loaded, Outer, Stack, State,
        Unwind, MAX_CALL_DEPTH,
    },
    errors::{array_index_error, fused_null_error, make_error, null_use_error, Trace},
    fast::Fast,
    fields::{field, iface_read, iface_write, itable, set_field},
    machine::alloc_new,
    native, reflect,
    value::{
        class_number, convert, instance_of, missing_elem_of, prim_type_test, prim_typeof,
        type_test, typeof_tag, value_eq,
    },
};
use crate::{
    bytecode::{class_target, ConvOp, ExtOp, Op, Program, Reg, NO_REG},
    runtime::{
        array_get, array_get_u32_unchecked, array_get_u64_unchecked, array_get_u8_unchecked,
        array_get_unchecked, array_len, array_pop, array_set, array_set_u32_unchecked,
        array_set_u64_unchecked, array_set_u8_unchecked, aux_of, is_nullish, num, read_ref_field,
        str_cmp, str_eq, str_len, type_id_of, write_ref_field, ElemLayout, ErrorKind, Raw,
        RuntimeError,
    },
};

pub(crate) struct Frame {
    pub(super) func: u32,
    pub(super) pc: usize,
    pub(super) base: usize,
    pub(super) ret_dst: Reg,
}

/// Runs function `entry` in the interpreter.
pub(crate) fn run(st: State<'_>, entry: u32, args: &[Raw]) -> Result<Option<Raw>, Unwind> {
    let State {
        vm,
        heap,
        globals,
        data,
        limits,
        stack: Stack { regs, frames },
        ctx,
        outer,
        entered_at,
    } = st;
    frames.clear();
    let Loaded {
        prog,
        strings,
        closure_types,
        native,
        ..
    } = vm;
    let prog: &Program = prog;
    let (closure_range, first_class, gc_stress) = (vm.closure_range, vm.first_class, vm.gc_stress);
    let n_classes = prog.classes.len() as u32;
    let has_native = native.is_some();
    let mut cur = entry;
    let mut func = &prog.funcs[cur as usize];
    let mut base = 0usize;
    if regs.len() < func.n_regs as usize {
        regs.resize(func.n_regs as usize, 0);
    }
    regs[..args.len()].copy_from_slice(args);
    if !func.ptr_regs.is_empty() {
        clear_ptr_regs(func, regs, base);
    }
    let mut pc = 0usize;

    macro_rules! r {
        ($x:expr) => {{
            let __idx = base + $x as usize;
            debug_assert!(__idx < regs.len());
            // SAFETY: `regs.len() >= base + func.n_regs` and every bytecode
            // register index is `< func.n_regs`.
            #[allow(unused_unsafe)]
            unsafe {
                *regs.get_unchecked(__idx)
            }
        }};
    }
    macro_rules! set {
        ($d:expr, $v:expr) => {{
            let __v: Raw = $v;
            let __idx = base + $d as usize;
            debug_assert!(__idx < regs.len());
            // SAFETY: as above.
            #[allow(unused_unsafe)]
            unsafe {
                *regs.get_unchecked_mut(__idx) = __v
            };
        }};
    }
    macro_rules! i32_ {
        ($x:expr) => {
            r!($x) as u32 as i32
        };
    }
    macro_rules! i64_ {
        ($x:expr) => {
            r!($x) as i64
        };
    }
    macro_rules! f64_ {
        ($x:expr) => {
            f64::from_bits(r!($x))
        };
    }
    macro_rules! f32_ {
        ($x:expr) => {
            f32::from_bits(r!($x) as u32)
        };
    }
    macro_rules! set_i32 {
        ($d:expr, $v:expr) => {
            set!($d, ($v) as u32 as u64)
        };
    }
    macro_rules! set_i64 {
        ($d:expr, $v:expr) => {
            set!($d, ($v) as u64)
        };
    }
    macro_rules! set_f64 {
        ($d:expr, $v:expr) => {
            set!($d, ($v).to_bits())
        };
    }
    macro_rules! set_f32 {
        ($d:expr, $v:expr) => {
            set!($d, ($v).to_bits() as u64)
        };
    }
    macro_rules! set_bool {
        ($d:expr, $v:expr) => {
            set!($d, ($v) as u64)
        };
    }
    // The frames of this run, `$cur` the function, register base and pc of
    // the current one.
    macro_rules! seg {
        ($cur:expr) => {
            Outer {
                regs: &regs[..],
                frames: &*frames,
                cur: $cur,
                // SAFETY: `ctx` is the machine's context.
                #[allow(unused_unsafe)]
                fbase: unsafe { (*ctx).fstack_top },
                entered_at,
                parent: outer,
            }
        };
        () => {
            seg!(Some((cur, base, pc)))
        };
    }
    // A safepoint after an allocating instruction: every live reference is
    // in a register of a frame, a global or the constant table.
    macro_rules! safepoint {
        () => {
            if gc_stress || heap.should_collect() {
                run_safepoint(vm, heap, globals, limits, &seg!(), ctx);
            }
        };
    }
    // Pushes a frame for `callee_id`, copying arguments from the pool.
    macro_rules! enter {
        ($d:expr, $callee_id:expr, $args:expr) => {
            enter!($d, $callee_id, callee, new_base, {
                let args_off = $args as usize;
                let n_params = callee.n_params as usize;
                let pool = &func.arg_pool;
                for i in 0..n_params {
                    // SAFETY: `args_off + i < pool.len()` and `needed <= regs.len()`.
                    unsafe {
                        let src = *pool.get_unchecked(args_off + i);
                        let val = *regs.get_unchecked(base + src as usize);
                        *regs.get_unchecked_mut(new_base + i) = val;
                    }
                }
            })
        };
        // (`$copy` copies the arguments to register `$new_base` and on.)
        ($d:expr, $callee_id:expr, $callee:ident, $new_base:ident, $copy:block) => {{
            tick!();
            let callee_id: u32 = $callee_id;
            // SAFETY: bytecode only emits valid function indices.
            let $callee = unsafe { prog.funcs.get_unchecked(callee_id as usize) };
            let $new_base = base + func.n_regs as usize;
            let needed = $new_base + $callee.n_regs as usize;
            if regs.len() < needed {
                regs.resize(needed.max(regs.len() * 2), 0);
            }
            $copy
            if frames.len() >= MAX_CALL_DEPTH {
                fail!(RuntimeError::range("maximum call stack size exceeded"));
            }
            frames.push(Frame {
                func: cur,
                pc,
                base,
                ret_dst: $d,
            });
            cur = callee_id;
            func = $callee;
            base = $new_base;
            pc = 0;
            if !func.ptr_regs.is_empty() {
                clear_ptr_regs(func, regs, base);
            }
        }};
    }
    // The frames of this run, innermost first.
    macro_rules! trace {
        () => {{
            let calls =
                std::iter::once((cur, pc)).chain(frames.iter().rev().map(|f| (f.func, f.pc)));
            calls.map(|(f, pc)| {
                let loc = prog.infos[f as usize].loc_at(pc.saturating_sub(1) as u32);
                (f, loc)
            })
        }};
    }
    // Throws an error object: fills in its stack trace if empty, then
    // continues at the innermost handler, unwinding frames as needed.
    macro_rules! throw_value {
        ($exc:expr) => {{
            let exc: Raw = $exc;
            if prog.errors.is_some() {
                vm.stacks.fill(heap, prog, first_class, exc, |trace| {
                    trace.extend(trace!());
                    outer_frames(prog, ctx, entered_at, outer, trace);
                });
            }
            loop {
                let at = pc.wrapping_sub(1) as u32;
                if let Some(h) = func.handlers.iter().find(|h| at >= h.start && at < h.end) {
                    regs[base + h.reg as usize] = exc;
                    pc = h.target as usize;
                    break;
                }
                match frames.pop() {
                    Some(f) => {
                        cur = f.func;
                        func = &prog.funcs[cur as usize];
                        pc = f.pc;
                        base = f.base;
                    }
                    None => return Err(Unwind::Thrown(exc)),
                }
            }
            continue;
        }};
    }
    // A runtime error: thrown as a TypeScript error object when the error
    // classes exist, otherwise returned to the host directly.
    macro_rules! fail {
        ($e:expr) => {{
            let mut err: RuntimeError = $e;
            match &prog.errors {
                Some(info) if !err.is_uncatchable() => {
                    let exc = make_error(heap, prog, first_class, info, &err);
                    throw_value!(exc)
                }
                _ => {
                    // Without error classes, and for interrupts (which
                    // handlers do not catch): back to the host.
                    let mut trace: Trace = trace!().collect();
                    outer_frames(prog, ctx, entered_at, outer, &mut trace);
                    for (f, loc) in trace {
                        prog.push_frames(f, loc, &mut err.stack);
                    }
                    return Err(Unwind::Error(err));
                }
            }
        }};
    }
    // Uses one unit of fuel when limits are enabled; checks interrupts and
    // limits when the slice runs out.
    macro_rules! tick {
        () => {
            if limits.enabled {
                // SAFETY: `ctx` is the machine's context.
                let c = unsafe { &mut *ctx };
                c.fuel -= 1;
                if c.fuel < 0 {
                    if let Err(e) = limits.tick(c) {
                        fail!(e);
                    }
                }
            }
        };
    }
    // How many jumps back there are between two looks at whether a loop
    // should go on in native code (`round!`).
    let slice = native.as_ref().map_or(u32::MAX, |n| n.slice());
    let mut rounds = slice;
    let mut fast = Fast::new(vm, cur);
    // After a jump back: from time to time, whether the loop should go on in
    // native code.
    macro_rules! round {
        () => {
            rounds -= 1;
            if rounds == 0 {
                break;
            }
        };
    }
    macro_rules! jmp_rel {
        ($rel:expr) => {{
            let __rel: i16 = $rel;
            if __rel < 0 {
                tick!();
            }
            pc = pc.wrapping_add_signed(__rel as isize);
            if __rel < 0 {
                round!();
            }
        }};
    }
    // Calls `callee`: natively compiled functions run directly (their
    // errors are raised here), others get a new interpreter frame.
    macro_rules! invoke {
        ($d:expr, $callee:expr, $args:expr) => {{
            let d: Reg = $d;
            let callee_id: u32 = $callee;
            let args: u32 = $args;
            if !has_native {
                enter!(d, callee_id, args)
            } else {
                let n = prog.funcs[callee_id as usize].n_params as usize;
                // Compiles the callee on its first call (when lazy).
                let compiled = native.as_ref().and_then(|c| c.entry_tiered(callee_id));
                if let Some(entry) = compiled.filter(|_| n <= 16) {
                    let mut argv = [0 as Raw; 16];
                    for (i, slot) in argv.iter_mut().enumerate().take(n) {
                        *slot = regs[base + func.arg_pool[args as usize + i] as usize];
                    }
                    let seg = seg!();
                    match invoke_native(
                        vm,
                        heap,
                        globals,
                        data,
                        limits,
                        seg,
                        ctx,
                        entry,
                        &argv[..n],
                    ) {
                        Ok(v) => {
                            if d != NO_REG {
                                set!(d, v);
                            }
                        }
                        Err(Unwind::Thrown(exc)) => throw_value!(exc),
                        Err(Unwind::Error(err)) => return Err(Unwind::Error(err)),
                    }
                } else {
                    enter!(d, callee_id, args)
                }
            }
        }};
    }

    // The value of `$call`, a call of a function of `native` that may run
    // TypeScript code and leaves errors pending (with the environment such
    // functions need); a pending error is thrown.
    macro_rules! in_native {
        ($call:expr) => {{
            let mut env = Env::new(vm, &mut *heap, &mut *data, &mut *limits, seg!());
            let r = in_env(ctx, &mut env, globals, || {
                // SAFETY: the environment is set for this call.
                #[allow(unused_unsafe)]
                unsafe {
                    $call
                }
            });
            // SAFETY: `ctx` is the machine's context.
            let c = unsafe { &mut *ctx };
            c.trace_len = 0;
            match env.take_pending(c) {
                None => r,
                Some(Unwind::Thrown(exc)) => throw_value!(exc),
                Some(Unwind::Error(err)) => fail!(err),
            }
        }};
    }

    // The object of an array or field instruction (`Op::checks_null`):
    // `undefined` / `null` fails as the null check fused into it would.
    macro_rules! obj {
        ($o:expr) => {{
            let __v = r!($o);
            if is_nullish(__v) {
                fail!(fused_null_error(
                    prog,
                    cur,
                    (pc - 1) as u32,
                    __v,
                    &regs[base..]
                ));
            }
            __v
        }};
    }

    // (The inner loop ends only at a jump back: `round!`.)
    loop {
        if rounds == 0 {
            rounds = slice;
            let at = native.as_ref().and_then(|n| {
                let l = func
                    .loops
                    .binary_search_by_key(&(pc as u32), |l| l.pc)
                    .ok()?;
                let l = &func.loops[l];
                let entry =
                    n.entry_at(cur, slice, l.block, || l.live.iter().map(|v| v.0).collect())?;
                Some((entry, l))
            });
            if let Some((entry, l)) = at {
                let args: Vec<Raw> = l.live.iter().map(|v| r!(v.1)).collect();
                // The native code takes the place of the frame: what it returns
                // or throws goes to the caller.
                let seg = seg!(None);
                let done = invoke_native(vm, heap, globals, data, limits, seg, ctx, entry, &args);
                let returns = func.ret.is_some();
                let done = match done {
                    Ok(v) => Ok(v),
                    Err(Unwind::Thrown(exc)) => Err(exc),
                    Err(e) => return Err(e),
                };
                let Some(f) = frames.pop() else {
                    return match done {
                        Ok(v) => Ok(returns.then_some(v)),
                        Err(exc) => Err(Unwind::Thrown(exc)),
                    };
                };
                cur = f.func;
                func = &prog.funcs[cur as usize];
                pc = f.pc;
                base = f.base;
                match done {
                    Ok(v) if returns && f.ret_dst != NO_REG => set!(f.ret_dst, v),
                    Ok(_) => {}
                    Err(exc) => throw_value!(exc),
                }
            }
        }
        loop {
            // Most are done there; the next that is not, here.
            // SAFETY: `ctx` is the machine's context.
            let fuel = unsafe { &raw mut (*ctx).fuel };
            fast.fuel = if limits.enabled {
                fuel
            } else {
                std::ptr::null_mut()
            };
            fast.heap = &mut *heap;
            fast.globals = globals.as_mut_ptr();
            fast.regs = &mut *regs;
            fast.frames = &mut *frames;
            (fast.cur, fast.func, fast.base, fast.rounds) = (cur, func, base, rounds);
            // SAFETY: the pointers are to what this run works with.
            pc = unsafe { fast.go(pc) };
            (cur, func, base, rounds) = (fast.cur, fast.func, fast.base, fast.rounds);
            let code = &func.code[..];
            debug_assert!(pc < code.len());
            // SAFETY: bytecode always terminates with
            // Ret/RetVoid/Throw/Unreachable and all jump targets are validated
            // at codegen time.
            let op = unsafe { *code.get_unchecked(pc) };
            pc += 1;
            match op {
                Op::ConstI32 { d, v } => set_i32!(d, v),
                Op::ConstK { d, k } => set!(d, unsafe { *prog.consts.get_unchecked(k as usize) }),
                Op::ConstStr { d, s } => set!(d, unsafe { *strings.get_unchecked(s as usize) }),
                Op::Mov { d, s } => set!(d, r!(s)),

                Op::AddI32 { d, a, b } => set_i32!(d, i32_!(a).wrapping_add(i32_!(b))),
                Op::AddI32Imm { d, a, imm } => set_i32!(d, i32_!(a).wrapping_add(imm as i32)),
                Op::SubI32 { d, a, b } => set_i32!(d, i32_!(a).wrapping_sub(i32_!(b))),
                Op::MulI32 { d, a, b } => set_i32!(d, i32_!(a).wrapping_mul(i32_!(b))),
                Op::DivI32 { d, a, b } => {
                    let y = i32_!(b);
                    if y == 0 {
                        fail!(RuntimeError::range("integer division by zero"));
                    }
                    set_i32!(d, i32_!(a).wrapping_div(y));
                }
                Op::RemI32 { d, a, b } => {
                    let y = i32_!(b);
                    if y == 0 {
                        fail!(RuntimeError::range("integer remainder by zero"));
                    }
                    set_i32!(d, i32_!(a).wrapping_rem(y));
                }
                Op::ShlI32 { d, a, b } => set_i32!(d, i32_!(a).wrapping_shl(i32_!(b) as u32)),
                Op::ShrI32 { d, a, b } => set_i32!(d, i32_!(a).wrapping_shr(i32_!(b) as u32)),
                Op::UShrI32 { d, a, b } => {
                    set_i32!(d, (i32_!(a) as u32).wrapping_shr(i32_!(b) as u32) as i32)
                }
                Op::AndI32 { d, a, b } => set_i32!(d, i32_!(a) & i32_!(b)),
                Op::OrI32 { d, a, b } => set_i32!(d, i32_!(a) | i32_!(b)),
                Op::XorI32 { d, a, b } => set_i32!(d, i32_!(a) ^ i32_!(b)),
                Op::NegI32 { d, s } => set_i32!(d, i32_!(s).wrapping_neg()),
                Op::BitNotI32 { d, s } => set_i32!(d, !i32_!(s)),

                Op::AddI64 { d, a, b } => set_i64!(d, i64_!(a).wrapping_add(i64_!(b))),
                Op::SubI64 { d, a, b } => set_i64!(d, i64_!(a).wrapping_sub(i64_!(b))),
                Op::MulI64 { d, a, b } => set_i64!(d, i64_!(a).wrapping_mul(i64_!(b))),
                Op::DivI64 { d, a, b } => {
                    let y = i64_!(b);
                    if y == 0 {
                        fail!(RuntimeError::range("integer division by zero"));
                    }
                    set_i64!(d, i64_!(a).wrapping_div(y));
                }
                Op::RemI64 { d, a, b } => {
                    let y = i64_!(b);
                    if y == 0 {
                        fail!(RuntimeError::range("integer remainder by zero"));
                    }
                    set_i64!(d, i64_!(a).wrapping_rem(y));
                }
                Op::ShlI64 { d, a, b } => set_i64!(d, i64_!(a).wrapping_shl(i64_!(b) as u32)),
                Op::ShrI64 { d, a, b } => set_i64!(d, i64_!(a).wrapping_shr(i64_!(b) as u32)),
                Op::UShrI64 { d, a, b } => {
                    set_i64!(d, (i64_!(a) as u64).wrapping_shr(i64_!(b) as u32) as i64)
                }
                Op::AndI64 { d, a, b } => set_i64!(d, i64_!(a) & i64_!(b)),
                Op::OrI64 { d, a, b } => set_i64!(d, i64_!(a) | i64_!(b)),
                Op::XorI64 { d, a, b } => set_i64!(d, i64_!(a) ^ i64_!(b)),
                Op::NegI64 { d, s } => set_i64!(d, i64_!(s).wrapping_neg()),
                Op::BitNotI64 { d, s } => set_i64!(d, !i64_!(s)),

                Op::AddF64 { d, a, b } => set_f64!(d, f64_!(a) + f64_!(b)),
                Op::Math { d, op, a, b } => {
                    set_f64!(d, crate::mir::eval_math(op, f64_!(a), f64_!(b)))
                }
                Op::SubF64 { d, a, b } => set_f64!(d, f64_!(a) - f64_!(b)),
                Op::MulF64 { d, a, b } => set_f64!(d, f64_!(a) * f64_!(b)),
                Op::DivF64 { d, a, b } => set_f64!(d, f64_!(a) / f64_!(b)),
                Op::RemF64 { d, a, b } => set_f64!(d, num::rem(f64_!(a), f64_!(b))),
                Op::PowF64 { d, a, b } => set_f64!(d, num::js_pow(f64_!(a), f64_!(b))),
                Op::NegF64 { d, s } => set_f64!(d, -f64_!(s)),

                Op::AddF32 { d, a, b } => set_f32!(d, f32_!(a) + f32_!(b)),
                Op::SubF32 { d, a, b } => set_f32!(d, f32_!(a) - f32_!(b)),
                Op::MulF32 { d, a, b } => set_f32!(d, f32_!(a) * f32_!(b)),
                Op::DivF32 { d, a, b } => set_f32!(d, f32_!(a) / f32_!(b)),
                Op::RemF32 { d, a, b } => set_f32!(d, f32_!(a) % f32_!(b)),
                Op::PowF32 { d, a, b } => {
                    set_f32!(d, num::js_pow(f32_!(a) as f64, f32_!(b) as f64) as f32)
                }
                Op::NegF32 { d, s } => set_f32!(d, -f32_!(s)),

                // (A boolean is true when its low bit is set: `undefined` and
                // `null` in a boolean slot are even.)
                Op::NotBool { d, s } => set_bool!(d, r!(s) & 1 == 0),

                Op::EqI32 { d, a, b } => set_bool!(d, i32_!(a) == i32_!(b)),
                Op::NeI32 { d, a, b } => set_bool!(d, i32_!(a) != i32_!(b)),
                Op::LtI32 { d, a, b } => set_bool!(d, i32_!(a) < i32_!(b)),
                Op::LeI32 { d, a, b } => set_bool!(d, i32_!(a) <= i32_!(b)),
                Op::EqI64 { d, a, b } => set_bool!(d, i64_!(a) == i64_!(b)),
                Op::NeI64 { d, a, b } => set_bool!(d, i64_!(a) != i64_!(b)),
                Op::LtI64 { d, a, b } => set_bool!(d, i64_!(a) < i64_!(b)),
                Op::LeI64 { d, a, b } => set_bool!(d, i64_!(a) <= i64_!(b)),
                Op::EqF64 { d, a, b } => set_bool!(d, num::f64_eq(f64_!(a), f64_!(b))),
                Op::NeF64 { d, a, b } => set_bool!(d, !num::f64_eq(f64_!(a), f64_!(b))),
                Op::LtF64 { d, a, b } => set_bool!(d, f64_!(a) < f64_!(b)),
                Op::LeF64 { d, a, b } => set_bool!(d, f64_!(a) <= f64_!(b)),
                Op::EqF32 { d, a, b } => set_bool!(d, f32_!(a) == f32_!(b)),
                Op::NeF32 { d, a, b } => set_bool!(d, f32_!(a) != f32_!(b)),
                Op::LtF32 { d, a, b } => set_bool!(d, f32_!(a) < f32_!(b)),
                Op::LeF32 { d, a, b } => set_bool!(d, f32_!(a) <= f32_!(b)),
                // SAFETY (string operations): string registers hold live
                // strings of `heap`.
                Op::EqStr { d, a, b } => set_bool!(d, unsafe { str_eq(r!(a), r!(b)) }),
                Op::NeStr { d, a, b } => set_bool!(d, !unsafe { str_eq(r!(a), r!(b)) }),
                Op::LtStr { d, a, b } => set_bool!(d, unsafe { str_cmp(r!(a), r!(b)) }.is_lt()),
                Op::LeStr { d, a, b } => set_bool!(d, unsafe { str_cmp(r!(a), r!(b)) }.is_le()),

                Op::Conv { op, d, s } => {
                    let v = r!(s);
                    set!(d, convert(op, v, heap));
                    if matches!(
                        op,
                        ConvOp::BoolToStr
                            | ConvOp::I32ToStr
                            | ConvOp::I64ToStr
                            | ConvOp::F32ToStr
                            | ConvOp::F64ToStr
                            | ConvOp::UnionToStr
                    ) {
                        safepoint!();
                    }
                }
                Op::StrLen { d, s } => set_i32!(d, unsafe { str_len(r!(s)) } as i32),
                Op::StrIndex { d, s, i } => match unsafe { heap.str_index(r!(s), i32_!(i) as f64) }
                {
                    Ok(c) => {
                        set!(d, c);
                        safepoint!();
                    }
                    Err(e) => fail!(e),
                },
                Op::StrCodeUnit { d, s, i } => {
                    set_f64!(d, unsafe { heap.char_code_at(r!(s), f64_!(i)) })
                }
                Op::StrCodePointStr { d, s, i } => {
                    match unsafe { heap.code_point_string(r!(s), i32_!(i)) } {
                        Ok(c) => {
                            set!(d, c);
                            safepoint!();
                        }
                        Err(e) => fail!(e),
                    }
                }
                Op::StrCharLen { d, s, i } => match unsafe { heap.code_point_len(r!(s), i32_!(i)) }
                {
                    Ok(n) => set_i32!(d, n),
                    Err(e) => fail!(e),
                },
                Op::ToIndex { d, s } => {
                    set_i32!(d, crate::runtime::num::f64_to_index(f64_!(s)));
                }
                // SAFETY (array ops): reference registers hold live objects of
                // `heap`; the type checker guarantees they are arrays.
                Op::ArrLen { d, a } => set_i32!(d, unsafe { array_len(obj!(a)) } as i32),
                Op::ArrGet { d, a, i } => {
                    let index = i32_!(i) as i64;
                    match unsafe { array_get(obj!(a), index) } {
                        Some(v) => set!(d, v),
                        None => match unsafe { missing_elem_of(r!(a)) } {
                            Some(v) => set!(d, v),
                            None => fail!(array_index_error(r!(a), index)),
                        },
                    }
                }
                Op::ArrGetU8Fast { d, a, i } => {
                    set!(d, unsafe {
                        array_get_u8_unchecked(obj!(a), i32_!(i) as u32)
                    });
                }
                Op::ArrGetI32Fast { d, a, i } => {
                    set!(d, unsafe {
                        array_get_u32_unchecked(obj!(a), i32_!(i) as u32)
                    });
                }
                Op::ArrGetF64Fast { d, a, i } => {
                    set!(d, unsafe {
                        array_get_u64_unchecked(obj!(a), i32_!(i) as u32)
                    });
                }
                Op::ArrGetRefFast { d, a, i } => {
                    set!(d, unsafe { array_get_unchecked(obj!(a), i32_!(i) as u32) });
                }
                Op::ArrSet { a, i, v } => {
                    let index = i32_!(i) as i64;
                    let arr = obj!(a);
                    let value = r!(v);
                    if !unsafe { heap.array_set_shaded(arr, index, value) } {
                        match unsafe { heap.array_set_grow(arr, index, value) } {
                            Ok(true) => safepoint!(),
                            Ok(false) => fail!(array_index_error(arr, index)),
                            Err(e) => fail!(e),
                        }
                    }
                }
                Op::ArrSetU8Fast { a, i, v } => {
                    unsafe { array_set_u8_unchecked(obj!(a), i32_!(i) as u32, r!(v)) };
                }
                Op::ArrSetI32Fast { a, i, v } => {
                    unsafe { array_set_u32_unchecked(obj!(a), i32_!(i) as u32, r!(v)) };
                }
                Op::ArrSetF64Fast { a, i, v } => {
                    unsafe { array_set_u64_unchecked(obj!(a), i32_!(i) as u32, r!(v)) };
                }
                Op::BytesGet { d, b, o, kind } => {
                    let (op, little) = crate::bytecode::bytes_op(kind);
                    let args = [r!(b), r!(o), little as Raw];
                    // SAFETY: the checker gives the arguments their types.
                    match unsafe { crate::runtime::bytes::bytes_op(op, &args) } {
                        Ok(v) => set!(d, v),
                        Err(e) => fail!(e),
                    }
                }
                Op::BytesSet { b, o, v, kind } => {
                    let (op, little) = crate::bytecode::bytes_op(kind);
                    let args = [r!(b), r!(o), r!(v), little as Raw];
                    // SAFETY: as above.
                    if let Err(e) = unsafe { crate::runtime::bytes::bytes_op(op, &args) } {
                        fail!(e);
                    }
                }
                Op::ElemIndex { d, i, len } => {
                    match crate::runtime::bytes::elem_index(
                        f64::from_bits(r!(i) as u64),
                        i32_!(len),
                    ) {
                        Ok(k) => set_i32!(d, k),
                        Err(e) => fail!(e),
                    }
                }
                Op::ElemSlot { d, i, len } => {
                    let k =
                        crate::runtime::bytes::elem_index(f64::from_bits(r!(i) as u64), i32_!(len));
                    set_i32!(d, k.unwrap_or(-1));
                }
                Op::ArrSetRefFast { a, i, v } => {
                    unsafe { heap.array_set_unchecked_shaded(obj!(a), i32_!(i) as u32, r!(v)) };
                }
                Op::ArrPush { d, a, v } => {
                    let len = match unsafe { heap.array_push(r!(a), r!(v)) } {
                        Ok(len) => len,
                        Err(e) => fail!(e),
                    };
                    if d != NO_REG {
                        set_i32!(d, len as i32);
                    }
                    safepoint!();
                }
                // (An empty array gives `undefined`.)
                Op::ArrPop { d, a } => match unsafe { array_pop(r!(a)) } {
                    Some(v) => set!(d, v),
                    None => match unsafe { missing_elem_of(r!(a)) } {
                        Some(m) => set!(d, m),
                        None => fail!(RuntimeError::nullish()),
                    },
                },
                Op::StrIndexF64 { d, s, i } => match unsafe { heap.str_index(r!(s), f64_!(i)) } {
                    Ok(c) => {
                        set!(d, c);
                        safepoint!();
                    }
                    Err(e) => fail!(e),
                },

                Op::GlobalGet { d, g } => set!(d, unsafe { *globals.get_unchecked(g as usize) }),
                Op::GlobalSet { g, s } => {
                    let v = r!(s);
                    unsafe { *globals.get_unchecked_mut(g as usize) = v };
                }

                Op::Call {
                    d,
                    func: callee_id,
                    args,
                } => invoke!(d, callee_id as u32, args as u32),
                Op::CallVirt { d, slot, args } => {
                    let receiver = r!(unsafe { *func.arg_pool.get_unchecked(args as usize) });
                    // SAFETY: the receiver is a live object of `heap`.
                    let class = unsafe { type_id_of(receiver) } - first_class;
                    let callee = unsafe { prog.dispatch.vtable_unchecked(class, slot.into()) };
                    invoke!(d, callee, args as u32)
                }
                Op::New { d, class } => {
                    let obj = alloc_new(heap, prog, first_class, class);
                    set!(d, obj);
                    safepoint!();
                }
                Op::SetOwn { o, own } => {
                    // SAFETY: `o` was just allocated.
                    unsafe { heap.set_own_list_number(r!(o), own) };
                }
                Op::Init { o, k } => {
                    // SAFETY: `o` was just allocated, and the image is of its
                    // class.
                    unsafe {
                        init_from_image(r!(o) as *mut u8, prog.consts.as_ptr().add(k as usize))
                    };
                }
                // SAFETY (field ops): reference registers hold live objects of
                // `heap`, and the compiler only emits offsets inside the
                // object's class layout.
                Op::FGet8 { d, o, off } => set!(d, unsafe { field::<u8>(obj!(o), off) } as Raw),
                Op::FGet32 { d, o, off } => set!(d, unsafe { field::<u32>(obj!(o), off) } as Raw),
                Op::FGet64 { d, o, off } => set!(d, unsafe { field::<u64>(obj!(o), off) }),
                Op::FGetRef { d, o, off } => set!(d, unsafe { read_ref_field(obj!(o), off) }),
                Op::FSet8 { o, off, v } => unsafe { set_field::<u8>(obj!(o), off, r!(v) as u8) },
                Op::FSet32 { o, off, v } => unsafe { set_field::<u32>(obj!(o), off, r!(v) as u32) },
                Op::FSet64 { o, off, v } => unsafe { set_field::<u64>(obj!(o), off, r!(v)) },
                Op::FSetRef { o, off, v } => {
                    let obj = obj!(o);
                    let val = r!(v);
                    // SAFETY: the object and the stored value are live (or
                    // `null` / `undefined`).
                    unsafe { heap.write_barrier(obj, val) };
                    unsafe { write_ref_field(obj, off, val) }
                }
                Op::BoxNew { d, is_ref } => {
                    let b = heap.alloc_box(is_ref);
                    set!(d, b);
                    safepoint!();
                }
                // SAFETY (boxes and closures): reference registers hold live
                // objects of `heap` of the kind the compiler expects.
                Op::BoxGet { d, b } => set!(d, unsafe { field::<u64>(r!(b), 8) }),
                Op::BoxSet { b, v } => unsafe { set_field::<u64>(r!(b), 8, r!(v)) },
                Op::BoxSetRef { b, v } => {
                    let obj = r!(b);
                    let val = r!(v);
                    // SAFETY: as above.
                    unsafe { heap.write_barrier(obj, val) };
                    unsafe { set_field::<u64>(obj, 8, val) }
                }
                Op::CapGet { d, env, idx } => {
                    set!(d, unsafe { field::<u64>(r!(env), 8 + 8 * idx) });
                }
                Op::CapSet { env, idx, v } => {
                    unsafe { set_field::<u64>(r!(env), 8 + 8 * idx, r!(v)) };
                }
                Op::CapSetRef { env, idx, v } => {
                    let obj = r!(env);
                    let val = r!(v);
                    // SAFETY: as above.
                    unsafe { heap.write_barrier(obj, val) };
                    unsafe { set_field::<u64>(obj, 8 + 8 * idx, val) };
                }
                Op::CallClo { d, args } => {
                    let closure = r!(unsafe { *func.arg_pool.get_unchecked(args as usize) });
                    let callee = unsafe { aux_of(closure) };
                    invoke!(d, callee, args)
                }
                Op::BoxPrim { d, s, kind } => {
                    let p = heap.alloc_prim(kind.tag(), r!(s));
                    set!(d, p);
                    safepoint!();
                }
                // SAFETY (union ops): union registers hold 0 or live objects.
                Op::UnboxPrim { d, s, kind } => {
                    set!(d, unsafe { crate::runtime::unbox_prim(kind.tag(), r!(s)) })
                }
                Op::TypeOf { d, s, prim } => {
                    let tag = match prim {
                        Some(k) => prim_typeof(k, r!(s)),
                        None => typeof_tag(
                            prog,
                            first_class,
                            unsafe { heap.kind_of(r!(s)) },
                            closure_range,
                        ),
                    };
                    let st = heap.alloc_str(tag);
                    set!(d, st);
                    safepoint!();
                }
                Op::ValueEq { d, a, b, equal } => {
                    let eq = unsafe { value_eq(heap, r!(a), r!(b)) };
                    set_bool!(d, eq == equal);
                }
                Op::DynIndex { d, o, i } => {
                    // SAFETY: `any` registers hold 0 or live objects.
                    match unsafe { dynamic::dyn_index(heap, prog, first_class, r!(o), r!(i)) } {
                        Ok(v) => {
                            set!(d, v);
                            safepoint!();
                        }
                        Err(e) => fail!(e),
                    }
                }
                // SAFETY (dictionary ops): the type checker guarantees a live
                // dictionary and a string key.
                Op::DictGet { d, o, k } => {
                    let v = unsafe { dynamic::dict_get(heap, r!(o), r!(k)) };
                    set!(d, v);
                    safepoint!();
                }
                Op::DictSet { o, k, v } => {
                    unsafe { dynamic::dict_set(heap, r!(o), r!(k), r!(v)) };
                    safepoint!();
                }
                Op::DictDelete { d, o, k } => {
                    let key = unsafe { heap.units(r!(k)) };
                    set_bool!(d, unsafe { crate::runtime::dict_delete(r!(o), key) });
                }
                Op::DictHas { d, o, k } => {
                    let key = unsafe { heap.units(r!(k)) };
                    set_bool!(d, unsafe { crate::runtime::dict_get(r!(o), key) }.is_some());
                }
                Op::DictKeys { d, o } => {
                    let ks = unsafe { heap.dict_keys(r!(o), false) };
                    set!(d, ks);
                    safepoint!();
                }
                Op::NullTest { d, s, test } => {
                    let v = r!(s);
                    set_bool!(
                        d,
                        match test {
                            0 => v == crate::runtime::UNDEFINED,
                            1 => v == crate::runtime::NULL,
                            _ => is_nullish(v),
                        }
                    )
                }
                Op::CheckNonNull { s, what, aux } => {
                    let v = r!(s);
                    if is_nullish(v) {
                        // (`aux` is a register only for the index keys.)
                        let index = if what >> 2 == crate::runtime::null_use::KEY_NAME {
                            0
                        } else {
                            r!(aux)
                        };
                        fail!(null_use_error(prog, v, what, aux, index));
                    }
                }

                Op::Ext { idx } => match unsafe { *func.ext.get_unchecked(idx as usize) } {
                    ExtOp::Intrinsic { d, op, args, n }
                    | ExtOp::BytesRange { d, op, args, n }
                    | ExtOp::ArrayFind { d, op, args, n } => {
                        let mut argv = [0 as Raw; crate::bytecode::MAX_INTRINSIC_ARGS];
                        for (i, slot) in argv.iter_mut().enumerate().take(n as usize) {
                            *slot = r!(func.arg_pool[args as usize + i]);
                        }
                        let console = super::host::console_of(op, data);
                        let argv = &argv[..n as usize];
                        // SAFETY: the checker gives the arguments their types.
                        let result = match unsafe {
                            reflect::program_intrinsic(op, heap, prog, first_class, argv)
                        } {
                            Some(r) => r,
                            None => unsafe { heap.intrinsic(op, argv, console) },
                        };
                        match result {
                            Ok(v) => {
                                if d != NO_REG {
                                    set!(d, v);
                                }
                            }
                            Err(e) => fail!(e),
                        }
                        safepoint!();
                    }
                    ExtOp::FieldsCopy { o, s, k } => {
                        let list = &prog.consts[k as usize..];
                        let (o, s) = (r!(o) as *mut u8, r!(s) as *const u8);
                        for range in &list[1..=list[0] as usize] {
                            let (start, size) = ((range >> 32) as usize, *range as u32 as usize);
                            // SAFETY: both objects have these bytes. `o` was
                            // just allocated (it is new to the collector).
                            unsafe {
                                std::ptr::copy_nonoverlapping(s.add(start), o.add(start), size)
                            };
                        }
                    }
                    ExtOp::ArrNew {
                        d,
                        size,
                        is_ref,
                        prim,
                        args,
                        n,
                        ty,
                    } => {
                        let arr = heap.alloc_array(ElemLayout { size, is_ref, prim }, n as u32);
                        // SAFETY: `arr` was just allocated with `n` elements.
                        unsafe {
                            crate::runtime::set_array_type(arr, heap.array_type_id(ty));
                            for k in 0..n as usize {
                                let v = r!(func.arg_pool[args as usize + k]);
                                array_set(arr, k as i64, v);
                            }
                        }
                        set!(d, arr);
                        safepoint!();
                    }
                    ExtOp::ArrTag { a, ty } => {
                        // SAFETY: array registers hold live arrays.
                        unsafe { crate::runtime::set_array_type(r!(a), heap.array_type_id(ty)) };
                    }
                    ExtOp::ArrStoreCheck { d, a, i, v, ty } => {
                        // SAFETY: array registers hold live arrays, reference
                        // registers 0 or live objects.
                        let r = unsafe {
                            arrays::array_store_check(
                                heap,
                                prog,
                                first_class,
                                r!(a),
                                r!(i) as i32 as i64,
                                r!(v),
                                Some(ty),
                            )
                        };
                        match r {
                            Ok(v) => set!(d, v),
                            Err(e) => fail!(e),
                        }
                        safepoint!();
                    }
                    ExtOp::Call {
                        d,
                        func: callee_id,
                        args,
                    } => invoke!(d, callee_id, args),
                    ExtOp::CallVirt { d, slot, args } => {
                        let receiver = r!(func.arg_pool[args as usize]);
                        // SAFETY: the receiver is a live object of `heap`.
                        let class = unsafe { type_id_of(receiver) } - first_class;
                        let callee = prog.dispatch.vtable(class, slot);
                        invoke!(d, callee, args)
                    }
                    ExtOp::Concat { d, args, n } => {
                        let pool = &func.arg_pool[args as usize..];
                        let mut parts = [0; 16];
                        let kinds =
                            (0..4).fold(0u64, |k, i| k | (pool[n as usize + i] as u64) << (16 * i));
                        let r = if n as usize <= parts.len() {
                            for (i, p) in parts.iter_mut().enumerate().take(n as usize) {
                                *p = r!(pool[i]);
                            }
                            // SAFETY: string operands are live strings.
                            unsafe { heap.concat(&parts[..n as usize], kinds) }
                        } else {
                            let all: Vec<Raw> = (0..n as usize).map(|i| r!(pool[i])).collect();
                            // SAFETY: as above.
                            unsafe { heap.concat(&all, kinds) }
                        };
                        match r {
                            Ok(s) => {
                                set!(d, s);
                                safepoint!();
                            }
                            Err(e) => fail!(e),
                        }
                    }
                    ExtOp::IGet {
                        d,
                        o,
                        iface,
                        member,
                    } => {
                        // SAFETY: interface registers hold live objects.
                        match unsafe { iface_read(prog, heap, first_class, r!(o), iface, member) } {
                            Some(v) => set!(d, v),
                            None => {
                                let obj = r!(o);
                                let v = in_native!(native::dynamic::iface_get_dyn(
                                    ctx,
                                    obj,
                                    iface as u32,
                                    member as u32
                                ));
                                set!(d, v);
                            }
                        }
                    }
                    ExtOp::ISet {
                        o,
                        iface,
                        member,
                        v,
                    } => {
                        // SAFETY: as above.
                        let written = unsafe {
                            iface_write(prog, heap, first_class, r!(o), iface, member, r!(v))
                        };
                        if !written {
                            let (obj, val) = (r!(o), r!(v));
                            in_native!({
                                native::dynamic::iface_set_dyn(
                                    ctx,
                                    obj,
                                    iface as u32,
                                    member as u32,
                                    val,
                                );
                                0
                            });
                        }
                    }
                    ExtOp::ICall {
                        d,
                        iface,
                        method,
                        args,
                    } => {
                        let receiver = r!(func.arg_pool[args as usize]);
                        let Some(t) = itable(prog, heap, receiver, first_class, iface) else {
                            let n = prog
                                .ifaces
                                .get(iface as usize)
                                .and_then(|m| m.methods.get(method as usize))
                                .map_or(1, |m| m.params.len() + 1);
                            let argv: Vec<Raw> = (0..n)
                                .map(|i| r!(func.arg_pool[args as usize + i]))
                                .collect();
                            let r = in_native!(native::dynamic::call_iface_dyn(
                                ctx,
                                iface as u32,
                                method as u32,
                                &argv
                            ));
                            if d != NO_REG {
                                set!(d, r);
                            }
                            continue;
                        };
                        let callee = t.method(method as usize);
                        invoke!(d, callee, args)
                    }
                    ExtOp::NewClo {
                        d,
                        func: f,
                        args,
                        n,
                    } => {
                        let ty = crate::runtime::GcTypeId(closure_types[f as usize]);
                        let obj = heap.alloc_object_aux(ty, 8 + 8 * n as u32, f);
                        for k in 0..n as usize {
                            let v = r!(func.arg_pool[args as usize + k]);
                            unsafe { set_field::<u64>(obj, 8 + 8 * k as u16, v) };
                        }
                        set!(d, obj);
                        safepoint!();
                    }
                    ExtOp::TypeTest { d, s, test, prim } => {
                        let ok = match prim {
                            Some(k) => prim_type_test(k, r!(s), test),
                            // SAFETY: tested registers hold 0 or live objects.
                            None => unsafe {
                                type_test(prog, heap, first_class, closure_range, r!(s), test)
                            },
                        };
                        set_bool!(d, ok);
                    }
                    ExtOp::CheckedCast { d, s, t } => {
                        // SAFETY: `any` registers hold 0 or live objects.
                        let r = unsafe {
                            dynamic::checked_cast(
                                heap,
                                prog,
                                first_class,
                                r!(s),
                                &prog.casts[t as usize],
                            )
                        };
                        match r {
                            Ok(v) => {
                                set!(d, v);
                                safepoint!();
                            }
                            Err(e) => fail!(e),
                        }
                    }
                    ExtOp::DictNew {
                        d,
                        size,
                        is_ref,
                        prim,
                        ty,
                        keys,
                        args,
                        n,
                    } => {
                        let keys: Vec<Raw> = prog.key_lists[keys as usize]
                            .iter()
                            .map(|k| strings[*k as usize])
                            .collect();
                        let values: Vec<Raw> = (0..n as usize)
                            .map(|i| r!(func.arg_pool[args as usize + i]))
                            .collect();
                        let layout = ElemLayout { size, is_ref, prim };
                        let dict = dynamic::dict_new(heap, layout, ty, &keys, &values);
                        set!(d, dict);
                        safepoint!();
                    }
                    op @ (ExtOp::DynCall { d, .. } | ExtOp::DynGet { d, .. }) => {
                        // (Few need no memory of their own.)
                        let mut few = [0 as Raw; 6];
                        let mut many = Vec::new();
                        let argv: &[Raw] = match op {
                            ExtOp::DynCall { args, n, .. } => {
                                let args = &func.arg_pool[args as usize..][..n as usize];
                                if let Some(few) = few.get_mut(..args.len()) {
                                    for (to, &from) in few.iter_mut().zip(args) {
                                        *to = r!(from);
                                    }
                                    few
                                } else {
                                    many.extend(args.iter().map(|&from| r!(from)));
                                    &many
                                }
                            }
                            ExtOp::DynGet { o, .. } => {
                                few[0] = r!(o);
                                &few[..1]
                            }
                            _ => unreachable!(),
                        };
                        if let (ExtOp::DynCall { d, how, name, .. }, false) = (op, has_native) {
                            let name = (name != u32::MAX).then(|| &prog.strings[name as usize]);
                            let types = (first_class, closure_range);
                            // SAFETY: as above.
                            let call = unsafe {
                                native::dynamic::direct_call(heap, prog, types, name, argv)
                            };
                            if let Some(call) = call {
                                // (`DynResult` is next after it.)
                                set!(how, call.how as Raw);
                                enter!(d, call.func, callee, new_base, {
                                    regs[new_base..][..call.n]
                                        .copy_from_slice(&call.args[..call.n]);
                                });
                                continue;
                            }
                        }
                        let r = in_native!(match op {
                            ExtOp::DynGet { name, ic, .. } => {
                                let name = &prog.strings[name as usize];
                                native::dynamic::dyn_get_ic(ctx, argv[0], name, ic)
                            }
                            ExtOp::DynCall { name, .. } => {
                                let name = (name != u32::MAX).then(|| &prog.strings[name as usize]);
                                native::dynamic::dyn_call(ctx, name, argv)
                            }
                            _ => unreachable!(),
                        });
                        set!(d, r);
                        if matches!(op, ExtOp::DynCall { .. }) {
                            // (The `DynResult`.)
                            pc += 1;
                        } else {
                            safepoint!();
                        }
                    }
                    ExtOp::DynResult { d, how } => {
                        match r!(how) as u8 {
                            native::dynamic::Direct::VOID => set!(d, 0),
                            native::dynamic::Direct::REF => {}
                            tag => set!(d, heap.alloc_prim(tag, r!(d))),
                        }
                        // (Converting the arguments may have allocated too.)
                        safepoint!();
                    }
                    ExtOp::InstOf { d, o, class } => {
                        set_bool!(d, instance_of(prog, r!(o), first_class, n_classes, class));
                    }
                    ExtOp::CallHost { d, host, args } => {
                        let sig = &prog.hosts[host as usize];
                        let mut argv: [Raw; 8] = [0; 8];
                        let n = sig.params.len();
                        let mut big = Vec::new();
                        let argv: &[Raw] = if n <= argv.len() {
                            for (i, slot) in argv.iter_mut().enumerate().take(n) {
                                *slot = r!(func.arg_pool[args as usize + i]);
                            }
                            &argv[..n]
                        } else {
                            big.extend((0..n).map(|i| r!(func.arg_pool[args as usize + i])));
                            &big
                        };
                        let mut env = Env::new(vm, &mut *heap, &mut *data, &mut *limits, seg!());
                        let result = host_call(ctx, &mut env, globals, host, argv);
                        match result {
                            Ok(v) => {
                                if d != NO_REG {
                                    set!(d, v);
                                }
                            }
                            Err(e) => fail!(e),
                        }
                        safepoint!();
                    }
                },

                Op::Jmp { t } => {
                    let back = (t as usize) < pc;
                    if back {
                        tick!();
                    }
                    pc = t as usize;
                    if back {
                        round!();
                    }
                }
                Op::JmpIf { c, t } => {
                    if r!(c) & 1 != 0 {
                        let back = (t as usize) < pc;
                        if back {
                            tick!();
                        }
                        pc = t as usize;
                        if back {
                            round!();
                        }
                    }
                }
                Op::JmpIfNot { c, t } => {
                    if r!(c) & 1 == 0 {
                        let back = (t as usize) < pc;
                        if back {
                            tick!();
                        }
                        pc = t as usize;
                        if back {
                            round!();
                        }
                    }
                }
                Op::JmpClass { s, args } => {
                    // (Always forward.)
                    let table = &func.arg_pool[args as usize..];
                    pc = class_target(table, class_number(r!(s), first_class)) as usize;
                }
                Op::JmpNull { test, s, t } => {
                    let v = r!(s);
                    let jumps = match test {
                        0 => v == crate::runtime::UNDEFINED,
                        1 => v == crate::runtime::NULL,
                        2 => is_nullish(v),
                        3 => v != crate::runtime::UNDEFINED,
                        4 => v != crate::runtime::NULL,
                        _ => !is_nullish(v),
                    };
                    if jumps {
                        let back = (t as usize) < pc;
                        if back {
                            tick!();
                        }
                        pc = t as usize;
                        if back {
                            round!();
                        }
                    }
                }
                Op::JmpLtI32 { a, b, rel } => {
                    if i32_!(a) < i32_!(b) {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpLeI32 { a, b, rel } => {
                    if i32_!(a) <= i32_!(b) {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpGeI32 { a, b, rel } => {
                    if i32_!(a) >= i32_!(b) {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpGtI32 { a, b, rel } => {
                    if i32_!(a) > i32_!(b) {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpEqI32 { a, b, rel } => {
                    if i32_!(a) == i32_!(b) {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpNeI32 { a, b, rel } => {
                    if i32_!(a) != i32_!(b) {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpEqStr { a, b, rel } => {
                    if unsafe { str_eq(r!(a), r!(b)) } {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpNeStr { a, b, rel } => {
                    if !unsafe { str_eq(r!(a), r!(b)) } {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpLtF64 { a, b, rel } => {
                    if f64_!(a) < f64_!(b) {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpNotLtF64 { a, b, rel } => {
                    let cond = f64_!(a) < f64_!(b);
                    if !cond {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpLeF64 { a, b, rel } => {
                    if f64_!(a) <= f64_!(b) {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpNotLeF64 { a, b, rel } => {
                    let cond = f64_!(a) <= f64_!(b);
                    if !cond {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpLtI32Imm { a, imm, rel } => {
                    if i32_!(a) < imm as i32 {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpLeI32Imm { a, imm, rel } => {
                    if i32_!(a) <= imm as i32 {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpGeI32Imm { a, imm, rel } => {
                    if i32_!(a) >= imm as i32 {
                        jmp_rel!(rel);
                    }
                }
                Op::JmpGtI32Imm { a, imm, rel } => {
                    if i32_!(a) > imm as i32 {
                        jmp_rel!(rel);
                    }
                }
                Op::IncLtJmpI32 { i, lim, rel } => {
                    let next = i32_!(i).wrapping_add(1);
                    set_i32!(i, next);
                    if next < i32_!(lim) {
                        jmp_rel!(rel);
                    }
                }
                Op::IncLeJmpI32 { i, lim, rel } => {
                    let next = i32_!(i).wrapping_add(1);
                    set_i32!(i, next);
                    if next <= i32_!(lim) {
                        jmp_rel!(rel);
                    }
                }
                Op::IncLtJmpI32Imm { i, imm, rel } => {
                    let next = i32_!(i).wrapping_add(1);
                    set_i32!(i, next);
                    if next < imm as i32 {
                        jmp_rel!(rel);
                    }
                }
                Op::IncLeJmpI32Imm { i, imm, rel } => {
                    let next = i32_!(i).wrapping_add(1);
                    set_i32!(i, next);
                    if next <= imm as i32 {
                        jmp_rel!(rel);
                    }
                }
                Op::Ret { s } => {
                    let v = r!(s);
                    match frames.pop() {
                        None => return Ok(Some(v)),
                        Some(f) => {
                            cur = f.func;
                            func = unsafe { prog.funcs.get_unchecked(cur as usize) };
                            pc = f.pc;
                            base = f.base;
                            if f.ret_dst != NO_REG {
                                set!(f.ret_dst, v);
                            }
                        }
                    }
                }
                Op::RetVoid => match frames.pop() {
                    None => return Ok(None),
                    Some(f) => {
                        cur = f.func;
                        func = unsafe { prog.funcs.get_unchecked(cur as usize) };
                        pc = f.pc;
                        base = f.base;
                    }
                },
                Op::Throw { s } => throw_value!(r!(s)),
                Op::Unreachable => fail!(RuntimeError::new(
                    ErrorKind::InternalError,
                    "reached unreachable code"
                )),
            }
        }
    }
}

/// Zeroes the reference registers of a new frame (except parameters) so
/// that the collector never sees stale values left by earlier frames.
#[inline]
pub(crate) fn clear_ptr_regs(func: &crate::bytecode::Function, regs: &mut [Raw], base: usize) {
    for &r in &func.ptr_regs {
        if r as u32 >= func.n_params {
            regs[base + r as usize] = 0;
        }
    }
}

/// Writes the constants of a [`crate::bytecode::Image`] to an object.
///
/// # Safety
///
/// `obj` must be a new object with the image's bytes, which `image` must point
/// to.
#[inline]
pub(crate) unsafe fn init_from_image(obj: *mut u8, image: *const u64) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let (mut whole, mut part) = (*image, *image.add(1));
        let mut next = image.add(2);
        let words = obj.add(8) as *mut u64;
        while whole != 0 {
            *words.add(whole.trailing_zeros() as usize) = *next;
            next = next.add(1);
            whole &= whole - 1;
        }
        while part != 0 {
            let word = words.add(part.trailing_zeros() as usize);
            *word = *word & *next | *next.add(1);
            next = next.add(2);
            part &= part - 1;
        }
    }
}
