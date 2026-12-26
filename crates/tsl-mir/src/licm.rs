//! Loop-invariant code motion.
//!
//! Moves instructions whose value is the same in every iteration of a
//! loop to the loop's preheader (the one block outside the loop that
//! enters it, ending with a jump to the header), so that it runs once:
//! constants, copies, `+` / `-` / `*`, module variable reads when the loop
//! does not assign the variable, and field reads when the loop writes no
//! field at that offset. Only instructions that cannot fail are moved (a
//! loop may run no iteration), and only when the loop calls no code (which
//! could assign fields and variables). A moved instruction must be the
//! only definition of its variable.
//!
//! A field read of an object that may be `undefined` / `null` (any
//! reference may be, see [`crate::insert_null_checks`]) moves ahead of the
//! null check that guards it in the loop: the moved read goes through
//! [`ConvOp::NullSafeAddr`], which stands a zeroed object in for a missing
//! one, and its value is used only where the check has passed.
//!
//! This mostly helps the interpreter: the field reads of a typed array
//! (`__bytes`, `__offset`, `__len`) and the loop bound in a module
//! variable leave the loop, and the bound can then narrow the loop
//! counter to `i32` ([`crate::narrow_int_loops`]).

use tsl_diagnostics::map::HashSet;

use crate::{
    cfg::{def_counts, dominates, dominators, preds},
    par, BinOp, ConvOp, Function, Inst, MTy, Program, Terminator, Var, NULL_SAFE_BYTES,
};

/// Moves loop-invariant instructions to loop preheaders; whether anything
/// moved.
pub fn hoist_loop_invariants(prog: &mut Program) -> bool {
    par::any_mut(&mut prog.funcs, |f| {
        let mut changed = false;
        // Rounds: what moved out of an inner loop may move out of the
        // outer one.
        for _ in 0..4 {
            if !hoist_in_func(f) {
                break;
            }
            changed = true;
        }
        changed
    })
}

fn hoist_in_func(f: &mut Function) -> bool {
    let n = f.blocks.len();
    if n == 0 {
        return false;
    }
    // Exception edges count (see `cfg::preds`).
    let preds = preds(f, true);
    let dom = dominators(n, &preds);
    let defs = def_counts(f);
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
    let mut body = HashSet::from_iter([header]);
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
    let mut field_sets = HashSet::default();
    let mut global_sets = HashSet::default();
    let mut in_loop: HashSet<Var> = HashSet::default();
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
            calls |= !calls_nothing(f, inst);
            if let Some(d) = inst.def() {
                in_loop.insert(d);
            }
        }
    }
    let mut moved = false;
    // The `NullSafeAddr` of each object whose reads moved, in `pre`.
    let mut addrs: tsl_diagnostics::map::HashMap<Var, Var> =
        tsl_diagnostics::map::HashMap::default();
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
                            !calls
                                && !field_sets.contains(offset)
                                && (f.is_non_null(*object)
                                    || (f.vars[object.0 as usize] == MTy::Ref
                                        && offset + 8 <= NULL_SAFE_BYTES))
                                && !inst.effects(f).may_fail
                        }
                        _ => false,
                    };
                if !invariant {
                    i += 1;
                    continue;
                }
                let block = &mut f.blocks[b];
                let mut inst = block.insts.remove(i);
                let loc = if i < block.locs.len() {
                    block.locs.remove(i)
                } else {
                    crate::SourceLoc::NONE
                };
                if let Some(d) = inst.def() {
                    in_loop.remove(&d);
                }
                if let Inst::FieldGet { object, .. } = &mut inst {
                    if !f.is_non_null(*object) {
                        let src = *object;
                        *object = match addrs.get(&src) {
                            Some(&a) => a,
                            None => {
                                let a = Var(f.vars.len() as u32);
                                f.vars.push(MTy::I64);
                                let pre_block = &mut f.blocks[pre];
                                if pre_block.locs.len() == pre_block.insts.len() {
                                    pre_block.locs.push(crate::SourceLoc::NONE);
                                }
                                pre_block.insts.push(Inst::Convert {
                                    dst: a,
                                    op: ConvOp::NullSafeAddr,
                                    src,
                                });
                                addrs.insert(src, a);
                                a
                            }
                        };
                    }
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
/// object fields other than through `FieldSet` (module variables change
/// only through `GlobalSet`).
fn calls_nothing(f: &Function, inst: &Inst) -> bool {
    let e = inst.effects(f);
    !e.calls && !e.writes_fields
}
