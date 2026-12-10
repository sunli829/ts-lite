//! Constant folding of numeric conversions (M5.6).
//!
//! Conversions such as `u8(0)` or `f64(1)` of constants are evaluated at
//! compile time, so loops do not convert the same constant on every
//! iteration. Works within each block (variables may be assigned more than
//! once).

use std::collections::HashMap;

use crate::{Const, ConvOp, Inst, Program, Var};

/// Replaces conversions and copies of known constants by constants.
pub fn fold_constants(prog: &mut Program) {
    for f in &mut prog.funcs {
        for block in &mut f.blocks {
            let mut known: HashMap<Var, Const> = HashMap::new();
            for inst in &mut block.insts {
                let folded = match inst {
                    Inst::Convert { dst, op, src } => known
                        .get(src)
                        .and_then(|c| convert(*op, *c))
                        .map(|c| (*dst, c)),
                    Inst::Copy { dst, src } => known.get(src).map(|c| (*dst, *c)),
                    _ => None,
                };
                if let Some((dst, value)) = folded {
                    *inst = Inst::Const { dst, value };
                }
                match inst {
                    Inst::Const { dst, value } if !matches!(value, Const::Str(_)) => {
                        known.insert(*dst, *value);
                    }
                    other => {
                        if let Some(d) = other.def() {
                            known.remove(&d);
                        }
                    }
                }
            }
        }
    }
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
