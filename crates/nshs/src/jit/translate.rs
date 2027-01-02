//! MIR to Cranelift IR.
//!
//! Reference variables (strings, arrays, objects, unions) live in Cranelift
//! variables like all others. Those that are live across some call during
//! which the collector may run (by the MIR's liveness) also have a place in
//! the frame's root slot, written on every assignment; each such call gets
//! a stack map listing the places of the references live across it, and
//! the collector finds them by walking the native frames. The collector
//! does not move objects, so the copies in machine registers stay valid
//! and nothing is reloaded after a call.

pub(crate) mod analysis;
pub(crate) mod arith;
pub(crate) mod ctx;
pub(crate) mod stubs;

use analysis::{is_bytes_op, is_leaf, may_collect_inst, new_object_skip_zero, rooted_vars};
use arith::{binary, compare, convert, math};
use cranelift_codegen::{
    ir,
    ir::{
        condcodes::{FloatCC, IntCC},
        types, BlockArg, InstBuilder, StackSlotData, StackSlotKind, Value,
    },
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::JITModule;
use cranelift_module::Module;
use ctx::{field_elem, from_raw, mem, place_at, zero, Ctx, ARRAY_CAP, AUX, BODY};

use crate::{
    diagnostics::map::{HashMap, HashSet},
    jit::{clif_ty, sig_code, Callable, Helpers},
    mir,
    mir::{class_tests::Chains, Const, ElemKind, Inst, MTy, Terminator, TypeTest, UnOp},
    runtime::{
        native::{ctx_offset, pending, type_test as tt, Helper},
        NULL, UNDEFINED,
    },
};

const NO_ARGS: &[BlockArg] = &[];

/// GC type ids: `n` of them, `first` after what the context holds at offset
/// `base` (after 0 for `None`).
struct TypeIds {
    base: Option<i32>,
    first: u32,
    n: u32,
}

/// Translates a function body.
pub(crate) fn function(
    module: &mut JITModule,
    func: &mut ir::Function,
    fctx: &mut FunctionBuilderContext,
    // The function's index (recorded in stack traces).
    index: u32,
    f: &mir::Function,
    ids: &Callable,
    helpers: &Helpers,
) {
    let mut b = FunctionBuilder::new(func, fctx);
    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let params: Vec<Value> = b.block_params(entry).to_vec();
    let ctx = params[0];
    let vars: Vec<Variable> = f.vars.iter().map(|t| b.declare_var(clif_ty(*t))).collect();
    // (A variable read before it is written is 0: Cranelift's builder makes
    // it so where that can happen.)
    for (v, param) in vars.iter().zip(&params[1..]) {
        b.def_var(*v, *param);
    }
    let leaf = !helpers.limits && is_leaf(f);
    // References live across a call during which the collector may run get
    // a place in the root slot (leaf/no-GC functions have no such calls).
    let live = (!leaf && f.vars.iter().any(|t| t.is_ref())).then(|| crate::mir::live::liveness(f));
    let rooted = live.as_ref().map(|l| rooted_vars(f, l, ids));
    let mut n_refs = 0u32;
    let offsets: Vec<Option<u32>> = f
        .vars
        .iter()
        .enumerate()
        .map(|(i, t)| {
            (t.is_ref() && rooted.as_ref().is_some_and(|r| r[i])).then(|| {
                n_refs += 1;
                (n_refs - 1) * 8
            })
        })
        .collect();
    let roots = (n_refs > 0).then(|| {
        let slot = b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            n_refs * 8,
            3,
        ));
        // Initial values: the parameters, 0 for the other variables.
        for (i, off) in offsets.iter().enumerate() {
            if let Some(off) = off {
                let x = if i < f.params.len() {
                    params[i + 1]
                } else {
                    b.ins().iconst(types::I64, 0)
                };
                b.ins().stack_store(types::I64, x, slot, *off as i32);
            }
        }
        (slot, offsets)
    });
    let live = live.filter(|_| roots.is_some());
    let blocks: Vec<ir::Block> = f.blocks.iter().map(|_| b.create_block()).collect();
    let bail = b.create_block();
    b.append_block_param(bail, types::I32);
    b.set_cold_block(bail);
    // (Places are kept as their distance from the first one, and 1 less than
    // that stands for none.)
    b.func.params.ensure_base_srcloc(ir::SourceLoc::new(0));
    let func_loc = f.source.bits();
    if func_loc != 0 {
        b.set_srcloc(ir::SourceLoc::new(func_loc));
    }
    let mut c = Ctx {
        b,
        m: module,
        h: helpers,
        ids,
        f,
        vars,
        blocks,
        err: bail,
        landings: HashMap::default(),
        ctx,
        roots,
        live_across: None,
        known_const: HashMap::default(),
        literals: None,
        fresh_objs: HashSet::default(),
        cur_loc: func_loc,
        plain: mir::plain_bools(f),
    };

    // Stack overflow checks (a leaf's frame and the helpers it may call to
    // report errors fit in the red zone below the limit).
    if !leaf {
        let sp = c.b.ins().get_stack_pointer(types::I64);
        let limit =
            c.b.ins()
                .load(types::I64, mem(), ctx, ctx_offset::STACK_LIMIT);
        let low = c.b.ins().icmp(IntCC::UnsignedLessThan, sp, limit);
        c.fail_if(low, pending::STACK_OVERFLOW);
    }
    c.tick();
    c.b.ins().jump(c.blocks[0], NO_ARGS);

    let chains = Chains::of(f, live.as_ref());
    for (bi, block) in f.blocks.iter().enumerate() {
        if chains.skips(bi) {
            continue;
        }
        let chain = chains.at(bi);
        c.b.switch_to_block(c.blocks[bi]);
        c.known_const.clear();
        c.fresh_objs.clear();
        c.err = match block.handler {
            Some((h, v)) => *c.landings.entry((h.0, v.0)).or_insert_with(|| {
                let lb = c.b.create_block();
                c.b.append_block_param(lb, types::I32);
                lb
            }),
            None => bail,
        };
        let after = live.as_ref().map(|l| {
            crate::mir::live::live_after(block, l.live_out.of(bi), l.handler_live[bi].as_ref())
        });
        // (A chain of class tests starts with the last one.)
        let insts = block.insts.len() - usize::from(chain.is_some());
        for (i, inst) in block.insts[..insts].iter().enumerate() {
            let loc = block.loc_at(i).bits();
            c.cur_loc = if loc != 0 { loc } else { func_loc };
            if c.cur_loc != 0 {
                c.b.set_srcloc(ir::SourceLoc::new(c.cur_loc));
            }
            c.live_across = after.as_ref().map(|after| {
                let mut s = after.of(i).to_set();
                // (The handler may read what it had before: an instruction
                // that fails does not write it.)
                let caught = live.as_ref().and_then(|l| l.handler_live[bi].as_ref());
                if let Some(d) = inst.def() {
                    if !caught.is_some_and(|c| c.contains(d)) {
                        s.remove(d);
                    }
                }
                s
            });
            translate_inst(&mut c, block, i, inst);
        }
        let term_loc = block.term_loc.bits();
        c.cur_loc = if term_loc != 0 { term_loc } else { func_loc };
        if c.cur_loc != 0 {
            c.b.set_srcloc(ir::SourceLoc::new(c.cur_loc));
        }
        c.live_across = live.as_ref().map(|l| l.live_out.of(bi).to_set());
        if let Some(chain) = chain {
            c.class_jump(chain);
            continue;
        }
        match &block.term {
            Terminator::Jump(t) => {
                if (t.0 as usize) <= bi {
                    c.tick();
                }
                c.b.ins().jump(c.blocks[t.0 as usize], NO_ARGS);
            }
            Terminator::Branch { cond, then, else_ } => {
                if (then.0 as usize) <= bi || (else_.0 as usize) <= bi {
                    c.tick();
                }
                let v = c.truth(*cond);
                c.b.ins().brif(
                    v,
                    c.blocks[then.0 as usize],
                    NO_ARGS,
                    c.blocks[else_.0 as usize],
                    NO_ARGS,
                );
            }
            Terminator::Return(Some(v)) => {
                let x = c.get(*v);
                c.b.ins().return_(&[x]);
            }
            Terminator::Return(None) => {
                c.b.ins().return_(&[]);
            }
            Terminator::Unreachable => c.fail(pending::UNREACHABLE),
            Terminator::Throw(v) => {
                let x = c.get(*v);
                c.rt(Helper::Throw, &[ctx, x]);
                let loc = c.i32c(c.cur_loc as i64);
                c.b.ins().jump(c.err, &[ir::BlockArg::Value(loc)]);
            }
        }
    }

    // Exception handlers receive the error object.
    let mut landings: Vec<_> = c.landings.iter().map(|(k, b)| (*k, *b)).collect();
    landings.sort();
    c.err = bail;
    for ((handler, var), block) in landings {
        c.b.switch_to_block(block);
        let loc = c.b.block_params(block)[0];
        // Interrupts are not caught.
        let p = c.b.ins().load(types::I32, mem(), ctx, ctx_offset::PENDING);
        let stop =
            c.b.ins()
                .icmp_imm_s(IntCC::Equal, p, pending::INTERRUPTED as i64);
        let catch = c.b.create_block();
        c.b.ins()
            .brif(stop, bail, &[ir::BlockArg::Value(loc)], catch, NO_ARGS);
        c.b.switch_to_block(catch);
        c.live_across = live.as_ref().map(|l| {
            let mut s = l.live_in.of(handler as usize).to_set();
            s.remove(mir::Var(var));
            s
        });
        let obj = c.rt1(Helper::Catch, &[ctx, loc]);
        c.set(mir::Var(var), obj);
        c.b.ins().jump(c.blocks[handler as usize], NO_ARGS);
    }

    // Leaving because of an error: record this frame `(func, loc)` for the
    // stack trace.
    c.b.switch_to_block(bail);
    let bail_loc = c.b.block_params(bail)[0];
    let len =
        c.b.ins()
            .load(types::I32, mem(), ctx, ctx_offset::TRACE_LEN);
    let cap =
        c.b.ins()
            .load(types::I32, mem(), ctx, ctx_offset::TRACE_CAP);
    let room = c.b.ins().icmp(IntCC::UnsignedLessThan, len, cap);
    let push = c.b.create_block();
    let done = c.b.create_block();
    c.b.ins().brif(room, push, NO_ARGS, done, NO_ARGS);
    c.b.switch_to_block(push);
    let buf = c.b.ins().load(types::I64, mem(), ctx, ctx_offset::TRACE);
    let wide = c.b.ins().uextend(types::I64, len);
    let off = c.b.ins().imul_imm_u(wide, 8);
    let addr = c.b.ins().iadd(buf, off);
    let loc64 = c.b.ins().uextend(types::I64, bail_loc);
    let shifted = c.b.ins().ishl_imm_u(loc64, 32);
    let entry = c.b.ins().bor_imm_u(shifted, index as i64);
    c.b.ins().store(mem(), entry, addr, 0);
    let next = c.b.ins().iadd_imm_u(len, 1);
    c.b.ins().store(mem(), next, ctx, ctx_offset::TRACE_LEN);
    c.b.ins().jump(done, NO_ARGS);
    c.b.switch_to_block(done);
    match f.ret {
        Some(t) => {
            let z = zero(&mut c.b, clif_ty(t));
            c.b.ins().return_(&[z]);
        }
        None => {
            c.b.ins().return_(&[]);
        }
    }
    c.b.seal_all_blocks();
    let config = c.m.target_config();
    c.b.finalize(config);
}

