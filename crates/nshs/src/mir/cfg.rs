//! Control-flow utilities shared by the passes (predecessors, dominators,
//! assignment counts), and the simplification of the control flow.
//!
//! Branches on constants: a branch whose condition is a constant set in the
//! same block becomes a jump, and blocks no longer reachable are emptied.
//! Such branches come from type tests the checker decides, e.g.
//! `typeof k === "string"` in a generic function instantiated for `string`:
//! the function is then straight-line code the inliner accepts.

use crate::mir::{
    par, Block, BlockId, Const, Function, Inst, Intrinsic, Program, SourceLoc, Terminator, Var,
};

/// By block, those that go to it, each once ([`preds`]).
pub(crate) struct Preds {
    /// Where those of each block start in `list`.
    starts: Vec<u32>,
    list: Vec<usize>,
}

impl std::ops::Index<usize> for Preds {
    type Output = [usize];

    fn index(&self, block: usize) -> &[usize] {
        &self.list[self.starts[block] as usize..self.starts[block + 1] as usize]
    }
}

/// The predecessors of every block. With `handlers`, a handler block is also
/// entered from every block it guards (otherwise it looks unreachable, and
/// so dominated by any block).
pub(crate) fn preds(f: &Function, handlers: bool) -> Preds {
    let targets = |b: &crate::mir::Block| {
        let mut to: [Option<usize>; 3] = [None; 3];
        let handler = (b.handler.filter(|_| handlers)).map(|(h, _)| h.0 as usize);
        for t in b.term.successors().chain(handler) {
            if !to.contains(&Some(t)) {
                *(to.iter_mut().find(|t| t.is_none())).expect("at most three targets") = Some(t);
            }
        }
        to.into_iter().flatten()
    };
    // (The start of the next block's, until the list is filled.)
    let mut starts = vec![0u32; f.blocks.len() + 2];
    for t in f.blocks.iter().flat_map(targets) {
        starts[t + 2] += 1;
    }
    for i in 2..starts.len() {
        starts[i] += starts[i - 1];
    }
    let mut list = vec![0; starts[starts.len() - 1] as usize];
    for (bi, b) in f.blocks.iter().enumerate() {
        for t in targets(b) {
            list[starts[t + 1] as usize] = bi;
            starts[t + 1] += 1;
        }
    }
    Preds { starts, list }
}

/// The blocks of `f`, each with the one it comes after when that alone leads
/// to it (and is then before it here): what holds at the end of that one holds
/// at its start.
pub(crate) fn trees(f: &Function) -> Vec<(usize, Option<usize>)> {
    let n = f.blocks.len();
    let from = preds(f, true);
    let mut handles = vec![false; n];
    for (h, _) in f.blocks.iter().filter_map(|b| b.handler) {
        // (Entered from the middle of the blocks it guards.)
        handles[h.0 as usize] = true;
    }
    let parent = |b: usize| match from[b] {
        [p] if b != 0 && !handles[b] => Some(p),
        _ => None,
    };
    // (By block, the last of those that come after it, and by those, the one
    // before it.)
    let mut last = vec![None; n];
    let mut before = Vec::with_capacity(n);
    let mut stack = Vec::new();
    for b in 0..n {
        before.push(parent(b).and_then(|p| last[p].replace(b)));
    }
    stack.extend(
        (0..n)
            .rev()
            .filter(|&b| parent(b).is_none())
            .map(|b| (b, None)),
    );
    let mut out = Vec::with_capacity(n);
    // (Blocks that only lead to each other are never entered.)
    while let Some((b, p)) = stack.pop() {
        out.push((b, p));
        let after = std::iter::successors(last[b], |&c| before[c]);
        stack.extend(after.map(|c| (c, Some(b))));
    }
    out
}

/// Whether a jump of `f`, or the way to a handler, goes to an earlier block
/// or the same one: without any it has no loops.
pub(crate) fn goes_back(f: &Function) -> bool {
    f.blocks.iter().enumerate().any(|(bi, b)| {
        let handler = b.handler.map(|(h, _)| h.0 as usize);
        b.term.successors().chain(handler).any(|t| t <= bi)
    })
}

/// Which blocks dominate each block that can be reached: bits, some words a
/// block.
#[derive(Default)]
pub(crate) struct Dominators {
    words: usize,
    sets: Vec<u64>,
}

impl Dominators {
    /// Whether block `a` dominates block `b`.
    pub(crate) fn dominates(&self, a: usize, b: usize) -> bool {
        self.sets[b * self.words + a / 64] >> (a % 64) & 1 != 0
    }
}

/// The dominators of `n` blocks.
pub(crate) fn dominators(n: usize, preds: &Preds) -> Dominators {
    let words = n.div_ceil(64);
    let mut sets = vec![u64::MAX; n * words];
    if n == 0 {
        return Dominators { words, sets };
    }
    if !n.is_multiple_of(64) {
        for of in sets.chunks_exact_mut(words) {
            of[words - 1] = (1 << (n % 64)) - 1;
        }
    }
    sets[..words].fill(0);
    sets[0] = 1;

    let mut next = vec![0; words];
    loop {
        let mut changed = false;
        for b in 1..n {
            if preds[b].is_empty() {
                continue;
            }
            next.fill(u64::MAX);
            for &p in &preds[b] {
                for (x, of) in next.iter_mut().zip(&sets[p * words..]) {
                    *x &= of;
                }
            }
            next[b / 64] |= 1 << (b % 64);
            let of = &mut sets[b * words..][..words];
            if next != of {
                of.copy_from_slice(&next);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    Dominators { words, sets }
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
    par::map_mut(&mut prog.funcs, |_, f| simplify_function(f));
}

/// [`simplify_branches`] for one function.
pub(crate) fn simplify_function(f: &mut Function) {
    if fold_branches(f) {
        empty_unreachable(f);
    }
}

/// Whether `f` asks who runs it ([`Intrinsic::Interpreted`]).
pub fn asks_interpreted(f: &Function) -> bool {
    f.blocks.iter().any(|b| asked(b).is_some())
}

/// The answer's variable where `block` branches on it.
fn asked(block: &Block) -> Option<Var> {
    match block.insts.last() {
        Some(&Inst::Intrinsic {
            op: Intrinsic::Interpreted,
            dst,
            ..
        }) => dst,
        _ => None,
    }
}

/// Makes `f` the function for the interpreter, if `interpreted`, or for
/// native code. Its blocks keep their numbers.
pub fn settle_interpreted(f: &mut Function, interpreted: bool) {
    for block in &mut f.blocks {
        if let (Some(dst), Some(last)) = (asked(block), block.insts.last_mut()) {
            let value = Const::Bool(interpreted);
            *last = Inst::Const { dst, value };
        }
    }
    simplify_function(f);
}

/// Turns branches on constants into jumps; returns whether there were any.
pub(crate) fn fold_branches(f: &mut Function) -> bool {
    let mut changed = false;
    for block in &mut f.blocks {
        let Terminator::Branch { cond, then, else_ } = block.term else {
            continue;
        };
        let set = block.insts.iter().rfind(|i| i.def() == Some(cond));
        if let Some(&Inst::Const {
            value: Const::Bool(b),
            ..
        }) = set
        {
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

pub(crate) fn thread_jumps(f: &mut Function) {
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

pub(crate) fn merge_straight(f: &mut Function) {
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
