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
//! reference may be, see [`crate::mir::insert_null_checks`]) moves ahead of the
//! null check that guards it in the loop: the moved read goes through
//! [`ConvOp::NullSafeAddr`], which stands a zeroed object in for a missing
//! one, and its value is used only where the check has passed.
//!
//! A field read behind a test of the object's type is not valid for every
//! object and stays behind it ([`crate::mir::guards`]).
//!
//! A variable non-null because of a check in the loop (the receiver of an
//! inlined method, a copy of the object checked before the call) is not known
//! to be when its copy has moved ahead of that check. The loop then reads what
//! it is a copy of, which the check is of.
//!
//! This mostly helps the interpreter: the field reads of a typed array
//! (`__bytes`, `__offset`, `__len`) and the loop bound in a module
//! variable leave the loop, and the bound can then narrow the loop
//! counter to `i32` ([`crate::mir::narrow_int_loops`]).

use crate::{
    diagnostics::map::HashSet,
    mir::{
        cfg::{def_counts, dominators, goes_back, preds},
        guards::{Guards, Types},
        inline::in_predicates,
        nullcheck::makes_non_null,
        par,
        small::SmallMap,
        BinOp, ConvOp, Function, Inst, MTy, Program, Terminator, Var, NULL_SAFE_BYTES,
    },
};

/// Moves loop-invariant instructions to loop preheaders; whether anything
/// moved.
pub fn hoist_loop_invariants(prog: &mut Program) -> bool {
    let predicates = in_predicates(prog);
    let types = Types {
        classes: &prog.classes,
        casts: &prog.casts,
        predicates: &predicates,
    };
    par::any_mut(&mut prog.funcs, |f| {
        let mut changed = false;
        // Rounds: what moved out of an inner loop may move out of the
        // outer one.
        for _ in 0..4 {
            if !hoist_in_func(f, types) {
                break;
            }
            changed = true;
        }
        changed
    })
}

fn hoist_in_func(f: &mut Function, types: Types) -> bool {
    let n = f.blocks.len();
    if n == 0 || !goes_back(f) {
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
            .filter(|&p| dom.dominates(header, p))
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
        if f.blocks[pre].term != Terminator::Jump(crate::mir::BlockId(header as u32)) {
            continue;
        }
        changed |= hoist_loop(f, types, &body, (pre, header), &defs);
    }
    changed
}

/// The blocks of the loop with header `header` and back edges from
/// `latches`: those that reach a latch without passing the header.
fn loop_body(header: usize, latches: &[usize], preds: &crate::mir::cfg::Preds) -> HashSet<usize> {
    let mut body = HashSet::from_iter([header]);
    let mut work: Vec<usize> = latches.to_vec();
    while let Some(b) = work.pop() {
        if body.insert(b) {
            work.extend(preds[b].iter().copied());
        }
    }
    body
}

/// Moves what it can out of the loop of blocks `body` with header `header` to
/// `pre`; whether anything moved.
fn hoist_loop(
    f: &mut Function,
    types: Types,
    body: &HashSet<usize>,
    (pre, header): (usize, usize),
    defs: &[u32],
) -> bool {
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
    // (Only field reads ask.)
    let mut reads = blocks.iter().flat_map(|&b| &f.blocks[b].insts);
    let reads = !calls && reads.any(|i| matches!(i, Inst::FieldGet { .. }));
    let mut guards = reads.then(|| Guards::new(f, types, header, &blocks, defs));
    let mut moved = false;
    // What the variables set by the copies that moved are copies of.
    let mut copies: SmallMap<Var, Var> = SmallMap::default();
    // The `NullSafeAddr` of each object whose reads moved, in `pre`.
    let mut addrs: crate::diagnostics::map::HashMap<Var, Var> =
        crate::diagnostics::map::HashMap::default();
    loop {
        let mut progress = false;
        for &b in &blocks {
            let mut i = 0;
            while i < f.blocks[b].insts.len() {
                // (Each is seen again after the last one moved.)
                if !copies.is_empty() {
                    f.blocks[b].insts[i].uses_mut(|v| *v = copies.get(*v).unwrap_or(*v));
                }
                let inst = &f.blocks[b].insts[i];
                // (The addresses made here are not in `defs`.)
                let once = |d: Var| defs.get(d.0 as usize) == Some(&1);
                let invariant = inst.def().is_some_and(once)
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
                        Inst::FieldGet {
                            object,
                            offset,
                            class,
                            ..
                        } => {
                            !calls
                                && !field_sets.contains(offset)
                                && (f.is_non_null(*object)
                                    || (f.vars[object.0 as usize] == MTy::Ref
                                        && offset + 8 <= NULL_SAFE_BYTES))
                                && !inst.effects(f).may_fail
                                && (guards.as_mut())
                                    .is_some_and(|g| g.allows(b, *object, *offset, *class))
                        }
                        _ => false,
                    };
                if !invariant {
                    i += 1;
                    continue;
                }
                let non_null = makes_non_null(inst, &|v| f.is_non_null(v));
                let (mut inst, loc) = f.blocks[b].remove(i);
                if let Some(d) = inst.def() {
                    in_loop.remove(&d);
                    if !non_null && f.is_non_null(d) {
                        f.non_null[d.0 as usize] = false;
                    }
                }
                if let Inst::Copy { dst, src } = inst {
                    if f.vars[dst.0 as usize] == f.vars[src.0 as usize] {
                        copies.insert(dst, src);
                    }
                }
                if let Inst::FieldGet { object, .. } = &mut inst {
                    if !f.is_non_null(*object) {
                        let src = *object;
                        *object = match addrs.get(&src) {
                            Some(&a) => a,
                            None => {
                                let a = f.new_var(MTy::I64);
                                let addr = Inst::Convert {
                                    dst: a,
                                    op: ConvOp::NullSafeAddr,
                                    src,
                                };
                                f.blocks[pre].push(addr, crate::mir::SourceLoc::NONE);
                                addrs.insert(src, a);
                                a
                            }
                        };
                    }
                }
                f.blocks[pre].push(inst, loc);
                progress = true;
                moved = true;
            }
        }
        if !progress {
            if !copies.is_empty() {
                for &b in &blocks {
                    let of = |v: &mut Var| *v = copies.get(*v).unwrap_or(*v);
                    f.blocks[b].term.uses_mut(of);
                }
            }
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
