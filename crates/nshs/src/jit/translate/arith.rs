//! Comparisons, arithmetic and conversions.

use cranelift_codegen::ir::{
    condcodes::{FloatCC, IntCC},
    types, BlockArg, InstBuilder, Value,
};

use super::{
    ctx::{mem, to_raw, Ctx, AUX},
    NO_ARGS,
};
use crate::{
    jit::clif_ty,
    mir,
    mir::{BinOp, CmpOp, Const, ConvOp, MTy, PrimKind},
    runtime::native::{pending, Helper},
};

pub(super) fn compare(
    c: &mut Ctx<'_, '_>,
    op: CmpOp,
    ty: MTy,
    lhs: (mir::Var, Value),
    rhs: (mir::Var, Value),
) -> Value {
    let ((x, a), (y, b)) = (lhs, rhs);
    let int_cc = match op {
        CmpOp::Eq => IntCC::Equal,
        CmpOp::Ne => IntCC::NotEqual,
        CmpOp::Lt => IntCC::SignedLessThan,
        CmpOp::Le => IntCC::SignedLessThanOrEqual,
        CmpOp::Gt => IntCC::SignedGreaterThan,
        CmpOp::Ge => IntCC::SignedGreaterThanOrEqual,
    };
    match ty {
        MTy::F64 if matches!(op, CmpOp::Eq | CmpOp::Ne) => {
            let eq = c.f64_equal(a, b);
            if op == CmpOp::Eq {
                eq
            } else {
                c.b.ins().bxor_imm_u(eq, 1)
            }
        }
        MTy::F64 | MTy::F32 => {
            let cc = match op {
                CmpOp::Eq => FloatCC::Equal,
                CmpOp::Ne => FloatCC::NotEqual,
                CmpOp::Lt => FloatCC::LessThan,
                CmpOp::Le => FloatCC::LessThanOrEqual,
                CmpOp::Gt => FloatCC::GreaterThan,
                CmpOp::Ge => FloatCC::GreaterThanOrEqual,
            };
            c.b.ins().fcmp(cc, a, b)
        }
        MTy::Str if matches!(op, CmpOp::Eq | CmpOp::Ne) => {
            // (Which of them may be `null` or `undefined`: no string literal.)
            let missing = (!c.f.is_non_null(x), !c.f.is_non_null(y));
            let eq = match (c.literal_len(x), c.literal_len(y)) {
                (_, Some(len)) => c.is_literal(a, b, len, missing.0),
                (Some(len), _) => c.is_literal(b, a, len, missing.1),
                _ => c.str_equal(a, b, missing),
            };
            if op == CmpOp::Eq {
                eq
            } else {
                c.b.ins().bxor_imm_u(eq, 1)
            }
        }
        MTy::Str => {
            let ord = c.rt1(Helper::StrCmp, &[a, b]);
            c.b.ins().icmp_imm_s(int_cc, ord, 0)
        }
        // References compare by identity.
        _ => c.b.ins().icmp(int_cc, a, b),
    }
}

/// `Math.*` on `x` (and `y`).
pub(super) fn math(c: &mut Ctx<'_, '_>, op: mir::MathOp, x: Value, y: Value) -> Value {
    use mir::MathOp as M;
    match op {
        M::Sqrt => c.b.ins().sqrt(x),
        M::Floor => c.b.ins().floor(x),
        M::Ceil => c.b.ins().ceil(x),
        M::Trunc => c.b.ins().trunc(x),
        // (`+ 0` makes a NaN quiet, so that the payload of `undefined` in a
        // `number` slot does not pass through.)
        M::Abs => {
            let a = c.b.ins().fabs(x);
            let zero = c.b.ins().f64const(0.0);
            c.b.ins().fadd(a, zero)
        }
        // NaN-propagating, -0 below +0: as in JavaScript.
        M::Min => c.b.ins().fmin(x, y),
        M::Max => c.b.ins().fmax(x, y),
        _ => {
            let k = c.i32c(op as i64);
            c.rt1(Helper::Math, &[k, x, y])
        }
    }
}

/// `a op b` on `f64`s.
fn f64_arith(c: &mut Ctx<'_, '_>, op: BinOp, a: Value, b: Value) -> Value {
    let h = c.h;
    match op {
        BinOp::Add => c.b.ins().fadd(a, b),
        BinOp::Sub => c.b.ins().fsub(a, b),
        BinOp::Mul => c.b.ins().fmul(a, b),
        BinOp::Div => c.b.ins().fdiv(a, b),
        BinOp::Rem => c.call_helper(h.fmod, &[a, b]),
        BinOp::Pow => c.call_helper(h.pow, &[a, b]),
        _ => unreachable!("not an f64 operation"),
    }
}

