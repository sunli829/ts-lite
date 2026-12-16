//! Loop-invariant code motion.
//!
//! Moves instructions whose value is the same in every iteration of a
//! loop to the loop's preheader (the one block outside the loop that
//! enters it, ending with a jump to the header), so that it runs once:
//! constants, copies, `+` / `-` / `*`, module variable reads when the loop
//! does not assign the variable, and field reads of an object that is
//! never `null` (see [`Function::non_null`]) when the loop writes no field
//! at that offset. Only instructions that cannot fail are moved (a loop
//! may run no iteration), and only when the loop calls no code (which
//! could assign fields and variables). A moved instruction must be the
//! only definition of its variable.
//!
//! This mostly helps the interpreter: the field reads of a typed array
//! (`__bytes`, `__offset`, `__len`) and the loop bound in a module
//! variable leave the loop, and the bound can then narrow the loop
//! counter to `i32` ([`crate::narrow_int_loops`]).

use std::collections::HashSet;

use crate::{
    int_range::{compute_dominators, compute_preds, dominates},
    BinOp, Function, Inst, Intrinsic, Program, Terminator, Var,
};

/// Moves loop-invariant instructions to loop preheaders; whether anything
/// moved.
pub fn hoist_loop_invariants(prog: &mut Program) -> bool {
    let mut changed = false;
    for f in &mut prog.funcs {
        // Rounds: what moved out of an inner loop may move out of the
        // outer one.
        for _ in 0..4 {
            if !hoist_in_func(f) {
                break;
            }
            changed = true;
        }
    }
    changed
}

fn hoist_in_func(f: &mut Function) -> bool {
    let n = f.blocks.len();
    if n == 0 {
        return false;
    }
    // Exception edges count: a handler block is entered from every block
    // it guards (otherwise it looks unreachable, and so dominated by any
    // block).
    let mut preds = compute_preds(f);
    for (bi, b) in f.blocks.iter().enumerate() {
        if let Some((h, _)) = b.handler {
            if !preds[h.0 as usize].contains(&bi) {
                preds[h.0 as usize].push(bi);
            }
        }
    }
    let dom = compute_dominators(n, &preds);
    let mut defs = vec![0u32; f.vars.len()];
    for p in &f.params {
        defs[p.0 as usize] += 1;
    }
    for b in &f.blocks {
        // The error variable of a handler is set when the handler is
        // entered: never treated as defined once outside a loop.
        if let Some((_, v)) = b.handler {
            defs[v.0 as usize] = defs[v.0 as usize].max(2);
        }
        for inst in &b.insts {
            if let Some(d) = inst.def() {
                defs[d.0 as usize] += 1;
            }
        }
    }
    let mut changed = false;
    for header in 0..n {
        // Back edges into `header`.
        let latches: Vec<usize> = preds[header]
            .iter()
            .copied()
            .filter(|&p| dominates(&dom, header, p))
            .collect();
        if latches.is_empty() {
            continue;
        }
        let body = loop_body(header, &latches, &preds);
        let outside: Vec<usize> = preds[header]
            .iter()
            .copied()
            .filter(|p| !body.contains(p))
            .collect();
        let [pre] = outside[..] else {
            continue;
        };
        if f.blocks[pre].term != Terminator::Jump(crate::BlockId(header as u32)) {
            continue;
        }
        changed |= hoist_loop(f, &body, pre, &defs);
    }
    changed
}

/// The blocks of the loop with header `header` and back edges from
/// `latches`: those that reach a latch without passing the header.
fn loop_body(header: usize, latches: &[usize], preds: &[Vec<usize>]) -> HashSet<usize> {
    let mut body = HashSet::from([header]);
    let mut work: Vec<usize> = latches.to_vec();
    while let Some(b) = work.pop() {
        if body.insert(b) {
            work.extend(preds[b].iter().copied());
        }
    }
    body
}

