//! Jump threading of the state machines generators and async functions are
//! (`types::resumable`): a step function is a loop that looks its state up,
//!
//! ```text
//! for (;;) { if (#s === 0) { ..; #s = 2; } else if (#s === 1) { .. } .. }
//! ```
//!
//! and the code of a state that sets the next one goes there directly. What
//! is left to look up is where the function goes on when it is called, so
//! the states it is left with are compared first.

use crate::{
    diagnostics::map::{HashMap, HashSet},
    mir::{
        cfg, par, Block, BlockId, CmpOp, Const, Function, Inst, MTy, Program, SourceLoc,
        Terminator, Var,
    },
};

/// Threads the state machines of `prog`.
pub fn thread_states(prog: &mut Program) {
    par::map_mut(&mut prog.funcs, |_, f| {
        if f.captures.is_some() {
            thread(f);
        }
    });
}

/// A block that compares the state with a constant: `if (#s === value) then
/// else next`.
struct Test {
    block: usize,
    /// The capture the state is.
    index: u32,
    value: i32,
    then: usize,
    next: usize,
}

fn test(f: &Function, block: usize) -> Option<Test> {
    let b = &f.blocks[block];
    let (mut state, mut constant) = (None, None);
    let (last, before) = b.insts.split_last()?;
    for inst in before {
        match *inst {
            Inst::CaptureGet { dst, index, .. } if state.is_none() => state = Some((dst, index)),
            Inst::Const {
                dst,
                value: Const::I32(value),
            } if constant.is_none() => constant = Some((dst, value)),
            _ => return None,
        }
    }
    let ((state, index), (constant, value)) = (state?, constant?);
    let Inst::Compare {
        dst,
        op: CmpOp::Eq,
        ty: MTy::I32,
        lhs,
        rhs,
    } = *last
    else {
        return None;
    };
    let Terminator::Branch { cond, then, else_ } = b.term else {
        return None;
    };
    let fits = lhs == state && rhs == constant && cond == dst;
    fits.then_some(Test {
        block,
        index,
        value,
        then: then.0 as usize,
        next: else_.0 as usize,
    })
}

/// Whether block `b` begins the loop of a step function.
pub(super) fn looks_state_up(f: &Function, b: usize) -> bool {
    let compared = |b: usize| match f.blocks[b].insts.last() {
        Some(&Inst::Compare { lhs, .. }) => Some(lhs),
        _ => None,
    };
    let Some(first) = f.captures.as_ref().and_then(|_| test(f, b)) else {
        return false;
    };
    // (The others compare the same, see `thread`.)
    let copies = |i: &Inst| matches!(*i, Inst::Copy { src, .. } if Some(src) == compared(b));
    f.blocks[first.next].insts.iter().any(copies)
        || test(f, first.next).is_some_and(|t| t.index == first.index)
}

fn thread(f: &mut Function) {
    if (0..f.blocks.len())
        .filter_map(|b| test(f, b))
        .nth(1)
        .is_none()
    {
        return;
    }
    // (The loop begins with a block that only goes to the first test.)
    cfg::thread_jumps(f);
    let Some(tests) = find(f) else { return };
    let (first, index) = (tests[0].block, tests[0].index);
    let last = tests[tests.len() - 1].next;
    let mut to: HashMap<i32, usize> = HashMap::default();
    for t in &tests {
        to.entry(t.value).or_insert(t.then);
    }
    let chain: HashSet<usize> = tests.iter().map(|t| t.block).collect();
    // The states the function is left with (`None`: one computed, which may
    // be any).
    let mut left = HashSet::from_iter([Some(0)]);
    for b in 0..f.blocks.len() {
        let goes_on = matches!(f.blocks[b].term, Terminator::Jump(t) if t.0 as usize == first);
        let mut sets = states_set(f, b, index);
        if let Some((state, true)) = sets.last().copied() {
            if goes_on && !chain.contains(&b) && state.is_some() {
                let target = state.and_then(|s| to.get(&s).copied()).unwrap_or(last);
                f.blocks[b].term = Terminator::Jump(BlockId(target as u32));
                sets.pop();
            }
        }
        left.extend(sets.into_iter().map(|(state, _)| state));
    }
    // Those first; the others, as the one it begins with, after them.
    let mut order: Vec<(i32, usize)> = tests.iter().map(|t| (t.value, t.then)).collect();
    order.sort_by_key(|(value, _)| (*value == 0, !left.contains(&Some(*value))));
    let known = !left.contains(&None);
    if known {
        order.retain(|(value, _)| left.contains(&Some(*value)));
    }
    let state = f.blocks[first].insts.iter().find_map(|i| match i {
        Inst::CaptureGet { dst, .. } => Some(*dst),
        _ => None,
    });
    let state = state.expect("the first test reads it");
    for (i, (t, (value, then))) in tests.iter().zip(&order).enumerate() {
        let b = &mut f.blocks[t.block];
        for inst in &mut b.insts {
            match inst {
                Inst::Const { value: of, .. } => *of = Const::I32(*value),
                Inst::CaptureGet { dst, .. } if t.block != first => {
                    *inst = Inst::Copy {
                        dst: *dst,
                        src: state,
                    }
                }
                _ => {}
            }
        }
        if let Terminator::Branch {
            then: to, else_, ..
        } = &mut b.term
        {
            *to = BlockId(*then as u32);
            if i + 1 == order.len() {
                *else_ = BlockId(last as u32);
            }
        }
    }
    for t in &tests[order.len()..] {
        f.blocks[t.block] = Block::empty(Terminator::Unreachable, SourceLoc::NONE);
    }
    if known {
        drop_stores(f, index);
    }
}

