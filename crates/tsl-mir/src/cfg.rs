//! Control-flow utilities shared by the passes (predecessors, dominators,
//! assignment counts), and the simplification of the control flow.
//!
//! Branches on constants: a branch whose condition is a constant set in the
//! same block becomes a jump, and blocks no longer reachable are emptied.
//! Such branches come from type tests the checker decides, e.g.
//! `typeof k === "string"` in a generic function instantiated for `string`:
//! the function is then straight-line code the inliner accepts.

use tsl_diagnostics::map::HashMap;

use crate::{par, Block, BlockId, Const, Function, Inst, Program, SourceLoc, Terminator, Var};

/// The predecessors of every block, each listed once. With
/// `handlers`, a handler block is also entered from every block it guards
/// (otherwise it looks unreachable, and so dominated by any block).
pub(crate) fn preds(f: &Function, handlers: bool) -> Vec<Vec<usize>> {
    let mut preds = vec![Vec::new(); f.blocks.len()];
    for (bi, b) in f.blocks.iter().enumerate() {
        for t in b.term.successors() {
            if !preds[t].contains(&bi) {
                preds[t].push(bi);
            }
        }
        if let (true, Some((h, _))) = (handlers, b.handler) {
            if !preds[h.0 as usize].contains(&bi) {
                preds[h.0 as usize].push(bi);
            }
        }
    }
    preds
}

/// Whether a jump of `f`, or the way to a handler, goes to an earlier block
/// or the same one: without any it has no loops.
pub(crate) fn goes_back(f: &Function) -> bool {
    f.blocks.iter().enumerate().any(|(bi, b)| {
        let handler = b.handler.map(|(h, _)| h.0 as usize);
        b.term.successors().chain(handler).any(|t| t <= bi)
    })
}

