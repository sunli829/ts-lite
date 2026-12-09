//! MIR to Cranelift IR.

use std::collections::HashMap;

use cranelift_codegen::ir::{
    self,
    condcodes::{FloatCC, IntCC},
    types, BlockArg, InstBuilder, MemFlagsData, Value,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::JITModule;
use cranelift_module::{FuncId, Module};
use tsl_mir::{self as mir, BinOp, CmpOp, Const, ConvOp, Inst, MTy, Terminator, UnOp};
use tsl_runtime::native::{ctx_offset, pending};

use crate::{clif_ty, Helpers};

const NO_ARGS: &[BlockArg] = &[];

fn mem() -> MemFlagsData {
    MemFlagsData::trusted()
}

/// Converts a raw 64-bit value to a typed value.
fn from_raw(b: &mut FunctionBuilder<'_>, t: MTy, raw: Value) -> Value {
    match t {
        MTy::I64 => raw,
        MTy::I32 => b.ins().ireduce(types::I32, raw),
        MTy::Bool => b.ins().ireduce(types::I8, raw),
        MTy::F64 => b.ins().bitcast(types::F64, MemFlagsData::new(), raw),
        MTy::F32 => {
            let bits = b.ins().ireduce(types::I32, raw);
            b.ins().bitcast(types::F32, MemFlagsData::new(), bits)
        }
        MTy::Str | MTy::Ref => unreachable!("references are not compiled"),
    }
}

/// Converts a typed value to its raw 64-bit form (as the interpreter
/// stores it: integers zero-extended, floats as bits).
fn to_raw(b: &mut FunctionBuilder<'_>, t: MTy, v: Value) -> Value {
    match t {
        MTy::I64 => v,
        MTy::I32 | MTy::Bool => b.ins().uextend(types::I64, v),
        MTy::F64 => b.ins().bitcast(types::I64, MemFlagsData::new(), v),
        MTy::F32 => {
            let bits = b.ins().bitcast(types::I32, MemFlagsData::new(), v);
            b.ins().uextend(types::I64, bits)
        }
        MTy::Str | MTy::Ref => unreachable!("references are not compiled"),
    }
}

fn zero(b: &mut FunctionBuilder<'_>, t: types::Type) -> Value {
    match t {
        types::F64 => b.ins().f64const(0.0),
        types::F32 => b.ins().f32const(0.0),
        t => b.ins().iconst(t, 0),
    }
}

struct Ctx<'a, 'b> {
    b: FunctionBuilder<'b>,
    f: &'a mir::Function,
    vars: Vec<Variable>,
    blocks: Vec<ir::Block>,
    /// Returns a dummy value; used after an error was recorded.
    bail: ir::Block,
    ctx: Value,
}

impl Ctx<'_, '_> {
    fn ty(&self, v: mir::Var) -> MTy {
        self.f.vars[v.0 as usize]
    }

    fn get(&mut self, v: mir::Var) -> Value {
        self.b.use_var(self.vars[v.0 as usize])
    }

    fn set(&mut self, v: mir::Var, x: Value) {
        self.b.def_var(self.vars[v.0 as usize], x);
    }

    /// Records a pending error and leaves the function.
    fn fail(&mut self, code: u32) {
        let c = self.b.ins().iconst(types::I32, code as i64);
        self.b.ins().store(mem(), c, self.ctx, ctx_offset::PENDING);
        self.b.ins().jump(self.bail, NO_ARGS);
    }

    /// Branches to a fresh block that records `code` when `cond` is set;
    /// continues in another fresh block otherwise.
    fn fail_if(&mut self, cond: Value, code: u32) {
        let err = self.b.create_block();
        let ok = self.b.create_block();
        self.b.ins().brif(cond, err, NO_ARGS, ok, NO_ARGS);
        self.b.switch_to_block(err);
        self.fail(code);
        self.b.switch_to_block(ok);
    }

    /// Leaves the function if a callee recorded an error.
    fn check_pending(&mut self) {
        let p = self
            .b
            .ins()
            .load(types::I32, mem(), self.ctx, ctx_offset::PENDING);
        let ok = self.b.create_block();
        self.b.ins().brif(p, self.bail, NO_ARGS, ok, NO_ARGS);
        self.b.switch_to_block(ok);
    }

    fn call_helper(&mut self, module: &mut JITModule, id: FuncId, args: &[Value]) -> Value {
        let fref = module.declare_func_in_func(id, self.b.func);
        let call = self.b.ins().call(fref, args);
        self.b.inst_results(call)[0]
    }
}

/// Translates a function body.
pub(crate) fn function(
    module: &mut JITModule,
    func: &mut ir::Function,
    fctx: &mut FunctionBuilderContext,
    index: u32,
    f: &mir::Function,
    ids: &HashMap<u32, FuncId>,
    helpers: &Helpers,
) {
    let mut b = FunctionBuilder::new(func, fctx);
    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let params: Vec<Value> = b.block_params(entry).to_vec();
    let ctx = params[0];
    let vars: Vec<Variable> = f
        .vars
        .iter()
        .map(|t| b.declare_var(clif_ty(*t).expect("supported")))
        .collect();
    for (i, v) in vars.iter().enumerate() {
        let x = if i < f.params.len() {
            params[i + 1]
        } else {
            zero(&mut b, clif_ty(f.vars[i]).unwrap())
        };
        b.def_var(*v, x);
    }
    let blocks: Vec<ir::Block> = f.blocks.iter().map(|_| b.create_block()).collect();
    let bail = b.create_block();
    let mut c = Ctx {
        b,
        f,
        vars,
        blocks,
        bail,
        ctx,
    };

    // Stack overflow check.
    let sp = c.b.ins().get_stack_pointer(types::I64);
    let limit =
        c.b.ins()
            .load(types::I64, mem(), ctx, ctx_offset::STACK_LIMIT);
    let low = c.b.ins().icmp(IntCC::UnsignedLessThan, sp, limit);
    c.fail_if(low, pending::STACK_OVERFLOW);
    c.b.ins().jump(c.blocks[0], NO_ARGS);

    for (bi, block) in f.blocks.iter().enumerate() {
        c.b.switch_to_block(c.blocks[bi]);
        for inst in &block.insts {
            translate_inst(&mut c, module, inst, ids, helpers);
        }
        match &block.term {
            Terminator::Jump(t) => {
                c.b.ins().jump(c.blocks[t.0 as usize], NO_ARGS);
            }
            Terminator::Branch { cond, then, else_ } => {
                let v = c.get(*cond);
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
            Terminator::Throw(_) => unreachable!("not compiled"),
        }
    }

    // Leaving because of an error: record this frame for the stack trace.
    c.b.switch_to_block(bail);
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
    let off = c.b.ins().imul_imm_u(wide, 4);
    let addr = c.b.ins().iadd(buf, off);
    let id = c.b.ins().iconst(types::I32, index as i64);
    c.b.ins().store(mem(), id, addr, 0);
    let next = c.b.ins().iadd_imm_u(len, 1);
    c.b.ins().store(mem(), next, ctx, ctx_offset::TRACE_LEN);
    c.b.ins().jump(done, NO_ARGS);
    c.b.switch_to_block(done);
    match f.ret {
        Some(t) => {
            let z = zero(&mut c.b, clif_ty(t).unwrap());
            c.b.ins().return_(&[z]);
        }
        None => {
            c.b.ins().return_(&[]);
        }
    }
    c.b.seal_all_blocks();
    c.b.finalize(module.target_config());
}

fn translate_inst(
    c: &mut Ctx<'_, '_>,
    module: &mut JITModule,
    inst: &Inst,
    ids: &HashMap<u32, FuncId>,
    helpers: &Helpers,
) {
    match inst {
        Inst::Const { dst, value } => {
            let x = match *value {
                Const::Bool(v) => c.b.ins().iconst(types::I8, v as i64),
                Const::I32(v) => c.b.ins().iconst(types::I32, v as i64),
                Const::I64(v) => c.b.ins().iconst(types::I64, v),
                Const::F32(v) => c.b.ins().f32const(v),
                Const::F64(v) => c.b.ins().f64const(v),
                Const::Str(_) | Const::Null => unreachable!("not compiled"),
            };
            c.set(*dst, x);
        }
        Inst::Copy { dst, src } => {
            let x = c.get(*src);
            c.set(*dst, x);
        }
        Inst::Unary { dst, op, ty, src } => {
            let x = c.get(*src);
            let r = match (op, ty) {
                (UnOp::Neg, MTy::F64 | MTy::F32) => c.b.ins().fneg(x),
                (UnOp::Neg, _) => c.b.ins().ineg(x),
                (UnOp::BitNot, _) => c.b.ins().bnot(x),
                (UnOp::Not, _) => c.b.ins().bxor_imm_u(x, 1),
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
            let r = binary(c, module, helpers, *op, *ty, a, b);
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
            let r = if matches!(ty, MTy::F64 | MTy::F32) {
                let cc = match op {
                    CmpOp::Eq => FloatCC::Equal,
                    CmpOp::Ne => FloatCC::NotEqual,
                    CmpOp::Lt => FloatCC::LessThan,
                    CmpOp::Le => FloatCC::LessThanOrEqual,
                    CmpOp::Gt => FloatCC::GreaterThan,
                    CmpOp::Ge => FloatCC::GreaterThanOrEqual,
                };
                c.b.ins().fcmp(cc, a, b)
            } else {
                let cc = match op {
                    CmpOp::Eq => IntCC::Equal,
                    CmpOp::Ne => IntCC::NotEqual,
                    CmpOp::Lt => IntCC::SignedLessThan,
                    CmpOp::Le => IntCC::SignedLessThanOrEqual,
                    CmpOp::Gt => IntCC::SignedGreaterThan,
                    CmpOp::Ge => IntCC::SignedGreaterThanOrEqual,
                };
                c.b.ins().icmp(cc, a, b)
            };
            c.set(*dst, r);
        }
        Inst::Convert { dst, op, src } => {
            let x = c.get(*src);
            let r = convert(c, module, helpers, *op, x);
            c.set(*dst, r);
        }
        Inst::GlobalGet { dst, global } => {
            let base =
                c.b.ins()
                    .load(types::I64, mem(), c.ctx, ctx_offset::GLOBALS);
            let raw =
                c.b.ins()
                    .load(types::I64, mem(), base, (*global * 8) as i32);
            let t = c.ty(*dst);
            let x = from_raw(&mut c.b, t, raw);
            c.set(*dst, x);
        }
        Inst::GlobalSet { global, src } => {
            let t = c.ty(*src);
            let x = c.get(*src);
            let raw = to_raw(&mut c.b, t, x);
            let base =
                c.b.ins()
                    .load(types::I64, mem(), c.ctx, ctx_offset::GLOBALS);
            c.b.ins().store(mem(), raw, base, (*global * 8) as i32);
        }
        Inst::Call { dst, func, args } => {
            let id = ids[&func.0];
            let fref = module.declare_func_in_func(id, c.b.func);
            let mut vals = vec![c.ctx];
            for a in args {
                vals.push(c.get(*a));
            }
            let call = c.b.ins().call(fref, &vals);
            let result = c.b.inst_results(call).first().copied();
            c.check_pending();
            if let (Some(d), Some(r)) = (dst, result) {
                c.set(*d, r);
            }
        }
        _ => unreachable!("not compiled: {inst:?}"),
    }
}

fn binary(
    c: &mut Ctx<'_, '_>,
    module: &mut JITModule,
    helpers: &Helpers,
    op: BinOp,
    ty: MTy,
    a: Value,
    b: Value,
) -> Value {
    let float = matches!(ty, MTy::F64 | MTy::F32);
    match op {
        BinOp::Add if float => c.b.ins().fadd(a, b),
        BinOp::Sub if float => c.b.ins().fsub(a, b),
        BinOp::Mul if float => c.b.ins().fmul(a, b),
        BinOp::Div if float => c.b.ins().fdiv(a, b),
        BinOp::Rem if ty == MTy::F64 => c.call_helper(module, helpers.fmod, &[a, b]),
        BinOp::Rem if ty == MTy::F32 => c.call_helper(module, helpers.fmodf, &[a, b]),
        BinOp::Pow if ty == MTy::F64 => c.call_helper(module, helpers.pow, &[a, b]),
        BinOp::Pow if ty == MTy::F32 => {
            let a64 = c.b.ins().fpromote(types::F64, a);
            let b64 = c.b.ins().fpromote(types::F64, b);
            let r = c.call_helper(module, helpers.pow, &[a64, b64]);
            c.b.ins().fdemote(types::F32, r)
        }
        BinOp::Add => c.b.ins().iadd(a, b),
        BinOp::Sub => c.b.ins().isub(a, b),
        BinOp::Mul => c.b.ins().imul(a, b),
        BinOp::Div | BinOp::Rem => {
            // Division by zero is an error; MIN / -1 wraps (as in the
            // interpreter) instead of trapping.
            let is_zero = c.b.ins().icmp_imm_s(IntCC::Equal, b, 0);
            let code = if op == BinOp::Div {
                pending::DIV_ZERO
            } else {
                pending::REM_ZERO
            };
            c.fail_if(is_zero, code);
            let int_ty = clif_ty(ty).unwrap();
            let is_m1 = c.b.ins().icmp_imm_s(IntCC::Equal, b, -1);
            let one = c.b.ins().iconst(int_ty, 1);
            let safe = c.b.ins().select(is_m1, one, b);
            if op == BinOp::Div {
                let q = c.b.ins().sdiv(a, safe);
                let neg = c.b.ins().ineg(a);
                c.b.ins().select(is_m1, neg, q)
            } else {
                let r = c.b.ins().srem(a, safe);
                let z = c.b.ins().iconst(int_ty, 0);
                c.b.ins().select(is_m1, z, r)
            }
        }
        BinOp::Shl => c.b.ins().ishl(a, b),
        BinOp::Shr => c.b.ins().sshr(a, b),
        BinOp::UShr => c.b.ins().ushr(a, b),
        BinOp::And => c.b.ins().band(a, b),
        BinOp::Or => c.b.ins().bor(a, b),
        BinOp::Xor => c.b.ins().bxor(a, b),
        BinOp::Pow => unreachable!("`**` on integers"),
    }
}

fn convert(
    c: &mut Ctx<'_, '_>,
    module: &mut JITModule,
    helpers: &Helpers,
    op: ConvOp,
    x: Value,
) -> Value {
    macro_rules! ins {
        ($c:expr) => {
            $c.b.ins()
        };
    }
    match op {
        ConvOp::I32ToI64 => ins!(c).sextend(types::I64, x),
        ConvOp::I32ToF32 => ins!(c).fcvt_from_sint(types::F32, x),
        ConvOp::I32ToF64 => ins!(c).fcvt_from_sint(types::F64, x),
        ConvOp::I64ToI32 => ins!(c).ireduce(types::I32, x),
        ConvOp::I64ToF32 => ins!(c).fcvt_from_sint(types::F32, x),
        ConvOp::I64ToF64 => ins!(c).fcvt_from_sint(types::F64, x),
        ConvOp::F32ToF64 => ins!(c).fpromote(types::F64, x),
        ConvOp::F64ToF32 => ins!(c).fdemote(types::F32, x),
        ConvOp::F64ToI32 => c.call_helper(module, helpers.f64_to_i32, &[x]),
        ConvOp::F64ToI64 => c.call_helper(module, helpers.f64_to_i64, &[x]),
        ConvOp::F32ToI32 => {
            let d = ins!(c).fpromote(types::F64, x);
            c.call_helper(module, helpers.f64_to_i32, &[d])
        }
        ConvOp::F32ToI64 => {
            let d = ins!(c).fpromote(types::F64, x);
            c.call_helper(module, helpers.f64_to_i64, &[d])
        }
        ConvOp::U32ToF64 => ins!(c).fcvt_from_uint(types::F64, x),
        ConvOp::WrapU8 => ins!(c).band_imm_u(x, 0xff),
        ConvOp::BoolToI32 => ins!(c).uextend(types::I32, x),
        ConvOp::I32ToBool | ConvOp::I64ToBool => ins!(c).icmp_imm_s(IntCC::NotEqual, x, 0),
        ConvOp::F64ToBool | ConvOp::F32ToBool => {
            let z = if op == ConvOp::F64ToBool {
                ins!(c).f64const(0.0)
            } else {
                ins!(c).f32const(0.0)
            };
            // Ordered "not equal": false for NaN.
            ins!(c).fcmp(FloatCC::OrderedNotEqual, x, z)
        }
        other => unreachable!("not compiled: {other:?}"),
    }
}

/// `trampoline(ctx, args) -> raw`: loads the raw arguments, calls the
/// function and returns its raw result.
pub(crate) fn trampoline(
    module: &mut JITModule,
    func: &mut ir::Function,
    fctx: &mut FunctionBuilderContext,
    f: &mir::Function,
    target: FuncId,
) {
    let mut b = FunctionBuilder::new(func, fctx);
    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let (ctx, args) = {
        let p = b.block_params(entry);
        (p[0], p[1])
    };
    let mut vals = vec![ctx];
    for (i, p) in f.params.iter().enumerate() {
        let raw = b.ins().load(types::I64, mem(), args, (i * 8) as i32);
        let t = f.vars[p.0 as usize];
        vals.push(from_raw(&mut b, t, raw));
    }
    let fref = module.declare_func_in_func(target, b.func);
    let call = b.ins().call(fref, &vals);
    let result = b.inst_results(call).first().copied();
    let raw = match (f.ret, result) {
        (Some(t), Some(r)) => to_raw(&mut b, t, r),
        _ => b.ins().iconst(types::I64, 0),
    };
    b.ins().return_(&[raw]);
    b.seal_all_blocks();
    b.finalize(module.target_config());
}
