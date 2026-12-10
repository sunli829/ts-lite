//! Inlining of small functions (M5.5).
//!
//! Only functions whose body is straight-line code that can neither fail,
//! call nor allocate are inlined: an error raised in an inlined body would
//! lose its stack frame, and the collector never runs inside one, so stack
//! traces and GC roots are the same as without inlining.

use crate::{
    BinOp, Const, ConvOp, ElemKind, Function, Inst, MTy, Program, Terminator, TypeTest, Var,
};

/// Most instructions of a function body that is inlined.
const MAX_INLINE: usize = 16;

/// An inlinable function body.
struct Body {
    /// Types of the callee's variables.
    vars: Vec<MTy>,
    params: Vec<Var>,
    insts: Vec<Inst>,
    ret: Option<Var>,
}

/// Inlines calls of small functions into their callers, bottom up: a
/// function whose calls were all inlined may become small enough to be
/// inlined itself (a few rounds at most).
pub fn inline_small_functions(prog: &mut Program) {
    for _ in 0..3 {
        if !inline_round(prog) {
            break;
        }
    }
}

/// One round of inlining; returns whether any call was inlined.
fn inline_round(prog: &mut Program) -> bool {
    let bodies: Vec<Option<Body>> = prog.funcs.iter().map(inlinable).collect();
    if bodies.iter().all(Option::is_none) {
        return false;
    }
    let mut changed = false;
    for f in &mut prog.funcs {
        for b in 0..f.blocks.len() {
            let calls_small = f.blocks[b]
                .insts
                .iter()
                .any(|i| matches!(i, Inst::Call { func, .. } if bodies[func.0 as usize].is_some()));
            if !calls_small {
                continue;
            }
            let insts = std::mem::take(&mut f.blocks[b].insts);
            let mut out = Vec::with_capacity(insts.len());
            for inst in insts {
                match inst {
                    Inst::Call { dst, func, args } if bodies[func.0 as usize].is_some() => {
                        let body = bodies[func.0 as usize].as_ref().expect("body");
                        expand(f, &mut out, body, dst, &args);
                        changed = true;
                    }
                    other => out.push(other),
                }
            }
            f.blocks[b].insts = out;
        }
    }
    changed
}

/// Appends a copy of `body` for the call `dst = callee(args)` to `out`,
/// with fresh variables of `f`.
fn expand(f: &mut Function, out: &mut Vec<Inst>, body: &Body, dst: Option<Var>, args: &[Var]) {
    let base = f.vars.len() as u32;
    f.vars.extend_from_slice(&body.vars);
    let map = |v: Var| Var(base + v.0);
    for (p, a) in body.params.iter().zip(args) {
        out.push(Inst::Copy {
            dst: map(*p),
            src: *a,
        });
    }
    for inst in &body.insts {
        out.push(rename(inst, map));
    }
    if let (Some(d), Some(r)) = (dst, body.ret) {
        out.push(Inst::Copy {
            dst: d,
            src: map(r),
        });
    }
}

/// `inst` (one accepted by [`safe`]) with its variables renamed.
fn rename(inst: &Inst, m: impl Fn(Var) -> Var) -> Inst {
    let mut i = inst.clone();
    match &mut i {
        Inst::Const { dst, .. } | Inst::GlobalGet { dst, .. } => *dst = m(*dst),
        Inst::Copy { dst, src }
        | Inst::Unary { dst, src, .. }
        | Inst::Convert { dst, src, .. }
        | Inst::TypeTest { dst, src, .. } => {
            *dst = m(*dst);
            *src = m(*src);
        }
        Inst::Binary { dst, lhs, rhs, .. } | Inst::Compare { dst, lhs, rhs, .. } => {
            *dst = m(*dst);
            *lhs = m(*lhs);
            *rhs = m(*rhs);
        }
        Inst::GlobalSet { src, .. } => *src = m(*src),
        Inst::StrLen { dst, string } => {
            *dst = m(*dst);
            *string = m(*string);
        }
        Inst::ArrayLen { dst, array } => {
            *dst = m(*dst);
            *array = m(*array);
        }
        Inst::FieldGet { dst, object, .. } => {
            *dst = m(*dst);
            *object = m(*object);
        }
        Inst::FieldSet { object, value, .. } => {
            *object = m(*object);
            *value = m(*value);
        }
        other => unreachable!("not inlinable: {other:?}"),
    }
    i
}

/// The body of `f` if calls of it can be inlined.
fn inlinable(f: &Function) -> Option<Body> {
    // Follow jumps from the entry block to a return.
    let mut insts = Vec::new();
    let mut b = 0usize;
    let mut seen = vec![false; f.blocks.len()];
    let ret = loop {
        if seen[b] {
            return None;
        }
        seen[b] = true;
        let block = &f.blocks[b];
        if block.handler.is_some() {
            return None;
        }
        insts.extend(block.insts.iter().cloned());
        if insts.len() > MAX_INLINE {
            return None;
        }
        match &block.term {
            Terminator::Jump(t) => b = t.0 as usize,
            Terminator::Return(v) => break *v,
            _ => return None,
        }
    };
    // Every instruction is safe, and no variable other than a parameter is
    // read before it is written (inlined variables are not reset to zero).
    let mut defined = vec![false; f.vars.len()];
    for p in &f.params {
        defined[p.0 as usize] = true;
    }
    for inst in &insts {
        if !safe(f, inst, &insts) {
            return None;
        }
        let mut ok = true;
        inst.uses(|v| ok &= defined[v.0 as usize]);
        if !ok {
            return None;
        }
        if let Some(d) = inst.def() {
            defined[d.0 as usize] = true;
        }
    }
    if ret.is_some_and(|v| !defined[v.0 as usize]) {
        return None;
    }
    Some(Body {
        vars: f.vars.clone(),
        params: f.params.clone(),
        insts,
        ret,
    })
}

/// Whether `inst` can neither fail, call nor allocate.
fn safe(f: &Function, inst: &Inst, body: &[Inst]) -> bool {
    match inst {
        Inst::Const { .. }
        | Inst::Copy { .. }
        | Inst::Unary { .. }
        | Inst::Compare { .. }
        | Inst::GlobalGet { .. }
        | Inst::GlobalSet { .. }
        | Inst::StrLen { .. }
        | Inst::ArrayLen { .. }
        | Inst::FieldSet { .. }
        | Inst::TypeTest {
            test: TypeTest::Null,
            ..
        } => true,
        // Integer division by zero fails; by a non-zero constant it cannot.
        Inst::Binary { op, ty, rhs, .. } => {
            !matches!(op, BinOp::Div | BinOp::Rem)
                || matches!(ty, MTy::F64 | MTy::F32)
                || nonzero_constant(f, *rhs, body)
        }
        Inst::Convert { dst, op, .. } => {
            !f.vars[dst.0 as usize].is_ref() && *op != ConvOp::StrToF64
        }
        // Reading a reference field fails when it is not initialized yet.
        Inst::FieldGet { elem, .. } => *elem != ElemKind::Ref,
        _ => false,
    }
}

/// Whether `v` is only ever set to non-zero integer constants in `body`.
fn nonzero_constant(f: &Function, v: Var, body: &[Inst]) -> bool {
    if f.params.contains(&v) {
        return false;
    }
    let mut any = false;
    for inst in body {
        if inst.def() == Some(v) {
            match inst {
                Inst::Const {
                    value: Const::I32(c),
                    ..
                } if *c != 0 => any = true,
                Inst::Const {
                    value: Const::I64(c),
                    ..
                } if *c != 0 => any = true,
                _ => return false,
            }
        }
    }
    any
}