pub(super) fn binary(
    c: &mut Ctx<'_, '_>,
    op: BinOp,
    ty: MTy,
    lhs: mir::Var,
    rhs: mir::Var,
    a: Value,
    b: Value,
) -> Value {
    let float = matches!(ty, MTy::F64 | MTy::F32);
    let h = c.h;
    if ty == MTy::F64 {
        // `2.0 * x` and `x * 2.0` are bit-identical to `x + x` in IEEE-754
        // binary64 and avoid materializing `2.0` inside tight loops.
        let two = |v: mir::Var| matches!(c.known_const.get(&v), Some(Const::F64(v)) if *v == 2.0);
        return match op {
            BinOp::Mul if two(lhs) => c.b.ins().fadd(b, b),
            BinOp::Mul if two(rhs) => c.b.ins().fadd(a, a),
            _ => f64_arith(c, op, a, b),
        };
    }
    match op {
        BinOp::Add if float => c.b.ins().fadd(a, b),
        BinOp::Sub if float => c.b.ins().fsub(a, b),
        BinOp::Mul if float => c.b.ins().fmul(a, b),
        BinOp::Div if float => c.b.ins().fdiv(a, b),
        BinOp::Rem if ty == MTy::F32 => c.call_helper(h.fmodf, &[a, b]),
        BinOp::Pow if ty == MTy::F32 => {
            let a64 = c.b.ins().fpromote(types::F64, a);
            let b64 = c.b.ins().fpromote(types::F64, b);
            let r = c.call_helper(h.pow, &[a64, b64]);
            c.b.ins().fdemote(types::F32, r)
        }
        BinOp::Add => c.b.ins().iadd(a, b),
        BinOp::Sub => c.b.ins().isub(a, b),
        BinOp::Mul => c.b.ins().imul(a, b),
        BinOp::Div | BinOp::Rem => {
            let safe_const = matches!(
                c.known_const.get(&rhs),
                Some(Const::I32(k)) if *k != 0 && *k != -1
            ) || matches!(
                c.known_const.get(&rhs),
                Some(Const::I64(k)) if *k != 0 && *k != -1
            );
            if safe_const {
                return if op == BinOp::Div {
                    c.b.ins().sdiv(a, b)
                } else {
                    c.b.ins().srem(a, b)
                };
            }
            // Division by zero is an error; MIN / -1 wraps (as in the
            // interpreter) instead of trapping.
            let is_zero = c.b.ins().icmp_imm_s(IntCC::Equal, b, 0);
            let code = if op == BinOp::Div {
                pending::DIV_ZERO
            } else {
                pending::REM_ZERO
            };
            c.fail_if(is_zero, code);
            let int_ty = clif_ty(ty);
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

pub(super) fn convert(c: &mut Ctx<'_, '_>, op: ConvOp, src_ty: MTy, x: Value) -> Value {
    let ctx = c.ctx;
    let prim_to_str = |c: &mut Ctx<'_, '_>, kind: i64| {
        let raw = to_raw(&mut c.b, src_ty, x);
        let k = c.i32c(kind);
        c.rt1(Helper::PrimToStr, &[ctx, k, raw])
    };
    match op {
        ConvOp::I32ToI64 => c.b.ins().sextend(types::I64, x),
        ConvOp::I32ToF32 => c.b.ins().fcvt_from_sint(types::F32, x),
        ConvOp::I32ToF64 => c.b.ins().fcvt_from_sint(types::F64, x),
        ConvOp::I64ToI32 => c.b.ins().ireduce(types::I32, x),
        ConvOp::I64ToF32 => c.b.ins().fcvt_from_sint(types::F32, x),
        ConvOp::I64ToF64 => c.b.ins().fcvt_from_sint(types::F64, x),
        ConvOp::F32ToF64 => c.b.ins().fpromote(types::F64, x),
        ConvOp::F64ToF32 => c.b.ins().fdemote(types::F32, x),
        ConvOp::F64ToI32 => float_to_int(c, x, types::I32),
        ConvOp::F64ToI64 => float_to_int(c, x, types::I64),
        ConvOp::F32ToI32 => {
            let d = c.b.ins().fpromote(types::F64, x);
            float_to_int(c, d, types::I32)
        }
        ConvOp::F32ToI64 => {
            let d = c.b.ins().fpromote(types::F64, x);
            float_to_int(c, d, types::I64)
        }
        ConvOp::U32ToF64 => c.b.ins().fcvt_from_uint(types::F64, x),
        ConvOp::WrapU8 => c.b.ins().band_imm_u(x, 0xff),
        ConvOp::BoolToI32 => c.b.ins().uextend(types::I32, x),
        ConvOp::I32ToBool | ConvOp::I64ToBool => c.b.ins().icmp_imm_s(IntCC::NotEqual, x, 0),
        ConvOp::RefToBool => c.is_object(x),
        ConvOp::NullSafeAddr => {
            let object = c.is_object(x);
            let stand_in =
                c.b.ins()
                    .iconst(types::I64, crate::runtime::NULL_SAFE_OBJECT.as_ptr() as i64);
            c.b.ins().select(object, x, stand_in)
        }
        ConvOp::F64ToBool | ConvOp::F32ToBool => {
            let z = if op == ConvOp::F64ToBool {
                c.b.ins().f64const(0.0)
            } else {
                c.b.ins().f32const(0.0)
            };
            // Ordered "not equal": false for NaN.
            c.b.ins().fcmp(FloatCC::OrderedNotEqual, x, z)
        }
        // Not empty; `null` and `undefined` are falsy.
        ConvOp::StrToBool => {
            let present = c.b.create_block();
            let join = c.b.create_block();
            c.b.append_block_param(join, types::I8);
            let no = c.b.ins().iconst(types::I8, 0);
            let nullish = c.is_nullish(x);
            c.b.ins()
                .brif(nullish, join, &[BlockArg::Value(no)], present, NO_ARGS);
            c.b.switch_to_block(present);
            let len = c.b.ins().load(types::I32, mem(), x, AUX);
            let t = c.b.ins().icmp_imm_s(IntCC::NotEqual, len, 0);
            c.b.ins().jump(join, &[BlockArg::Value(t)]);
            c.b.switch_to_block(join);
            c.b.block_params(join)[0]
        }
        ConvOp::UnionToBool => {
            let r = c.rt1(Helper::UnionTruthy, &[ctx, x]);
            c.nonzero(r)
        }
        ConvOp::UnionToStr => c.rt1(Helper::UnionToStr, &[ctx, x]),
        ConvOp::StrToF64 => c.rt1(Helper::StrToF64, &[x]),
        ConvOp::F64ToStr => prim_to_str(c, PrimKind::F64.tag() as i64),
        ConvOp::F32ToStr => prim_to_str(c, PrimKind::F32.tag() as i64),
        ConvOp::I32ToStr => prim_to_str(c, PrimKind::I32.tag() as i64),
        ConvOp::I64ToStr => prim_to_str(c, PrimKind::I64.tag() as i64),
        ConvOp::BoolToStr => prim_to_str(c, PrimKind::Bool.tag() as i64),
    }
}

/// JavaScript's `ToInt32` (or its 64-bit analogue) of an `f64`: truncation
/// toward zero, wrapping modulo 2^32 (2^64), 0 for NaN and infinities.
/// Values below 2^63 in magnitude are converted inline; others by a
/// helper.
fn float_to_int(c: &mut Ctx<'_, '_>, x: Value, ty: types::Type) -> Value {
    let h = c.h;
    if ty == types::I32 {
        // The saturating conversion is `ToInt32` unless it saturated
        // (`i32::MIN` or `i32::MAX`, where `r ^ (r >> 31)` is `i32::MAX`);
        // NaN becomes 0 either way.
        let r = c.b.ins().fcvt_to_sint_sat(types::I32, x);
        let sign = c.b.ins().sshr_imm_u(r, 31);
        let m = c.b.ins().bxor(r, sign);
        let sat = c.b.ins().icmp_imm_s(IntCC::Equal, m, i64::from(i32::MAX));
        let slow = c.b.create_block();
        let join = c.b.create_block();
        let out = c.b.append_block_param(join, ty);
        c.b.ins()
            .brif(sat, slow, NO_ARGS, join, &[BlockArg::Value(r)]);
        c.b.set_cold_block(slow);
        c.b.switch_to_block(slow);
        let v = c.call_helper(h.f64_to_i32, &[x]);
        c.b.ins().jump(join, &[BlockArg::Value(v)]);
        c.b.switch_to_block(join);
        return out;
    }
    let ax = c.b.ins().fabs(x);
    let limit = c.b.ins().f64const(9_223_372_036_854_775_808.0_f64);
    // False for NaN.
    let small = c.b.ins().fcmp(FloatCC::LessThan, ax, limit);
    let fast = c.b.create_block();
    let slow = c.b.create_block();
    let join = c.b.create_block();
    let r = c.b.append_block_param(join, ty);
    c.b.ins().brif(small, fast, NO_ARGS, slow, NO_ARGS);
    c.b.switch_to_block(fast);
    let t = c.b.ins().fcvt_to_sint_sat(types::I64, x);
    let t = if ty == types::I32 {
        c.b.ins().ireduce(types::I32, t)
    } else {
        t
    };
    c.b.ins().jump(join, &[BlockArg::Value(t)]);
    c.b.set_cold_block(slow);
    c.b.switch_to_block(slow);
    let id = if ty == types::I32 {
        h.f64_to_i32
    } else {
        h.f64_to_i64
    };
    let v = c.call_helper(id, &[x]);
    c.b.ins().jump(join, &[BlockArg::Value(v)]);
    c.b.switch_to_block(join);
    r
}