/// Block dominator sets (dense bitsets over `0..n`) of reachable blocks.
pub(crate) fn dominators(n: usize, preds: &[Vec<usize>]) -> Vec<Vec<u64>> {
    let words = n.div_ceil(64).max(1);
    let mut all_ones = vec![u64::MAX; words];
    let rem = n % 64;
    if rem != 0 {
        all_ones[words - 1] = (1u64 << rem) - 1;
    }
    let mut dom = vec![all_ones; n];
    if n == 0 {
        return dom;
    }
    dom[0] = vec![0; words];
    dom[0][0] = 1;

    let mut next = vec![u64::MAX; words];
    loop {
        let mut changed = false;
        for b in 1..n {
            if preds[b].is_empty() {
                continue;
            }
            next.fill(u64::MAX);
            for &p in &preds[b] {
                for w in 0..words {
                    next[w] &= dom[p][w];
                }
            }
            next[b / 64] |= 1u64 << (b % 64);
            if next != dom[b] {
                dom[b].copy_from_slice(&next);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    dom
}

/// The immediate dominator of every block that can be reached but the first,
/// handlers entered from what they guard.
pub(crate) fn idoms(f: &Function) -> Vec<Option<usize>> {
    let n = f.blocks.len();
    let next = |b: usize| {
        let handler = f.blocks[b].handler.map(|(h, _)| h.0 as usize);
        f.blocks[b].term.successors().chain(handler)
    };
    // The blocks, each after what it leads to but by a way back.
    let mut order = Vec::with_capacity(n);
    let mut seen = vec![false; n];
    seen[0] = true;
    let mut stack = vec![(0, next(0).collect::<Vec<_>>())];
    while let Some((b, left)) = stack.last_mut() {
        match left.pop() {
            Some(t) if !std::mem::replace(&mut seen[t], true) => {
                stack.push((t, next(t).collect()));
            }
            Some(_) => {}
            None => {
                order.push(*b);
                stack.pop();
            }
        }
    }
    let mut number = vec![usize::MAX; n];
    order.iter().enumerate().for_each(|(i, &b)| number[b] = i);
    let preds = preds(f, true);
    let mut up: Vec<Option<usize>> = vec![None; n];
    up[0] = Some(0);
    let mut changed = true;
    while changed {
        changed = false;
        for &b in order.iter().rev().skip(1) {
            let mut new: Option<usize> = None;
            for &p in preds[b].iter().filter(|&&p| number[p] != usize::MAX) {
                if up[p].is_none() {
                    continue;
                }
                new = Some(match new {
                    None => p,
                    Some(mut a) => {
                        let mut b = p;
                        while a != b {
                            while number[a] < number[b] {
                                a = up[a].expect("done");
                            }
                            while number[b] < number[a] {
                                b = up[b].expect("done");
                            }
                        }
                        a
                    }
                });
            }
            if up[b] != new {
                up[b] = new;
                changed = true;
            }
        }
    }
    up[0] = None;
    up
}

/// Whether block `a` dominates block `b` (`dom` from [`dominators`]).
pub(crate) fn dominates(dom: &[Vec<u64>], a: usize, b: usize) -> bool {
    (dom[b][a / 64] >> (a % 64)) & 1 != 0
}

/// The number of assignments of every variable: parameters count once,
/// and the error variable of a handler (set when the handler is entered)
/// at least twice, so it is never taken as assigned once.
///
/// The MIR is not in SSA form: a pass that takes a variable assigned once
/// as having one value everywhere relies on variables not being read
/// before they are assigned (the checker's definite assignment).
pub(crate) fn def_counts(f: &Function) -> Vec<u32> {
    let mut defs = vec![0u32; f.vars.len()];
    for p in &f.params {
        defs[p.0 as usize] += 1;
    }
    for b in &f.blocks {
        if let Some((_, v)) = b.handler {
            defs[v.0 as usize] = defs[v.0 as usize].max(2);
        }
        for inst in &b.insts {
            if let Some(d) = inst.def() {
                defs[d.0 as usize] += 1;
            }
        }
    }
    defs
}

/// How many times each variable is read.
pub(crate) fn use_counts(f: &Function) -> Vec<u32> {
    let mut uses = vec![0u32; f.vars.len()];
    for block in &f.blocks {
        for inst in &block.insts {
            inst.uses(|v| uses[v.0 as usize] += 1);
        }
        block.term.uses(|v| uses[v.0 as usize] += 1);
    }
    uses
}

/// Simplifies the branches of every function.
pub fn simplify_branches(prog: &mut Program) {
    for f in &mut prog.funcs {
        if fold_branches(f) {
            empty_unreachable(f);
        }
    }
}

/// [`simplify_branches`] for one function.
pub(crate) fn simplify_function(f: &mut Function) {
    if fold_branches(f) {
        empty_unreachable(f);
    }
}

/// Turns branches on constants into jumps; returns whether there were any.
fn fold_branches(f: &mut Function) -> bool {
    let mut changed = false;
    for block in &mut f.blocks {
        let Terminator::Branch { cond, then, else_ } = block.term else {
            continue;
        };
        let mut known: HashMap<Var, bool> = HashMap::default();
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

/// Removes jump chains: jumps to empty blocks that only jump on are
/// retargeted, and a block whose single predecessor jumps to it is merged
/// into that predecessor. Inlining multi-block callees leaves such chains;
/// the interpreter pays a dispatch for each jump.
pub fn merge_blocks(prog: &mut Program) {
    par::map_mut(&mut prog.funcs, |_, f| {
        thread_jumps(f);
        merge_straight(f);
    });
}

/// The block an edge to `b` can go to directly, skipping empty blocks
/// that only jump on (the entry block is kept).
fn jump_target(f: &Function, mut b: usize) -> usize {
    for _ in 0..f.blocks.len() {
        let block = &f.blocks[b];
        match block.term {
            Terminator::Jump(c) if b != 0 && block.insts.is_empty() && c.0 as usize != b => {
                b = c.0 as usize;
            }
            _ => break,
        }
    }
    b
}

fn thread_jumps(f: &mut Function) {
    for i in 0..f.blocks.len() {
        let term = match f.blocks[i].term {
            Terminator::Jump(b) => Terminator::Jump(BlockId(jump_target(f, b.0 as usize) as u32)),
            Terminator::Branch { cond, then, else_ } => Terminator::Branch {
                cond,
                then: BlockId(jump_target(f, then.0 as usize) as u32),
                else_: BlockId(jump_target(f, else_.0 as usize) as u32),
            },
            _ => continue,
        };
        f.blocks[i].term = term;
    }
}

fn merge_straight(f: &mut Function) {
    let n = f.blocks.len();
    // Predecessor counts; handler targets count as many (never merged).
    let mut preds = vec![0usize; n];
    for block in &f.blocks {
        for s in block.term.successors() {
            preds[s] += 1;
        }
        if let Some((h, _)) = block.handler {
            preds[h.0 as usize] += 2;
        }
    }
    for a in 0..n {
        while let Terminator::Jump(b) = f.blocks[a].term {
            let b = b.0 as usize;
            if b == a || b == 0 || preds[b] != 1 || f.blocks[a].handler != f.blocks[b].handler {
                break;
            }
            let taken = std::mem::replace(
                &mut f.blocks[b],
                Block::empty(Terminator::Unreachable, SourceLoc::NONE),
            );
            preds[b] = 0;
            let block = &mut f.blocks[a];
            if !taken.locs.is_empty() || !block.locs.is_empty() {
                block.locs.resize(block.insts.len(), SourceLoc::NONE);
                let mut locs = taken.locs;
                locs.resize(taken.insts.len(), SourceLoc::NONE);
                block.locs.extend(locs);
            }
            block.insts.extend(taken.insts);
            block.term = taken.term;
            block.term_loc = taken.term_loc;
        }
    }
}