fn hoist_loop(f: &mut Function, body: &HashSet<usize>, pre: usize, defs: &[u32]) -> bool {
    let mut blocks: Vec<usize> = body.iter().copied().collect();
    blocks.sort_unstable();
    let mut calls = false;
    let mut field_sets = HashSet::new();
    let mut global_sets = HashSet::new();
    let mut in_loop: HashSet<Var> = HashSet::new();
    for &b in &blocks {
        if let Some((h, v)) = f.blocks[b].handler {
            if body.contains(&(h.0 as usize)) {
                in_loop.insert(v);
            }
        }
        for inst in &f.blocks[b].insts {
            match inst {
                Inst::FieldSet { offset, .. } => {
                    field_sets.insert(*offset);
                }
                Inst::GlobalSet { global, .. } => {
                    global_sets.insert(*global);
                }
                _ => {}
            }
            calls |= !calls_nothing(inst);
            if let Some(d) = inst.def() {
                in_loop.insert(d);
            }
        }
    }
    let mut moved = false;
    loop {
        let mut progress = false;
        for &b in &blocks {
            let mut i = 0;
            while i < f.blocks[b].insts.len() {
                let inst = &f.blocks[b].insts[i];
                let invariant = inst.def().is_some_and(|d| defs[d.0 as usize] == 1)
                    && {
                        let mut ok = true;
                        inst.uses(|v| ok &= !in_loop.contains(&v));
                        ok
                    }
                    && match inst {
                        Inst::Const { .. } | Inst::Copy { .. } => true,
                        Inst::Binary { op, .. } => {
                            matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul)
                        }
                        Inst::GlobalGet { global, .. } => !calls && !global_sets.contains(global),
                        Inst::FieldGet { object, offset, .. } => {
                            !calls && !field_sets.contains(offset) && f.is_non_null(*object)
                        }
                        _ => false,
                    };
                if !invariant {
                    i += 1;
                    continue;
                }
                let block = &mut f.blocks[b];
                let inst = block.insts.remove(i);
                let loc = if i < block.locs.len() {
                    block.locs.remove(i)
                } else {
                    crate::SourceLoc::NONE
                };
                if let Some(d) = inst.def() {
                    in_loop.remove(&d);
                }
                let pre_block = &mut f.blocks[pre];
                if pre_block.locs.len() == pre_block.insts.len() {
                    pre_block.locs.push(loc);
                }
                pre_block.insts.push(inst);
                progress = true;
                moved = true;
            }
        }
        if !progress {
            return moved;
        }
    }
}

/// Whether `inst` runs no code of the program or host and changes no
/// object fields or module variables other than through `FieldSet` /
/// `GlobalSet`.
fn calls_nothing(inst: &Inst) -> bool {
    use Intrinsic as I;
    match inst {
        Inst::Const { .. }
        | Inst::Copy { .. }
        | Inst::Unary { .. }
        | Inst::Math { .. }
        | Inst::Binary { .. }
        | Inst::Compare { .. }
        | Inst::Convert { .. }
        | Inst::GlobalGet { .. }
        | Inst::GlobalSet { .. }
        | Inst::StrLen { .. }
        | Inst::StrIndex { .. }
        | Inst::StrCodeUnit { .. }
        | Inst::StrCharAt { .. }
        | Inst::StrCharLen { .. }
        | Inst::ToIndex { .. }
        | Inst::ArrayLen { .. }
        | Inst::ArrayNew { .. }
        | Inst::ArrayTag { .. }
        | Inst::ArrayPush { .. }
        | Inst::ArrayGet { .. }
        | Inst::ArraySet { .. }
        | Inst::ArrayPop { .. }
        | Inst::BoxNew { .. }
        | Inst::BoxGet { .. }
        | Inst::BoxSet { .. }
        | Inst::FieldGet { .. }
        | Inst::FieldSet { .. }
        | Inst::CaptureGet { .. }
        | Inst::NewObject { .. }
        | Inst::UnboxPrim { .. }
        | Inst::CheckNonNull { .. }
        | Inst::TypeTest { .. } => true,
        Inst::Intrinsic { op, .. } => matches!(
            op,
            I::BytesGetI8
                | I::BytesGetU8
                | I::BytesGetI16
                | I::BytesGetU16
                | I::BytesGetI32
                | I::BytesGetU32
                | I::BytesGetF32
                | I::BytesGetF64
                | I::BytesGetI64
                | I::BytesSet8
                | I::BytesSet16
                | I::BytesSet32
                | I::BytesSetF32
                | I::BytesSetF64
                | I::BytesSetI64
                | I::BytesElemIndex
                | I::BytesElemSlot
        ),
        _ => false,
    }
}