/// Removes the stores of the state (in capture `index`) another one follows
/// before the function returns or calls anything. (It is not called again
/// once it has thrown.)
fn drop_stores(f: &mut Function, index: u32) {
    let n = f.blocks.len();
    // Whether what the state is at the start of each block matters.
    let mut read = vec![false; n];
    let step = |f: &Function, inst: &Inst, read: bool, handler: bool| match inst {
        Inst::CaptureSet { index: of, .. } if *of == index => false,
        Inst::CaptureGet { index: of, .. } if *of == index => true,
        _ => {
            let effects = inst.effects(f);
            read || effects.calls || effects.may_fail && handler
        }
    };
    let at_end = |f: &Function, read: &[bool], b: usize| {
        let block = &f.blocks[b];
        let handler = block.handler.is_some_and(|(h, _)| read[h.0 as usize]);
        let end = match block.term {
            Terminator::Return(_) => true,
            Terminator::Throw(_) => handler,
            _ => block.term.successors().any(|t| read[t]),
        };
        (end, handler)
    };
    loop {
        let mut changed = false;
        for b in (0..n).rev() {
            let (end, handler) = at_end(f, &read, b);
            let insts = f.blocks[b].insts.iter().rev();
            let start = insts.fold(end, |read, inst| step(f, inst, read, handler));
            changed |= start && !std::mem::replace(&mut read[b], start);
        }
        if !changed {
            break;
        }
    }
    for b in 0..n {
        let (mut needed, handler) = at_end(f, &read, b);
        let mut dead = Vec::new();
        for (i, inst) in f.blocks[b].insts.iter().enumerate().rev() {
            if !needed && matches!(inst, Inst::CaptureSet { index: of, .. } if *of == index) {
                dead.push(i);
            }
            needed = step(f, inst, needed, handler);
        }
        let block = &mut f.blocks[b];
        for i in dead {
            block.insts.remove(i);
            if i < block.locs.len() {
                block.locs.remove(i);
            }
        }
    }
}

/// The tests of the loop, each the `next` of the one before it, when nothing
/// else leads to them (but the first) or uses what they compute.
fn find(f: &Function) -> Option<Vec<Test>> {
    let preds = cfg::preds(f, true);
    let defs = cfg::def_counts(f);
    let starts = |t: &Test| {
        let from = &preds[t.block];
        from.len() > 1
            && from
                .iter()
                .any(|&p| matches!(f.blocks[p].term, Terminator::Jump(_)))
    };
    let first = (0..f.blocks.len())
        .filter_map(|b| test(f, b))
        .find(starts)?;
    let index = first.index;
    let mut tests = vec![first];
    loop {
        let last = &tests[tests.len() - 1];
        let next = test(f, last.next)
            .filter(|t| t.index == index && preds[t.block][..] == [last.block] && t.block != 0);
        match next {
            Some(t) => tests.push(t),
            None => break,
        }
    }
    let chain: HashSet<usize> = tests.iter().map(|t| t.block).collect();
    let mut made: HashSet<Var> = HashSet::default();
    for t in &tests {
        made.extend(f.blocks[t.block].insts.iter().filter_map(|i| i.def()));
    }
    let mut alone = made.iter().all(|v| defs[v.0 as usize] == 1);
    for (_, b) in (f.blocks.iter().enumerate()).filter(|(b, _)| !chain.contains(b)) {
        let mut use_of = |v: Var| alone &= !made.contains(&v);
        b.insts.iter().for_each(|i| i.uses(&mut use_of));
        b.term.uses(&mut use_of);
    }
    (tests.len() > 1 && alone).then_some(tests)
}

/// What block `b` sets capture `index` to, in order: the constant (`None`:
/// another value), and whether only the jump at its end is left to do.
fn states_set(f: &Function, b: usize, index: u32) -> Vec<(Option<i32>, bool)> {
    let insts = &f.blocks[b].insts;
    let mut sets = Vec::new();
    for (i, inst) in insts.iter().enumerate() {
        let Inst::CaptureSet {
            index: of, value, ..
        } = *inst
        else {
            continue;
        };
        if of != index {
            continue;
        }
        let constant = insts[..i].iter().rev().find(|i| i.def() == Some(value));
        let state = match constant {
            Some(&Inst::Const {
                value: Const::I32(state),
                ..
            }) => Some(state),
            _ => None,
        };
        let rest = insts[i + 1..].iter();
        let mut rest = rest.map(|inst| inst.effects(f));
        sets.push((state, rest.all(|e| !e.calls && !e.may_fail)));
    }
    sets
}
