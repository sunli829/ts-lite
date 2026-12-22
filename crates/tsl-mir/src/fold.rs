//! Constant folding of numeric conversions (M5.6).
//!
//! Conversions such as `u8(0)` or `f64(1)` of constants are evaluated at
//! compile time, so loops do not convert the same constant on every
//! iteration, as are negations (`-Infinity`). `min(Infinity, x)` and
//! `max(-Infinity, x)` are `x` (the start of a loop over rest arguments once
//! unrolled and inlined, such as `Math.min(a, b)`). Works within each block
//! (variables may be assigned more than once), seeded with the variables
//! assigned a constant exactly once in a dominating block.
//!
//! Also (design doc 1.3, internal integers): `ToInt32(f64(x))` of an `i32`
//! `x` is `x`, `x | 0` on `i32` is `x`, and `x / 2^k` is `x * 2^-k` (the
//! same result: both are exact scalings).

use std::collections::HashMap;

use crate::{cfg, BinOp, Const, ConvOp, Inst, MTy, MathOp, Program, UnOp, Var};

/// Replaces conversions and copies of known constants by constants.
pub fn fold_constants(prog: &mut Program) {
    for f in &mut prog.funcs {
        // Variables assigned once, to a constant: (value, block, index).
        let defs = cfg::def_counts(f);
        let mut single: HashMap<Var, (Const, usize)> = HashMap::new();
        for (bi, block) in f.blocks.iter().enumerate() {
            for inst in &block.insts {
                if let Inst::Const { dst, value } = *inst {
                    if defs[dst.0 as usize] == 1
                        && !matches!(value, Const::Str(_))
                        && !f.params.contains(&dst)
                    {
                        single.insert(dst, (value, bi));
                    }
                }
            }
            if let Some((_, c)) = block.handler {
                single.remove(&c);
            }
        }
        let dom = if single.is_empty() {
            Vec::new()
        } else {
            let preds = cfg::preds(f, false);
            cfg::dominators(f.blocks.len(), &preds)
        };
        let mut next_var = f.vars.len() as u32;
        for (bi, block) in f.blocks.iter_mut().enumerate() {
            let mut known: HashMap<Var, Const> = single
                .iter()
                .filter(|(_, &(_, db))| db != bi && cfg::dominates(&dom, db, bi))
                .map(|(&v, &(c, _))| (v, c))
                .collect();
            // `dst = f64(src)` of an `i32` `src` still holding that value.
            let mut from_i32: HashMap<Var, Var> = HashMap::new();
            let mut i = 0;
            while i < block.insts.len() {
                if let Inst::Binary {
                    dst,
                    op: BinOp::Div,
                    ty: MTy::F64,
                    lhs,
                    rhs,
                } = block.insts[i]
                {
                    if let Some(&Const::F64(c)) = known.get(&rhs) {
                        if let Some(r) = exact_reciprocal(c) {
                            let k = Var(next_var);
                            next_var += 1;
                            block.insts[i] = Inst::Binary {
                                dst,
                                op: BinOp::Mul,
                                ty: MTy::F64,
                                lhs,
                                rhs: k,
                            };
                            block.insts.insert(
                                i,
                                Inst::Const {
                                    dst: k,
                                    value: Const::F64(r),
                                },
                            );
                            if !block.locs.is_empty() {
                                let loc = block.loc_at(i);
                                block.locs.insert(i, loc);
                            }
                        }
                    }
                }
                let inst = &mut block.insts[i];
                i += 1;
                match *inst {
                    Inst::Convert {
                        dst,
                        op: ConvOp::F64ToI32,
                        src,
                    } => {
                        if let Some(&x) = from_i32.get(&src) {
                            *inst = Inst::Copy { dst, src: x };
                        }
                    }
                    Inst::Binary {
                        dst,
                        op: BinOp::Or,
                        ty: MTy::I32,
                        lhs,
                        rhs,
                    } => {
                        if matches!(known.get(&rhs), Some(Const::I32(0))) {
                            *inst = Inst::Copy { dst, src: lhs };
                        } else if matches!(known.get(&lhs), Some(Const::I32(0))) {
                            *inst = Inst::Copy { dst, src: rhs };
                        }
                    }
                    _ => {}
                }
                let folded = match inst {
                    Inst::Convert { dst, op, src } => known
                        .get(src)
                        .and_then(|c| convert(*op, *c))
                        .map(|c| (*dst, c)),
                    Inst::Copy { dst, src } => known.get(src).map(|c| (*dst, *c)),
                    Inst::Unary {
                        dst,
                        op: UnOp::Neg,
                        ty: MTy::F64,
                        src,
                    } => match known.get(src) {
                        Some(Const::F64(x)) => Some((*dst, Const::F64(-x))),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some((dst, value)) = folded {
                    *inst = Inst::Const { dst, value };
                }
                if let Inst::Math { dst, op, a, b } = *inst {
                    if let Some(src) = math_identity(op, known.get(&a), known.get(&b), a, b) {
                        *inst = match known.get(&src) {
                            Some(&value) => Inst::Const { dst, value },
                            None => Inst::Copy { dst, src },
                        };
                    }
                }
                if let Some(d) = inst.def() {
                    from_i32.remove(&d);
                    from_i32.retain(|_, x| *x != d);
                }
                match &*inst {
                    Inst::Const { dst, value } if !matches!(value, Const::Str(_)) => {
                        known.insert(*dst, *value);
                    }
                    other => {
                        if let Some(d) = other.def() {
                            known.remove(&d);
                        }
                    }
                }
                if let Inst::Convert {
                    dst,
                    op: ConvOp::I32ToF64,
                    src,
                } = *inst
                {
                    if dst != src {
                        from_i32.insert(dst, src);
                    }
                }
            }
        }
        while f.vars.len() < next_var as usize {
            f.vars.push(MTy::F64);
        }
    }
}

/// `1 / c` when `c` is a power of two whose reciprocal is a normal number
/// (so `x / c` and `x * (1 / c)` are the same for every `x`).
fn exact_reciprocal(c: f64) -> Option<f64> {
    if !c.is_normal() || c.abs() == 1.0 {
        return None;
    }
    let bits = c.to_bits();
    if bits & ((1u64 << 52) - 1) != 0 {
        return None;
    }
    let r = 1.0 / c;
    r.is_normal().then_some(r)
}

/// `op` applied to `c`, when it is a numeric conversion whose result is
/// the same as at run time.
fn convert(op: ConvOp, c: Const) -> Option<Const> {
    use Const::*;
    Some(match (op, c) {
        (ConvOp::I32ToI64, I32(x)) => I64(x as i64),
        (ConvOp::I32ToF32, I32(x)) => F32(x as f32),
        (ConvOp::I32ToF64, I32(x)) => F64(x as f64),
        (ConvOp::I64ToI32, I64(x)) => I32(x as i32),
        (ConvOp::I64ToF32, I64(x)) => F32(x as f32),
        (ConvOp::I64ToF64, I64(x)) => F64(x as f64),
        (ConvOp::F32ToF64, F32(x)) => F64(x as f64),
        (ConvOp::F64ToF32, F64(x)) => F32(x as f32),
        // Truncation of values in range (others wrap; left to run time).
        (ConvOp::F64ToI32, F64(x))
            if x.is_finite() && x.trunc() >= i32::MIN as f64 && x.trunc() <= i32::MAX as f64 =>
        {
            I32(x.trunc() as i32)
        }
        (ConvOp::F64ToI64, F64(x)) if x.is_finite() && x.trunc().abs() < 9.0e18 => {
            I64(x.trunc() as i64)
        }
        (ConvOp::U32ToF64, I32(x)) => F64(x as u32 as f64),
        (ConvOp::WrapU8, I32(x)) => I32(x & 0xff),
        (ConvOp::BoolToI32, Bool(b)) => I32(b as i32),
        (ConvOp::I32ToBool, I32(x)) => Bool(x != 0),
        (ConvOp::I64ToBool, I64(x)) => Bool(x != 0),
        (ConvOp::F64ToBool, F64(x)) => Bool(x != 0.0 && !x.is_nan()),
        _ => return None,
    })
}

/// The operand `op(a, b)` always equals, when the other one is the
/// operation's identity (`ka` / `kb`: the known constant values).
fn math_identity(
    op: MathOp,
    ka: Option<&Const>,
    kb: Option<&Const>,
    a: Var,
    b: Var,
) -> Option<Var> {
    let id = match op {
        MathOp::Min => f64::INFINITY,
        MathOp::Max => f64::NEG_INFINITY,
        _ => return None,
    };
    let is_id = |k: Option<&Const>| matches!(k, Some(Const::F64(x)) if *x == id);
    if is_id(ka) {
        Some(b)
    } else if is_id(kb) {
        Some(a)
    } else {
        None
    }
}
