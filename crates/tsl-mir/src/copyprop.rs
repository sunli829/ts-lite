//! Copy propagation.
//!
//! Lowering and inlining leave many copies between variables (an argument
//! copied into a parameter, `s += x` computed into a temporary then copied
//! back). Native code does not mind (Cranelift sees through them), but the
//! interpreter spends a dispatch on each. Three steps, repeated while they
//! change something:
//!
//! 1. Within a block, a read of `d` after `d = s` (a copy) reads `s` instead,
//!    as long as neither has been written since.
//! 2. Copies and constants into variables nothing reads are removed.
//! 3. `t = op(...); v = t` where `t` is written and read only there becomes `v
//!    = op(...)`.

use tsl_diagnostics::map::{HashMap, HashSet};

use crate::{
    cfg::{def_counts, use_counts},
    par, Function, Inst, Program, Var,
};

/// Propagates copies in every function.
pub fn propagate_copies(prog: &mut Program) {
    par::map_mut(&mut prog.funcs, |_, f| loop {
        forward(f);
        let removed = remove_dead(f);
        let coalesced = coalesce(f);
        if !removed && !coalesced {
            break;
        }
    });
}

/// Step 1.
fn forward(f: &mut Function) {
    let vars = &f.vars;
    for block in &mut f.blocks {
        let mut alias: HashMap<Var, Var> = HashMap::default();
        for inst in &mut block.insts {
            if !alias.is_empty() {
                inst.uses_mut(|v| {
                    if let Some(&s) = alias.get(v) {
                        *v = s;
                    }
                });
            }
            if let Some(d) = inst.def() {
                alias.retain(|&k, &mut s| k != d && s != d);
                if let Inst::Copy { dst, src } = *inst {
                    if dst != src && vars[dst.0 as usize] == vars[src.0 as usize] {
                        alias.insert(dst, src);
                    }
                }
            }
        }
        if !alias.is_empty() {
            block.term.uses_mut(|v| {
                if let Some(&s) = alias.get(v) {
                    *v = s;
                }
            });
        }
    }
}

/// Step 2.
fn remove_dead(f: &mut Function) -> bool {
    let uses = use_counts(f);
    let mut changed = false;
    for block in &mut f.blocks {
        changed |= block.retain(|_, inst| match inst {
            Inst::Copy { dst, src } => dst != src && uses[dst.0 as usize] > 0,
            Inst::Const { dst, .. } => uses[dst.0 as usize] > 0,
            _ => true,
        });
    }
    changed
}

/// Step 3.
fn coalesce(f: &mut Function) -> bool {
    let uses = use_counts(f);
    let defs = def_counts(f);
    let vars = &f.vars;
    let mut changed = false;
    for block in &mut f.blocks {
        let mut gone: HashSet<usize> = HashSet::default();
        for i in 1..block.insts.len() {
            let Inst::Copy { dst: v, src: t } = block.insts[i] else {
                continue;
            };
            let prev = &block.insts[i - 1];
            if gone.contains(&(i - 1))
                || t == v
                || prev.def() != Some(t)
                || defs[t.0 as usize] != 1
                || uses[t.0 as usize] != 1
                || vars[t.0 as usize] != vars[v.0 as usize]
            {
                continue;
            }
            // An instruction reading the variable it writes must read all
            // its operands first: only simple ones are known to.
            let mut reads_v = false;
            prev.uses(|u| reads_v |= u == v);
            let simple = matches!(
                prev,
                Inst::Const { .. }
                    | Inst::Copy { .. }
                    | Inst::Unary { .. }
                    | Inst::Binary { .. }
                    | Inst::Compare { .. }
                    | Inst::Convert { .. }
                    | Inst::Math { .. }
            );
            if reads_v && !simple {
                continue;
            }
            *block.insts[i - 1].def_mut().expect("writes t") = v;
            gone.insert(i);
        }
        if !gone.is_empty() {
            block.retain(|i, _| !gone.contains(&i));
            changed = true;
        }
    }
    changed
}