fn constant(c: &mut Ctx<'_, '_>, value: Const) -> Value {
    match value {
        Const::Bool(v) => c.b.ins().iconst(types::I8, v as i64),
        Const::I32(v) => c.i32c(v as i64),
        Const::I64(v) => c.b.ins().iconst(types::I64, v),
        Const::F32(v) => c.b.ins().f32const(v),
        Const::F64(v) => c.b.ins().f64const(v),
        Const::Null => c.b.ins().iconst(types::I64, NULL as i64),
        Const::Undefined => c.b.ins().iconst(types::I64, UNDEFINED as i64),
        Const::Str(s) => {
            let table =
                c.b.ins()
                    .load(types::I64, mem(), c.ctx, ctx_offset::STRINGS);
            c.b.ins().load(types::I64, mem(), table, (s.0 * 8) as i32)
        }
    }
}

/// `crate::runtime::strfns::mix` of `x`.
fn mixed(c: &mut Ctx<'_, '_>, mut x: Value) -> Value {
    for (shift, factor) in [(30, 0xbf58_476d_1ce4_e5b9u64), (27, 0x94d0_49bb_1331_11eb)] {
        let high = c.b.ins().ushr_imm_u(x, shift);
        x = c.b.ins().bxor(x, high);
        x = c.b.ins().imul_imm_u(x, factor as i64);
    }
    let high = c.b.ins().ushr_imm_u(x, 31);
    x = c.b.ins().bxor(x, high);
    let h = c.b.ins().ireduce(types::I32, x);
    c.b.ins().band_imm_u(h, 0x7fff_ffff)
}

