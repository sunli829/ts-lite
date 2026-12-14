//! Branches on constants.
//!
//! A branch whose condition is a constant set in the same block becomes a
//! jump, and blocks no longer reachable are emptied. Such branches come
//! from type tests the checker decides, e.g. `typeof k === "string"` in a
//! generic function instantiated for `string`: the function is then
//! straight-line code the inliner accepts.

use std::collections::HashMap;

use crate::{Const, Function, Inst, Program, Terminator, Var};

/// Simplifies the branches of every function.
pub fn simplify_branches(prog: &mut Program) {
    for f in &mut prog.funcs {
        if fold_branches(f) {
            empty_unreachable(f);
        }
    }
}

/// Turns branches on constants into jumps; returns whether there were any.
fn fold_branches(f: &mut Function) -> bool {
    let mut changed = false;
    for block in &mut f.blocks {
        let Terminator::Branch { cond, then, else_ } = block.term else {
            continue;
        };
        let mut known: HashMap<Var, bool> = HashMap::new();
        for inst in &block.insts {
            if let Some(d) = inst.def() {
                match inst {
                    Inst::Const {
                        value: Const::Bool(b),
                        ..
                    } => known.insert(d, *b),
                    _ => known.remove(&d),
                };
            }
        }
        if let Some(&b) = known.get(&cond) {
            block.term = Terminator::Jump(if b { then } else { else_ });
            changed = true;
        }
    }
    changed
}

/// Empties the blocks that cannot be reached from the entry block.
fn empty_unreachable(f: &mut Function) {
    let n = f.blocks.len();
    let mut reached = vec![false; n];
    let mut stack = vec![0usize];
    while let Some(b) = stack.pop() {
        if b >= n || reached[b] {
            continue;
        }
        reached[b] = true;
        let block = &f.blocks[b];
        stack.extend(block.term.successors());
        if let Some((h, _)) = block.handler {
            stack.push(h.0 as usize);
        }
    }
    for (b, block) in f.blocks.iter_mut().enumerate() {
        if !reached[b] {
            block.insts.clear();
            block.locs.clear();
            block.term = Terminator::Unreachable;
            block.handler = None;
        }
    }
}