fn translate_inst(c: &mut Ctx<'_, '_>, block: &mir::Block, inst_idx: usize, inst: &Inst) {
    let ctx = c.ctx;
    match inst {
        Inst::Const { dst, value } => {
            let x = constant(c, *value);
            c.set(*dst, x);
            c.known_const.insert(*dst, *value);
        }
        Inst::Copy { dst, src } => {
            let x = c.get(*src);
            c.set(*dst, x);
            if let Some(&v) = c.known_const.get(src) {
                c.known_const.insert(*dst, v);
            } else {
                c.known_const.remove(dst);
            }
        }
        Inst::Intrinsic {
            dst: Some(d),
            op: mir::Intrinsic::ParseInt,
            args,
        } => {
            let s = c.get(args[0]);
            let r = c.get(args[1]);
            let v = c.rt1(Helper::ParseInt, &[s, r]);
            c.set(*d, v);
        }
        Inst::Intrinsic {
            dst: Some(d),
            op: mir::Intrinsic::RegexExecParts,
            args,
        } => {
            let handle = c.get(args[0]);
            let text = c.get(args[1]);
            let start = c.get(args[2]);
            let sticky = c.get(args[3]);
            let sticky = c.b.ins().uextend(types::I32, sticky);
            let out_span = c.get(args[4]);
            let r = c.rt1(
                Helper::RegexExecParts,
                &[ctx, handle, text, start, sticky, out_span],
            );
            c.check_pending();
            c.set(*d, r);
        }
        Inst::Intrinsic {
            dst: Some(d),
            op: mir::Intrinsic::HashStr,
            args,
        } => {
            let s = c.get(args[0]);
            let h = c.rt1(Helper::HashStr, &[s]);
            c.set(*d, h);
        }
        Inst::Intrinsic {
            dst: Some(d),
            op: mir::Intrinsic::HashRef,
            args,
        } => {
            let x = c.get_raw(args[0]);
            let h = mixed(c, x);
            c.set(*d, h);
        }
        Inst::Intrinsic {
            dst: Some(d),
            op: mir::Intrinsic::HashNum,
            args,
        } => {
            // (0 for -0, and one NaN for all.)
            let x = c.get(args[0]);
            let zero = c.b.ins().f64const(0.0);
            let x = c.b.ins().fadd(x, zero);
            let nan = c.b.ins().fcmp(FloatCC::Unordered, x, x);
            let bits = c.b.ins().bitcast(types::I64, ir::MemFlagsData::new(), x);
            let one = c.b.ins().iconst(types::I64, f64::NAN.to_bits() as i64);
            let bits = c.b.ins().select(nan, one, bits);
            let h = mixed(c, bits);
            c.set(*d, h);
        }
        Inst::Intrinsic {
            dst: Some(d),
            op: mir::Intrinsic::ArrayExtra,
            args,
        } => {
            let a = c.get(args[0]);
            let v = c.b.ins().load(types::I64, mem(), a, 24);
            c.set(*d, v);
        }
        Inst::Intrinsic {
            dst,
            op: mir::Intrinsic::ArraySetExtra,
            args,
        } => {
            let a = c.get(args[0]);
            let v = c.get_raw(args[1]);
            if !c.is_nullish_const(args[1]) {
                c.barrier(a, v);
            }
            c.b.ins().store(mem(), v, a, 24);
            if let Some(d) = dst {
                c.set(*d, a);
            }
        }
        Inst::Intrinsic {
            dst,
            op: mir::Intrinsic::BytesElemIndex,
            args,
        } => {
            // An integer in `0..len`, or the runtime reports the error.
            let x = c.get(args[0]);
            let len = c.get(args[1]);
            let (i, exact) = c.exact_i32(x);
            let inside = c.b.ins().icmp(IntCC::UnsignedLessThan, i, len);
            let ok = match exact {
                Some(e) => c.b.ins().band(e, inside),
                None => inside,
            };
            let err = c.b.create_block();
            let next = c.b.create_block();
            c.b.ins().brif(ok, next, NO_ARGS, err, NO_ARGS);
            c.b.set_cold_block(err);
            c.b.switch_to_block(err);
            let addr = c.raw_array(args);
            let k = c.i32c(mir::Intrinsic::BytesElemIndex as i64);
            let n = c.i32c(args.len() as i64);
            c.rt1(Helper::Intrinsic, &[ctx, k, addr, n]);
            let loc = c.i32c(c.cur_loc as i64);
            c.b.ins().jump(c.err, &[ir::BlockArg::Value(loc)]);
            c.b.switch_to_block(next);
            if let Some(d) = dst {
                c.set(*d, i);
            }
        }
        Inst::Intrinsic {
            op: mir::Intrinsic::BytesGrow,
            args,
            ..
        } => {
            let (bytes, count) = (c.get(args[0]), c.get(args[1]));
            c.rt(Helper::BytesGrow, &[ctx, bytes, count]);
            c.check_pending();
        }
        Inst::Intrinsic {
            op: op @ (mir::Intrinsic::BytesCopy | mir::Intrinsic::BytesRepeat),
            args,
            ..
        } => {
            let v: Vec<_> = args.iter().map(|&a| c.get(a)).collect();
            let done = match op {
                mir::Intrinsic::BytesCopy => {
                    c.rt1(Helper::BytesCopy, &[v[0], v[2], v[1], v[3], v[4]])
                }
                _ => c.rt1(Helper::BytesRepeat, &v),
            };
            // (The runtime reports the error.)
            let err = c.b.create_block();
            let next = c.b.create_block();
            c.b.ins().brif(done, next, NO_ARGS, err, NO_ARGS);
            c.b.set_cold_block(err);
            c.b.switch_to_block(err);
            let addr = c.raw_array(args);
            let k = c.i32c(*op as i64);
            let n = c.i32c(args.len() as i64);
            c.rt1(Helper::Intrinsic, &[ctx, k, addr, n]);
            let loc = c.i32c(c.cur_loc as i64);
            c.b.ins().jump(c.err, &[ir::BlockArg::Value(loc)]);
            c.b.switch_to_block(next);
        }
        Inst::Intrinsic {
            dst: Some(d),
            op: mir::Intrinsic::BytesElemSlot,
            args,
        } => {
            // An integer in `0..len`, or -1.
            let x = c.get(args[0]);
            let len = c.get(args[1]);
            let (i, exact) = c.exact_i32(x);
            let inside = c.b.ins().icmp(IntCC::UnsignedLessThan, i, len);
            let ok = match exact {
                Some(e) => c.b.ins().band(e, inside),
                None => inside,
            };
            let none = c.i32c(-1);
            let v = c.b.ins().select(ok, i, none);
            c.set(*d, v);
        }
        Inst::Intrinsic {
            op: mir::Intrinsic::OwnWritten,
            args,
            ..
        } => {
            let object = c.get(args[0]);
            let name = c.get(args[1]);
            // (Without a list of its own, it has all properties.)
            let list = c.b.ins().load(types::I32, mem(), object, AUX);
            let listed = c.b.create_block();
            let join = c.b.create_block();
            c.b.ins().brif(list, listed, NO_ARGS, join, NO_ARGS);
            c.b.switch_to_block(listed);
            c.rt(Helper::OwnWritten, &[ctx, object, name]);
            c.b.ins().jump(join, NO_ARGS);
            c.b.switch_to_block(join);
        }
        Inst::Intrinsic {
            dst: Some(d),
            op: mir::Intrinsic::AnyOwnAre,
            args,
        } => {
            let value = c.get_raw(args[0]);
            let names = c.get(args[1]);
            let are = c.rt1(Helper::OwnAre, &[ctx, value, names]);
            let are = c.nonzero(are);
            c.set(*d, are);
        }
        Inst::Intrinsic {
            dst: Some(d),
            op: mir::Intrinsic::Interpreted,
            ..
        } => {
            // (In the rest of a function, entered at a loop.)
            let no = c.b.ins().iconst(types::I8, 0);
            c.set(*d, no);
        }
        Inst::Intrinsic { dst, op, args } if is_bytes_op(*op) => {
            c.bytes_op(ctx, *op, args, *dst);
        }
        Inst::Intrinsic { dst, op, args } => {
            let addr = c.raw_array(args);
            let k = c.i32c(*op as i64);
            let n = c.i32c(args.len() as i64);
            let r = c.rt1(Helper::Intrinsic, &[ctx, k, addr, n]);
            c.check_pending();
            if let Some(d) = dst {
                c.set_raw(*d, r);
            }
        }
        Inst::Math { dst, op, a, b } => {
            let x = c.get(*a);
            let y = c.get(*b);
            let r = math(c, *op, x, y);
            c.set(*dst, r);
        }
        Inst::Unary { dst, op, ty, src } => {
            let r = match (op, ty) {
                (UnOp::Not, _) => {
                    let x = c.truth(*src);
                    c.b.ins().bxor_imm_u(x, 1)
                }
                (UnOp::Neg, MTy::F64 | MTy::F32) => {
                    let x = c.get(*src);
                    c.b.ins().fneg(x)
                }
                (UnOp::Neg, _) => {
                    let x = c.get(*src);
                    c.b.ins().ineg(x)
                }
                (UnOp::BitNot, _) => {
                    let x = c.get(*src);
                    c.b.ins().bnot(x)
                }
            };
            c.set(*dst, r);
        }
        Inst::Binary {
            dst,
            op,
            ty,
            lhs,
            rhs,
        } => {
            let a = c.get(*lhs);
            let b = c.get(*rhs);
            let r = binary(c, *op, *ty, *lhs, *rhs, a, b);
            c.set(*dst, r);
        }
        Inst::Compare {
            dst,
            op,
            ty,
            lhs,
            rhs,
        } => {
            let a = c.get(*lhs);
            let b = c.get(*rhs);
            let r = compare(c, *op, *ty, (*lhs, a), (*rhs, b));
            c.set(*dst, r);
        }
        Inst::Convert { dst, op, src } => {
            let t = c.ty(*src);
            let x = c.get(*src);
            let r = convert(c, *op, t, x);
            c.set(*dst, r);
        }
        Inst::Concat { dst, parts } => {
            let addr = c.raw_array(parts);
            let n = c.i32c(parts.len() as i64);
            let kinds = mir::concat_kinds(parts.iter().map(|p| c.ty(*p)));
            let kinds = c.b.ins().iconst(types::I64, kinds as i64);
            let s = c.rt1(Helper::Concat, &[ctx, addr, n, kinds]);
            c.check_pending();
            c.set(*dst, s);
        }
        Inst::GlobalGet { dst, global } => {
            let base = c.b.ins().load(types::I64, mem(), ctx, ctx_offset::GLOBALS);
            let raw =
                c.b.ins()
                    .load(types::I64, mem(), base, (*global * 8) as i32);
            c.set_raw(*dst, raw);
        }
        Inst::GlobalSet { global, src } => {
            let raw = c.get_raw(*src);
            let base = c.b.ins().load(types::I64, mem(), ctx, ctx_offset::GLOBALS);
            c.b.ins().store(mem(), raw, base, (*global * 8) as i32);
        }
        // A function not compiled yet: through the entry table once it is
        // (directly in its own calling convention), the runtime until then.
        Inst::Call { dst, func, args } if c.ids.get(func.0).is_none() => {
            let k = c.i32c(func.0 as i64);
            c.call_dispatch(k, Helper::Call, &[k], args, *dst, true);
        }
        Inst::Call { dst, func, args } => {
            let native = c.ids.get(func.0).expect("callable");
            let fref = c.m.declare_func_in_func(native.id, c.b.func);
            let mut vals = vec![ctx];
            for a in args {
                vals.push(c.get(*a));
            }
            let call = c.b.ins().call(fref, &vals);
            if !native.no_gc {
                let spilled = c.spill_roots();
                c.stack_map(call, &spilled);
            }
            let result = c.b.inst_results(call).first().copied();
            if !native.no_fail {
                c.check_pending();
            }
            if let (Some(d), Some(r)) = (dst, result) {
                c.set(*d, r);
            }
        }
        Inst::CallHost { dst, host, args } => {
            let addr = c.raw_array(args);
            let h = c.i32c(*host as i64);
            let n = c.i32c(args.len() as i64);
            let r = c.rt1(Helper::CallHost, &[ctx, h, addr, n]);
            c.check_pending();
            if let Some(d) = dst {
                c.set_raw(*d, r);
            }
        }
        Inst::StrLen { dst, string } => {
            let s = c.get(*string);
            let len = c.b.ins().load(types::I32, mem(), s, AUX);
            c.set(*dst, len);
        }
        Inst::StrIndex { dst, string, index } => {
            // Inline for a one-byte string: the shared string of the unit.
            let s = c.get(*string);
            let x = c.get(*index);
            let slow = c.b.create_block();
            let join = c.b.create_block();
            c.b.append_block_param(join, types::I64);
            let (i, xf) = c.int_index(x, c.ty(*index) == MTy::F64);
            let unit = c.one_byte_unit(s, i, slow);
            let table =
                c.b.ins()
                    .load(types::I64, mem(), ctx, ctx_offset::UNIT_STRINGS);
            let wide = c.b.ins().uextend(types::I64, unit);
            let off = c.b.ins().ishl_imm_u(wide, 3);
            let at = c.b.ins().iadd(table, off);
            let r = c.b.ins().load(types::I64, mem(), at, 0);
            c.b.ins().jump(join, &[BlockArg::Value(r)]);

            c.b.set_cold_block(slow);
            c.b.switch_to_block(slow);
            let r = c.rt1(Helper::StrIndex, &[ctx, s, xf]);
            c.check_pending();
            c.b.ins().jump(join, &[BlockArg::Value(r)]);
            c.b.switch_to_block(join);
            let r = c.b.block_params(join)[0];
            c.set(*dst, r);
        }
        Inst::StrCodeUnit { dst, string, index } => {
            // Inline for a one-byte string and an integer index in bounds.
            let s = c.get(*string);
            let x = c.get(*index);
            let slow = c.b.create_block();
            let join = c.b.create_block();
            c.b.append_block_param(join, types::F64);
            let (i, _) = c.int_index(x, true);
            let unit = c.one_byte_unit(s, i, slow);
            let r = c.b.ins().fcvt_from_uint(types::F64, unit);
            c.b.ins().jump(join, &[BlockArg::Value(r)]);

            c.b.set_cold_block(slow);
            c.b.switch_to_block(slow);
            let r = c.rt1(Helper::StrCodeUnit, &[ctx, s, x]);
            c.b.ins().jump(join, &[BlockArg::Value(r)]);
            c.b.switch_to_block(join);
            let r = c.b.block_params(join)[0];
            c.set(*dst, r);
        }
        Inst::StrCodePointStr { dst, string, index } => {
            let s = c.get(*string);
            let i = c.get(*index);
            let r = c.rt1(Helper::StrCodePointStr, &[ctx, s, i]);
            c.check_pending();
            c.set(*dst, r);
        }
        Inst::StrCharLen { dst, string, index } => {
            let s = c.get(*string);
            let i = c.get(*index);
            let r = c.rt1(Helper::StrCharLen, &[ctx, s, i]);
            c.check_pending();
            c.set(*dst, r);
        }
        Inst::ToIndex { dst, src } => {
            // An `i32` integer converts there and back unchanged (NaN and
            // values out of range do not).
            let x = c.get(*src);
            // (Not an `i32` integer: -1, out of bounds.)
            let (r, exact) = c.exact_i32(x);
            let r = match exact {
                Some(e) => {
                    let none = c.i32c(-1);
                    c.b.ins().select(e, r, none)
                }
                None => r,
            };
            c.set(*dst, r);
        }
        Inst::ArrayNew {
            dst,
            elem,
            items,
            ty,
        } => {
            let addr = c.raw_array(items);
            let size = c.i32c(elem.size() as i64);
            let is_ref = c.i32c(elem.is_ref() as i64);
            let prim = c.i32c(elem.prim_tag() as i64);
            let n = c.i32c(items.len() as i64);
            let ty = c.i32c(*ty as i64);
            let a = c.rt1(Helper::ArrayNew, &[ctx, size, is_ref, prim, addr, n, ty]);
            c.set(*dst, a);
        }
        Inst::ArrayTag { array, ty } => {
            let a = c.get(*array);
            let ty = c.i32c(*ty as i64);
            c.rt(Helper::ArrayTag, &[ctx, a, ty]);
        }
        Inst::ArrayStoreCheck {
            dst,
            array,
            index,
            value,
            ty,
        } => {
            let a = c.get(*array);
            let i = c.get(*index);
            let v = c.get(*value);
            // Fast path: a plain array or one of exactly this element type
            // accepts any value of it; otherwise the helper checks the value.
            let tid = c.b.ins().load(types::I32, mem(), a, 0);
            let base =
                c.b.ins()
                    .load(types::I32, mem(), ctx, ctx_offset::ARRAY_TYPES);
            let own = c.b.ins().iadd_imm_u(base, *ty as i64);
            let is_own = c.b.ins().icmp(IntCC::Equal, tid, own);
            let is_plain =
                c.b.ins()
                    .icmp_imm_u(IntCC::Equal, tid, crate::runtime::ARRAY_TY as i64);
            let fast = c.b.ins().bor(is_own, is_plain);
            let slow = c.b.create_block();
            let done = c.b.create_block();
            let stored = c.b.append_block_param(done, clif_ty(c.ty(*dst)));
            c.b.set_cold_block(slow);
            c.b.ins()
                .brif(fast, done, &[BlockArg::Value(v)], slow, NO_ARGS);
            c.b.switch_to_block(slow);
            let ty = c.i32c(*ty as i64);
            let r = c.rt1(Helper::ArrayStoreCheck, &[ctx, a, i, v, ty]);
            c.check_pending();
            c.b.ins().jump(done, &[BlockArg::Value(r)]);
            c.b.switch_to_block(done);
            c.set(*dst, stored);
        }
        Inst::ArrayLen { dst, array } => {
            let a = c.get(*array);
            let len = c.b.ins().load(types::I32, mem(), a, AUX);
            c.set(*dst, len);
        }
        Inst::ArrayGet {
            dst,
            array,
            index,
            elem,
            checked,
        } => {
            let a = c.get(*array);
            let i = c.get(*index);
            let missing = match elem {
                ElemKind::Ref | ElemKind::NullableRef => Some(crate::runtime::UNDEFINED),
                ElemKind::F64 => Some(crate::runtime::UNDEFINED_F64),
                ElemKind::Bool => Some(crate::runtime::UNDEFINED_BOOL),
                _ => None,
            };
            match (*checked, missing) {
                (false, _) => {
                    let (_, addr) = c.elem_addr(a, i, *elem);
                    let v = c.load_elem(*elem, addr, BODY);
                    c.set(*dst, v);
                }
                (true, None) => {
                    let oob = c.out_of_bounds(a, i);
                    let wide = c.b.ins().sextend(types::I64, i);
                    c.fail_call(oob, Helper::ArrayIndexFail, &[ctx, a, wide]);
                    let (_, addr) = c.elem_addr(a, i, *elem);
                    let v = c.load_elem(*elem, addr, BODY);
                    c.set(*dst, v);
                }
                // Out of bounds: `undefined` in the element's representation.
                (true, Some(bits)) => {
                    let oob = c.out_of_bounds(a, i);
                    let load = c.b.create_block();
                    let absent = c.b.create_block();
                    let join = c.b.create_block();
                    c.b.ins().brif(oob, absent, NO_ARGS, load, NO_ARGS);
                    c.b.switch_to_block(load);
                    let (_, addr) = c.elem_addr(a, i, *elem);
                    let v = c.load_elem(*elem, addr, BODY);
                    let ty = c.b.func.dfg.value_type(v);
                    c.b.append_block_param(join, ty);
                    c.b.ins().jump(join, &[ir::BlockArg::Value(v)]);
                    c.b.set_cold_block(absent);
                    c.b.switch_to_block(absent);
                    let m = if ty == types::F64 {
                        c.b.ins().f64const(f64::from_bits(bits))
                    } else {
                        c.b.ins().iconst(ty, bits as i64)
                    };
                    c.b.ins().jump(join, &[ir::BlockArg::Value(m)]);
                    c.b.switch_to_block(join);
                    let v = c.b.block_params(join)[0];
                    c.set(*dst, v);
                }
            }
        }
        Inst::ArraySet {
            array,
            index,
            value,
            elem,
            checked,
            ..
        } => {
            let a = c.get(*array);
            let i = c.get(*index);
            let v = c.get(*value);
            let need_barrier = elem.is_ref() && !c.is_nullish_const(*value);
            if !*checked {
                let (buf, addr) = c.elem_addr(a, i, *elem);
                if need_barrier {
                    c.barrier(buf, v);
                }
                c.store_elem(*elem, v, addr, BODY);
            } else {
                let oob = c.out_of_bounds(a, i);
                let fast = c.b.create_block();
                let slow = c.b.create_block();
                let join = c.b.create_block();
                c.b.ins().brif(oob, slow, NO_ARGS, fast, NO_ARGS);
                c.b.switch_to_block(fast);
                let (buf, addr) = c.elem_addr(a, i, *elem);
                if need_barrier {
                    c.barrier(buf, v);
                }
                c.store_elem(*elem, v, addr, BODY);
                c.b.ins().jump(join, NO_ARGS);
                c.b.set_cold_block(slow);
                c.b.switch_to_block(slow);
                let raw = c.get_raw(*value);
                let wide = c.b.ins().sextend(types::I64, i);
                c.rt(Helper::ArraySetSlow, &[ctx, a, wide, raw]);
                c.check_pending();
                c.b.ins().jump(join, NO_ARGS);
                c.b.switch_to_block(join);
            }
        }
        Inst::ArrayPush {
            dst,
            array,
            value,
            elem,
            ..
        } => {
            // With spare capacity, store the element and bump the length;
            // otherwise the runtime grows the buffer.
            let a = c.get(*array);
            let v = c.get(*value);
            let need_barrier = elem.is_ref() && !c.is_nullish_const(*value);
            let len = c.b.ins().load(types::I32, mem(), a, AUX);
            let cap = c.b.ins().load(types::I32, mem(), a, ARRAY_CAP);
            let room = c.b.ins().icmp(IntCC::UnsignedLessThan, len, cap);
            let fast = c.b.create_block();
            let slow = c.b.create_block();
            let join = c.b.create_block();
            let new_len = c.b.append_block_param(join, types::I32);
            c.b.ins().brif(room, fast, NO_ARGS, slow, NO_ARGS);
            c.b.switch_to_block(fast);
            let (buf, addr) = c.elem_addr(a, len, *elem);
            if need_barrier {
                c.barrier(buf, v);
            }
            c.store_elem(*elem, v, addr, BODY);
            let next = c.b.ins().iadd_imm_u(len, 1);
            c.b.ins().store(mem(), next, a, AUX);
            c.b.ins().jump(join, &[BlockArg::Value(next)]);
            c.b.set_cold_block(slow);
            c.b.switch_to_block(slow);
            let raw = c.get_raw(*value);
            let r = c.rt1(Helper::ArrayPush, &[ctx, a, raw]);
            // (A locked array, see `Heap::set_array_types`.)
            c.check_pending();
            c.b.ins().jump(join, &[BlockArg::Value(r)]);
            c.b.switch_to_block(join);
            if let Some(d) = dst {
                c.set(*d, new_len);
            }
        }
        Inst::ArrayPop { dst, array, elem } => {
            let a = c.get(*array);
            let t = c.ty(*dst);
            let len = c.b.ins().load(types::I32, mem(), a, AUX);
            let fast = c.b.create_block();
            let slow = c.b.create_block();
            let join = c.b.create_block();
            let result = c.b.append_block_param(join, clif_ty(t));
            c.b.ins().brif(len, fast, NO_ARGS, slow, NO_ARGS);
            c.b.switch_to_block(fast);
            let last = c.b.ins().iadd_imm_s(len, -1);
            let (_, addr) = c.elem_addr(a, last, *elem);
            let v = c.load_elem(*elem, addr, BODY);
            // (Unused slots stay zero: the collector never sees stale
            // references.)
            let size = types::Type::int(elem.size() as u16 * 8).expect("an integer type");
            let zero = c.b.ins().iconst(size, 0);
            c.b.ins().store(mem(), zero, addr, BODY);
            c.b.ins().store(mem(), last, a, AUX);
            c.b.ins().jump(join, &[BlockArg::Value(v)]);
            // (An empty array: `undefined`.)
            c.b.set_cold_block(slow);
            c.b.switch_to_block(slow);
            let raw = c.rt1(Helper::ArrayPop, &[ctx, a]);
            c.check_pending();
            let v = from_raw(&mut c.b, t, raw);
            c.b.ins().jump(join, &[BlockArg::Value(v)]);
            c.b.switch_to_block(join);
            c.set(*dst, result);
        }
        Inst::NewObject { dst, class, own } => {
            let skip_zero = new_object_skip_zero(c, block, inst_idx, *dst, *class);
            let o = c.new_object(*class, skip_zero);
            if *own != 0 {
                let own = c.i32c(*own as i64);
                c.b.ins().store(mem(), own, o, AUX);
            }
            c.set(*dst, o);
        }
        Inst::FieldGet {
            dst,
            object,
            offset,
            elem,
            ..
        } => {
            let o = c.get(*object);
            let v = c.load_elem(*elem, o, *offset as i32);
            c.set(*dst, v);
        }
        Inst::FieldSet {
            object,
            offset,
            value,
            elem,
            ..
        } => {
            let o = c.get(*object);
            let v = c.get(*value);
            if elem.is_ref() && !c.is_nullish_const(*value) && !c.fresh_objs.contains(object) {
                c.barrier(o, v);
            }
            c.store_elem(*elem, v, o, *offset as i32);
        }
        Inst::FieldsInit { object, fields } => {
            let o = c.get(*object);
            for (offset, elem, value) in fields {
                let v = constant(c, *value);
                c.store_elem(*elem, v, o, *offset as i32);
            }
        }
        Inst::FieldsCopy {
            object,
            src,
            ranges,
        } => {
            let (o, s) = (c.get(*object), c.get(*src));
            for &(start, end) in ranges {
                let mut at = start;
                while at < end {
                    let fits = [types::I8X16, types::I64, types::I32, types::I16, types::I8];
                    let ty = (fits.into_iter())
                        .find(|t| at + t.bytes() <= end && at % t.bytes().min(8) == 0)
                        .expect("a byte fits");
                    let v = c.b.ins().load(ty, mem(), s, at as i32);
                    c.b.ins().store(mem(), v, o, at as i32);
                    at += ty.bytes();
                }
            }
        }
        Inst::InstanceOf { dst, object, class }
            if c.tid_test(TypeTest::Class(*class)).is_some() =>
        {
            let o = c.get(*object);
            let ids = c
                .tid_test(TypeTest::Class(*class))
                .expect("a test of the type id");
            let r = c.has_type(o, &ids);
            c.set(*dst, r);
        }
        Inst::InstanceOf { dst, object, class } => {
            let o = c.get(*object);
            let k = c.i32c(*class as i64);
            let r = c.rt1(Helper::InstanceOf, &[ctx, o, k]);
            let r = c.nonzero(r);
            c.set(*dst, r);
        }
        Inst::IfaceGet {
            dst,
            object,
            iface,
            member,
            ..
        } => {
            let o = c.get(*object);
            let t = c.ty(*dst);
            let slow = c.b.create_block();
            let join = c.b.create_block();
            c.b.append_block_param(join, clif_ty(t));
            let at = c.iface_field(o, (*iface, *member), t, slow);
            let v = c.load_elem(field_elem(t), at, 0);
            c.b.ins().jump(join, &[BlockArg::Value(v)]);
            c.b.switch_to_block(slow);
            let i = c.i32c(*iface as i64);
            let mbr = c.i32c(*member as i64);
            let raw = c.rt1(Helper::IfaceGet, &[ctx, o, i, mbr]);
            c.check_pending();
            let v = from_raw(&mut c.b, t, raw);
            c.b.ins().jump(join, &[BlockArg::Value(v)]);
            c.b.switch_to_block(join);
            let v = c.b.block_params(join)[0];
            c.set(*dst, v);
        }
        Inst::IfaceSet {
            object,
            iface,
            member,
            value,
            ..
        } => {
            let o = c.get(*object);
            let t = c.ty(*value);
            let slow = c.b.create_block();
            let join = c.b.create_block();
            let at = c.iface_field(o, (*iface, *member), t, slow);
            let v = c.get(*value);
            let elem = field_elem(t);
            if elem.is_ref() && !c.is_nullish_const(*value) {
                c.barrier(o, v);
            }
            c.store_elem(elem, v, at, 0);
            c.b.ins().jump(join, NO_ARGS);
            c.b.switch_to_block(slow);
            let i = c.i32c(*iface as i64);
            let mbr = c.i32c(*member as i64);
            let raw = c.get_raw(*value);
            c.rt(Helper::IfaceSet, &[ctx, o, i, mbr, raw]);
            c.check_pending();
            c.b.ins().jump(join, NO_ARGS);
            c.b.switch_to_block(join);
        }
        Inst::BoxNew { dst, is_ref } => {
            let b = c.box_new(*is_ref);
            c.set(*dst, b);
        }
        Inst::BoxGet { dst, boxed } => {
            let b = c.get(*boxed);
            let raw = c.b.ins().load(types::I64, mem(), b, BODY);
            c.set_raw(*dst, raw);
        }
        Inst::UnboxPrim { dst, src } => {
            // `undefined` / `null` become those values in the primitive's
            // representation (0 for the integer kinds).
            let k = c.ty(*dst).prim().expect("a primitive");
            let u = crate::runtime::missing_value(k.tag(), false).unwrap_or(0);
            let n = crate::runtime::missing_value(k.tag(), true).unwrap_or(0);
            let b = c.get(*src);
            let nullish = c.is_nullish(b);
            let present = c.b.create_block();
            let missing = c.b.create_block();
            let join = c.b.create_block();
            c.b.append_block_param(join, types::I64);
            c.b.ins().brif(nullish, missing, NO_ARGS, present, NO_ARGS);
            c.b.set_cold_block(missing);
            c.b.switch_to_block(missing);
            let is_null = c.b.ins().icmp_imm_s(IntCC::Equal, b, NULL as i64);
            let uv = c.b.ins().iconst(types::I64, u as i64);
            let nv = c.b.ins().iconst(types::I64, n as i64);
            let m = c.b.ins().select(is_null, nv, uv);
            c.b.ins().jump(join, &[BlockArg::Value(m)]);
            c.b.switch_to_block(present);
            let raw = c.b.ins().load(types::I64, mem(), b, BODY);
            c.b.ins().jump(join, &[BlockArg::Value(raw)]);
            c.b.switch_to_block(join);
            let raw = c.b.block_params(join)[0];
            c.set_raw(*dst, raw);
        }
        Inst::BoxSet { boxed, value } => {
            let b = c.get(*boxed);
            let raw = c.get_raw(*value);
            if matches!(c.ty(*value), mir::MTy::Ref | mir::MTy::Str) && !c.is_nullish_const(*value)
            {
                c.barrier(b, raw);
            }
            c.b.ins().store(mem(), raw, b, BODY);
        }
        Inst::BoxPrim { dst, kind, src } => {
            let raw = c.get_raw(*src);
            let b = match c.prim_missing(*kind, raw) {
                // `undefined` / `null` box to themselves.
                Some((is_u, is_n)) => {
                    let miss = c.b.ins().bor(is_u, is_n);
                    let missing = c.b.create_block();
                    let present = c.b.create_block();
                    let join = c.b.create_block();
                    c.b.append_block_param(join, types::I64);
                    c.b.ins().brif(miss, missing, NO_ARGS, present, NO_ARGS);
                    c.b.set_cold_block(missing);
                    c.b.switch_to_block(missing);
                    let uv = c.b.ins().iconst(types::I64, UNDEFINED as i64);
                    let nv = c.b.ins().iconst(types::I64, NULL as i64);
                    let m = c.b.ins().select(is_n, nv, uv);
                    c.b.ins().jump(join, &[BlockArg::Value(m)]);
                    c.b.switch_to_block(present);
                    let b = c.box_prim(*kind, raw);
                    c.b.ins().jump(join, &[BlockArg::Value(b)]);
                    c.b.switch_to_block(join);
                    c.b.block_params(join)[0]
                }
                None => c.box_prim(*kind, raw),
            };
            c.set(*dst, b);
        }
        Inst::TypeTest { dst, src, test } if c.ty(*src).prim().is_some() => {
            let k = c.ty(*src).prim().expect("a primitive");
            let raw = c.get_raw(*src);
            let r = match (c.prim_missing(k, raw), *test) {
                (Some((is_u, _)), TypeTest::Undefined) => is_u,
                (Some((_, is_n)), TypeTest::Null) => is_n,
                (Some((is_u, is_n)), TypeTest::Nullish) => c.b.ins().bor(is_u, is_n),
                (Some((is_u, is_n)), t) if t.on_prim(k) => {
                    let miss = c.b.ins().bor(is_u, is_n);
                    c.b.ins().bxor_imm_u(miss, 1)
                }
                (_, test) => c.b.ins().iconst(types::I8, test.on_prim(k) as i64),
            };
            c.set(*dst, r);
        }
        Inst::TypeOf { dst, src } if c.ty(*src).prim().is_some() => {
            let k = c.ty(*src).prim().expect("a primitive");
            let raw = c.get_raw(*src);
            let kc = c.i32c(k.tag() as i64);
            let s = c.rt1(Helper::TypeOfPrim, &[ctx, kc, raw]);
            c.set(*dst, s);
        }
        Inst::TypeTest {
            dst,
            src,
            test: test @ (TypeTest::Null | TypeTest::Undefined | TypeTest::Nullish),
        } => {
            let v = c.get(*src);
            let r = match test {
                TypeTest::Null => c.b.ins().icmp_imm_s(IntCC::Equal, v, NULL as i64),
                TypeTest::Undefined => c.b.ins().icmp_imm_s(IntCC::Equal, v, UNDEFINED as i64),
                _ => c.is_nullish(v),
            };
            c.set(*dst, r);
        }
        Inst::TypeTest {
            dst,
            src,
            test: TypeTest::RefElems,
        } => {
            let array = c.get(*src);
            let at = crate::runtime::array_layout::PRIM;
            let prim = c.b.ins().load(types::I8, mem(), array, at);
            let refs = i64::from(crate::runtime::PRIM_REF as i8);
            let r = c.b.ins().icmp_imm_s(IntCC::Equal, prim, refs);
            c.set(*dst, r);
        }
        Inst::TypeTest { dst, src, test } if c.tid_test(*test).is_some() => {
            let v = c.get(*src);
            let ids = c.tid_test(*test).expect("a test of the type id");
            let r = c.has_type(v, &ids);
            c.set(*dst, r);
        }
        Inst::TypeTest { dst, src, test } => {
            let v = c.get(*src);
            let (code, arg) = match *test {
                TypeTest::Null | TypeTest::Undefined | TypeTest::Nullish | TypeTest::RefElems => {
                    unreachable!("tested inline")
                }
                TypeTest::Prim(k) => (tt::PRIM, k.tag() as i64),
                TypeTest::Number => (tt::NUMBER, 0),
                TypeTest::Str => (tt::STR, 0),
                TypeTest::Array => (tt::ARRAY, 0),
                TypeTest::RefArray => (tt::REF_ARRAY, 0),
                TypeTest::PrimArray(k) => (tt::PRIM_ARRAY, k.tag() as i64),
                TypeTest::Dict => (tt::DICT, 0),
                TypeTest::DictOf { ty, prim } => (tt::DICT_OF, (i64::from(ty) << 8) | prim as i64),
                TypeTest::Function => (tt::FUNCTION, 0),
                TypeTest::TypeOf(t) => (tt::TYPE_OF, t as i64),
                TypeTest::FnType(t) => (tt::FN_TYPE, t as i64),
                TypeTest::Class(k) => (tt::CLASS, k as i64),
                TypeTest::Object => (tt::OBJECT, 0),
                TypeTest::Iface(i) => (tt::IFACE, i as i64),
            };
            let code = c.i32c(code as i64);
            let arg = c.i32c(arg);
            let r = c.rt1(Helper::TypeTest, &[ctx, v, code, arg]);
            let r = c.nonzero(r);
            c.set(*dst, r);
        }
        Inst::TypeOf { dst, src } => {
            let v = c.get(*src);
            let s = c.rt1(Helper::TypeOf, &[ctx, v]);
            c.set(*dst, s);
        }
        Inst::ValueEq {
            dst,
            lhs,
            rhs,
            equal,
        } => {
            let a = c.get(*lhs);
            let b = c.get(*rhs);
            let r = c.rt1(Helper::ValueEq, &[ctx, a, b]);
            let cc = if *equal {
                IntCC::NotEqual
            } else {
                IntCC::Equal
            };
            let r = c.b.ins().icmp_imm_s(cc, r, 0);
            c.set(*dst, r);
        }
        Inst::CheckedCast { dst, src, target } => {
            let v = c.get(*src);
            let join = c.b.create_block();
            c.b.append_block_param(join, types::I64);
            let slow = c.b.create_block();
            if let Some(kind) = c.h.prog.casts[*target as usize] {
                // A box of exactly this primitive: take its value.
                let fast = c.b.create_block();
                let boxed = c.b.create_block();
                let present = c.is_object(v);
                c.b.ins().brif(present, boxed, NO_ARGS, slow, NO_ARGS);
                c.b.switch_to_block(boxed);
                let tid = c.b.ins().load(types::I32, mem(), v, 0);
                let base = c.b.ins().load(types::I32, mem(), ctx, ctx_offset::PRIM_BOX);
                let want = c.b.ins().iadd_imm_s(base, kind.tag() as i64);
                let same = c.b.ins().icmp(IntCC::Equal, tid, want);
                c.b.ins().brif(same, fast, NO_ARGS, slow, NO_ARGS);
                c.b.switch_to_block(fast);
                let raw = c.b.ins().load(types::I64, mem(), v, 8);
                c.b.ins().jump(join, &[BlockArg::Value(raw)]);
            } else {
                c.b.ins().jump(slow, NO_ARGS);
            }
            c.b.switch_to_block(slow);
            let k = c.i32c(*target as i64);
            let r = c.rt1(Helper::CheckedCast, &[ctx, v, k]);
            c.b.ins().jump(join, &[BlockArg::Value(r)]);
            c.b.switch_to_block(join);
            let r = c.b.block_params(join)[0];
            c.check_pending();
            c.set_raw(*dst, r);
        }
        Inst::DynGet {
            dst,
            object,
            name,
            ic,
        } => {
            let o = c.get(*object);
            let join = c.b.create_block();
            c.b.append_block_param(join, types::I64);
            let slow = c.b.create_block();
            // A dynamic object of the shape cached at this site.
            let (_, at) = c.dyn_slot_addr(o, *ic, slow);
            let v = c.load_elem(ElemKind::NullableRef, at, 0);
            c.b.ins().jump(join, &[BlockArg::Value(v)]);
            c.b.switch_to_block(slow);
            let n = c.i32c(name.0 as i64);
            let k = c.i32c(*ic as i64);
            let r = c.rt1(Helper::DynGet, &[ctx, o, n, k]);
            c.b.ins().jump(join, &[BlockArg::Value(r)]);
            c.b.switch_to_block(join);
            let r = c.b.block_params(join)[0];
            c.check_pending();
            c.set(*dst, r);
        }
        Inst::DynCall {
            dst,
            callee,
            name,
            args,
        } => {
            let mut all = vec![*callee];
            all.extend_from_slice(args);
            let addr = c.raw_array(&all);
            let k = c.i32c(name.map(|n| n.0 as i64).unwrap_or(u32::MAX as i64));
            let n = c.i32c(all.len() as i64);
            let r = c.rt1(Helper::DynCall, &[ctx, k, addr, n]);
            c.check_pending();
            c.set(*dst, r);
        }
        Inst::DictNew {
            dst,
            elem,
            ty,
            keys,
            values,
        } => {
            let addr = c.raw_array(values);
            let size = c.i32c(elem.size() as i64);
            let is_ref = c.i32c(elem.is_ref() as i64);
            let prim = c.i32c(elem.prim_tag() as i64);
            let ty = c.i32c(*ty as i64);
            let k = c.i32c(*keys as i64);
            let n = c.i32c(values.len() as i64);
            let args = [ctx, size, is_ref, prim, ty, k, addr, n];
            let r = c.rt1(Helper::DictNew, &args);
            c.set(*dst, r);
        }
        Inst::DictGet { dst, dict, key } => {
            let d = c.get(*dict);
            let k = c.get(*key);
            let r = c.rt1(Helper::DictGet, &[ctx, d, k]);
            c.set(*dst, r);
        }
        Inst::DictSet { dict, key, value } => {
            let d = c.get(*dict);
            let k = c.get(*key);
            let v = c.get_raw(*value);
            c.rt(Helper::DictSet, &[ctx, d, k, v]);
        }
        Inst::DictDelete { dst, dict, key } | Inst::DictHas { dst, dict, key } => {
            let h = if matches!(inst, Inst::DictDelete { .. }) {
                Helper::DictDelete
            } else {
                Helper::DictHas
            };
            let d = c.get(*dict);
            let k = c.get(*key);
            let r = c.rt1(h, &[ctx, d, k]);
            let b = c.nonzero(r);
            c.set(*dst, b);
        }
        Inst::DictKeys { dst, dict } => {
            let d = c.get(*dict);
            let r = c.rt1(Helper::DictKeys, &[ctx, d]);
            c.set(*dst, r);
        }
        Inst::DynIndex { dst, object, index } => {
            let o = c.get(*object);
            let i = c.get(*index);
            let r = c.rt1(Helper::DynIndex, &[ctx, o, i]);
            c.check_pending();
            c.set(*dst, r);
        }
        Inst::CheckNonNull { src, op, key } => {
            use crate::runtime::null_use as null_key;
            let v = c.get(*src);
            let is_null = c.is_nullish(v);
            let op = match op {
                mir::NullOp::Use => crate::runtime::null_use::USE,
                mir::NullOp::Read => crate::runtime::null_use::READ,
                mir::NullOp::Write => crate::runtime::null_use::WRITE,
                mir::NullOp::Call => crate::runtime::null_use::CALL,
            };
            let err = c.b.create_block();
            let ok = c.b.create_block();
            c.b.ins().brif(is_null, err, NO_ARGS, ok, NO_ARGS);
            c.b.set_cold_block(err);
            c.b.switch_to_block(err);
            let (k, name, index) = match *key {
                mir::NullKey::None => (null_key::KEY_NONE, 0, None),
                mir::NullKey::Name(s) => (null_key::KEY_NAME, s.0, None),
                mir::NullKey::Index(i) => (null_key::KEY_INDEX_F64, 0, Some(i)),
            };
            let index = match index {
                Some(i) if c.f.vars[i.0 as usize] == MTy::F64 => c.get(i),
                Some(i) => {
                    let x = c.get(i);
                    c.b.ins().fcvt_from_sint(types::F64, x)
                }
                None => c.b.ins().f64const(0.0),
            };
            let what = c.i32c((op | (k << 2)) as i64);
            let name = c.i32c(name as i64);
            c.rt(Helper::NullFail, &[ctx, v, what, name, index]);
            let loc = c.i32c(c.cur_loc as i64);
            c.b.ins().jump(c.err, &[ir::BlockArg::Value(loc)]);
            c.b.switch_to_block(ok);
        }
        Inst::CallVirtual { dst, slot, args } => {
            // vtables[class * vt_stride + slot]
            let obj = c.get_raw(args[0]);
            let (class, ok) = c.class_of(obj);
            let row = if c.h.prog.vt_stride == 1 {
                class
            } else {
                c.b.ins().imul_imm_u(class, c.h.prog.vt_stride as i64)
            };
            let i = c.b.ins().iadd_imm_s(row, *slot as i64);
            let func = c.table_func(ctx_offset::VTABLES, i, ok);
            let k = c.i32c(*slot as i64);
            c.call_dispatch(func, Helper::CallVirtual, &[k], args, *dst, false);
        }
        Inst::CallIface {
            dst,
            iface,
            method,
            args,
        } => {
            let params: Vec<types::Type> = args.iter().map(|a| clif_ty(c.ty(*a))).collect();
            let ret = dst.map(|d| clif_ty(c.ty(d)));
            let code = sig_code(&params, ret);
            let guarded = (code != 0)
                .then(|| c.h.prog.iface_targets(*iface, *method))
                .filter(|targets| {
                    let direct = |f| c.ids.get(f).is_some_and(|n| n.sig == code);
                    !targets.is_empty() && targets.iter().all(|[_, f]| direct(*f))
                });
            if let Some(targets) = guarded {
                // Polymorphic guarded direct dispatch (1..=4 implementing
                // classes): compare class id and invoke directly without
                // itable lookup or indirect call.
                let obj = c.get_raw(args[0]);
                let tid = c.b.ins().load(types::I32, mem(), obj, 0);
                let first =
                    c.b.ins()
                        .load(types::I32, mem(), ctx, ctx_offset::FIRST_CLASS);
                let class = c.b.ins().isub(tid, first);
                let join = c.b.create_block();
                if let Some(r) = ret {
                    c.b.append_block_param(join, r);
                }
                let mut vals = vec![ctx];
                for a in args {
                    vals.push(c.get(*a));
                }
                for &[cls, fid] in targets {
                    let hit = c.b.create_block();
                    let next = c.b.create_block();
                    let matches = c.b.ins().icmp_imm_u(IntCC::Equal, class, cls as i64);
                    c.b.ins().brif(matches, hit, NO_ARGS, next, NO_ARGS);

                    c.b.switch_to_block(hit);
                    let native = c.ids.get(fid).expect("callable");
                    let fref = c.m.declare_func_in_func(native.id, c.b.func);
                    let spilled = c.spill_roots();
                    let call = c.b.ins().call(fref, &vals);
                    c.stack_map(call, &spilled);
                    let result = c.b.inst_results(call).first().copied();
                    if !native.no_fail {
                        c.check_pending();
                    }
                    if let Some(r) = result {
                        c.b.ins().jump(join, &[BlockArg::Value(r)]);
                    } else {
                        c.b.ins().jump(join, NO_ARGS);
                    }

                    c.b.switch_to_block(next);
                }
                // Cold fallback: dynamic or unexpected receiver goes through
                // the runtime helper.
                c.b.set_cold_block(c.b.current_block().expect("fallback block"));
                let iv = c.i32c(*iface as i64);
                let m = c.i32c(*method as i64);
                let addr = c.raw_array(args);
                let n = c.i32c(args.len() as i64);
                let r = c.rt1(Helper::CallIface, &[ctx, iv, m, addr, n]);
                c.check_pending();
                if let Some(d) = dst {
                    let t = c.ty(*d);
                    let typed = from_raw(&mut c.b, t, r);
                    c.b.ins().jump(join, &[BlockArg::Value(typed)]);
                } else {
                    c.b.ins().jump(join, NO_ARGS);
                }

                c.b.switch_to_block(join);
                if let Some(d) = dst {
                    let v = c.b.block_params(join)[0];
                    c.set(*d, v);
                }
            } else {
                // (See `VmCtx::itables`.)
                let obj = c.get_raw(args[0]);
                let (place, ok) = c.itable(obj, *iface);
                let i = place_at(c, place, *method);
                let func = c.table_func(ctx_offset::ITABLES, i, ok);
                let iv = c.i32c(*iface as i64);
                let m = c.i32c(*method as i64);
                c.call_dispatch(func, Helper::CallIface, &[iv, m], args, *dst, false);
            }
        }
        Inst::CallClosure { dst, args } => {
            let closure = c.get_raw(args[0]);
            let func = c.b.ins().load(types::I32, mem(), closure, AUX);
            c.call_dispatch(func, Helper::CallClosure, &[], args, *dst, true);
        }
        Inst::NewClosure {
            dst,
            func,
            captures,
        } => {
            let o = c.new_closure(*func, captures);
            c.set(*dst, o);
        }
        Inst::CaptureGet { dst, env, index } => {
            let e = c.get(*env);
            let raw = c.b.ins().load(types::I64, mem(), e, (8 + 8 * index) as i32);
            c.set_raw(*dst, raw);
        }
        Inst::CaptureSet { env, index, value } => {
            let e = c.get(*env);
            let raw = c.get_raw(*value);
            if matches!(c.ty(*value), mir::MTy::Ref | mir::MTy::Str) && !c.is_nullish_const(*value)
            {
                c.barrier(e, raw);
            }
            c.b.ins().store(mem(), raw, e, (8 + 8 * index) as i32);
        }
    }
    if !matches!(inst, Inst::Const { .. } | Inst::Copy { .. }) {
        if let Some(d) = inst.def() {
            c.known_const.remove(&d);
        }
    }
    match inst {
        Inst::NewObject { dst, .. } => {
            // `NewObject` may run a safepoint on its slow path (invalidating
            // previously fresh objects), after which `*dst` itself is fresh
            // (white or grey, never black).
            c.fresh_objs.clear();
            c.fresh_objs.insert(*dst);
        }
        Inst::Copy { dst, src } => {
            if c.fresh_objs.contains(src) {
                c.fresh_objs.insert(*dst);
            } else {
                c.fresh_objs.remove(dst);
            }
        }
        other => {
            if may_collect_inst(c.f, other, c.ids) {
                c.fresh_objs.clear();
            } else if let Some(d) = other.def() {
                c.fresh_objs.remove(&d);
            }
        }
    }
}
