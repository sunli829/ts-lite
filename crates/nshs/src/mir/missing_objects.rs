//! Loops without the checks of the objects they use in every round.
//!
//! `for (...) t += x.m(i)` checks in every round that `x` is not `undefined`.
//! The check cannot go ahead of the loop, which may run no round or not get
//! that far. What can is a test: with every such object there, the loop runs
//! without the checks, and otherwise an unchanged copy of it runs, which
//! throws where the program does.
//!
//! ```text
//! pre:  a = x or zeros; f = a.f          pre:  a = x or zeros; f = a.f
//!       i = 0; jump head                       if (x is missing) cold else warm
//! head: if (i < n) body else exit        warm: i = 0; jump head
//! body: check x; t += f + i; ...         head, body: as before, less the check
//!                                        cold: i = 0; jump to a copy of head
//! ```
//!
//! Only for objects whose reads moved out of a loop
//! ([`crate::mir::hoist_loop_invariants`]), and for small loops that call no
//! code: in others the check is little of what a round does.

use crate::{
    diagnostics::map::{HashMap, HashSet},
    mir::{
        cfg::{def_counts, dominators, goes_back, preds},
        licm::{calls_nothing, loop_body},
        live::liveness,
        Block, BlockId, ConvOp, Function, Inst, MTy, Terminator, TypeTest, Var,
    },
};

/// Loops larger than this (instructions) are not copied.
const MAX_LOOP_INSTS: usize = 80;

/// At most this many loops of a function are copied.
const MAX_LOOPS: usize = 8;

/// Copies the loops of `f`; returns the blocks of the copies, which run when
/// an object is missing.
pub(crate) fn version_loops(f: &mut Function) -> HashSet<usize> {
    let mut cold = HashSet::default();
    let mut objects: HashSet<Var> = HashSet::default();
    for inst in f.blocks.iter().flat_map(|b| &b.insts) {
        if let Inst::Convert {
            op: ConvOp::NullSafeAddr,
            src,
            ..
        } = *inst
        {
            objects.insert(src);
        }
    }
    let checked = |i: &Inst| matches!(i, Inst::CheckNonNull { src, .. } if objects.contains(src));
    for _ in 0..MAX_LOOPS {
        let warm = f.blocks.iter().enumerate();
        let mut warm = warm.filter(|(b, _)| !cold.contains(b));
        if !warm.any(|(_, b)| b.insts.iter().any(checked)) || !goes_back(f) {
            break;
        }
        let Some(l) = find(f, &objects, &cold) else {
            break;
        };
        version(f, &l, &mut cold);
    }
    cold
}

/// A loop entered only from `pre`, which jumps to `head`.
struct Loop {
    pre: usize,
    head: usize,
    /// In order.
    blocks: Vec<usize>,
    /// What it checks.
    objects: Vec<Var>,
}

/// The largest loop to copy, if there is any: an outer one before those in it.
fn find(f: &Function, objects: &HashSet<Var>, cold: &HashSet<usize>) -> Option<Loop> {
    // (Exception edges count, see `cfg::preds`.)
    let preds = preds(f, true);
    let dom = dominators(f.blocks.len(), &preds);
    let mut found: Option<Loop> = None;
    for head in (1..f.blocks.len()).filter(|head| !cold.contains(head)) {
        let (latches, outside): (Vec<usize>, Vec<usize>) =
            preds[head].iter().partition(|&&p| dom.dominates(head, p));
        let &[pre] = &outside[..] else {
            continue;
        };
        if latches.is_empty() || f.blocks[pre].term != Terminator::Jump(BlockId(head as u32)) {
            continue;
        }
        let body = loop_body(head, &latches, &preds);
        if found.as_ref().is_some_and(|l| l.blocks.len() >= body.len()) {
            continue;
        }
        let insts = || body.iter().flat_map(|&b| &f.blocks[b].insts);
        if insts().count() > MAX_LOOP_INSTS || !insts().all(|i| calls_nothing(f, i)) {
            continue;
        }
        let mut assigned: HashSet<Var> = insts().filter_map(Inst::def).collect();
        assigned.extend(body.iter().filter_map(|&b| Some(f.blocks[b].handler?.1)));
        let mut blocks: Vec<usize> = body.iter().copied().collect();
        blocks.sort_unstable();
        let mut checked = Vec::new();
        for inst in blocks.iter().flat_map(|&b| &f.blocks[b].insts) {
            if let Inst::CheckNonNull { src, .. } = *inst {
                if objects.contains(&src) && !assigned.contains(&src) && !checked.contains(&src) {
                    checked.push(src);
                }
            }
        }
        if !checked.is_empty() {
            found = Some(Loop {
                pre,
                head,
                blocks,
                objects: checked,
            });
        }
    }
    found
}

fn version(f: &mut Function, l: &Loop, cold: &mut HashSet<usize>) {
    let defs = def_counts(f);
    let once = |v: Var| defs.get(v.0 as usize) == Some(&1);

    // The copy. What only the loop sets and reads has names of its own there:
    // a variable set once stays so. (Not what one run of the loop leaves for the
    // next: they may not be of the same copy.)
    let live = liveness(f);
    let inside = |b: usize| l.blocks.binary_search(&b).is_ok();
    let mut names: HashMap<Var, Var> = HashMap::default();
    for inst in l.blocks.iter().flat_map(|&b| &f.blocks[b].insts) {
        if let Some(d) = inst
            .def()
            .filter(|d| once(*d) && !live.live_in.of(l.head).contains(*d))
        {
            names.insert(d, d);
        }
    }
    for (_, block) in f.blocks.iter().enumerate().filter(|(b, _)| !inside(*b)) {
        let mut used = |v| {
            names.remove(&v);
        };
        block.insts.iter().for_each(|i| i.uses(&mut used));
        block.term.uses(&mut used);
    }
    let mut own: Vec<Var> = names.keys().copied().collect();
    own.sort_unstable_by_key(|v| v.0);
    for v in own {
        let new = f.new_var(f.vars[v.0 as usize]);
        names.insert(v, new);
    }
    let base = f.blocks.len();
    let copy_of = |b: usize| l.blocks.binary_search(&b).map_or(b, |k| base + k);
    for &b in &l.blocks {
        let mut block = f.blocks[b].clone();
        block.map_targets(copy_of);
        let rename = |v: &mut Var| *v = names.get(v).copied().unwrap_or(*v);
        for inst in &mut block.insts {
            inst.uses_mut(rename);
            inst.def_mut().into_iter().for_each(rename);
        }
        block.term.uses_mut(rename);
        cold.insert(f.blocks.len());
        f.blocks.push(block);
    }

    // The checks.
    for &b in &l.blocks {
        let there =
            |i: &Inst| matches!(i, Inst::CheckNonNull { src, .. } if l.objects.contains(src));
        let gone: Vec<bool> = f.blocks[b].insts.iter().map(there).collect();
        if gone.contains(&true) {
            f.blocks[b].retain(|i, _| !gone[i]);
        }
    }

    // What the loops begin with is set by each on its own, where the passes
    // that look at counters expect it.
    let (handler, loc) = (f.blocks[l.pre].handler, f.blocks[l.pre].term_loc);
    let enter = |head: usize| Block {
        handler,
        ..Block::empty(Terminator::Jump(BlockId(head as u32)), loc)
    };
    let (mut warm, mut copy) = (enter(l.head), enter(copy_of(l.head)));
    // (Not an object: the tests come before.)
    let stays = |v: Var| once(v) || l.objects.contains(&v);
    let first = first_values(f, &f.blocks[l.pre], &stays);
    for &i in &first {
        let (inst, loc) = (&f.blocks[l.pre].insts[i], f.blocks[l.pre].loc_at(i));
        warm.push(inst.clone(), loc);
        copy.push(inst.clone(), loc);
    }
    f.blocks[l.pre].retain(|i, _| !first.contains(&i));
    let copy_at = BlockId(f.blocks.len() as u32);
    cold.insert(f.blocks.len());
    f.blocks.push(copy);

    // The tests. (An object read from a missing one is `undefined`, as the
    // object that stands in for that is zeros.)
    let mut at = l.pre;
    for (k, &object) in l.objects.iter().enumerate() {
        let missing = f.new_var(MTy::Bool);
        let test = Inst::TypeTest {
            dst: missing,
            src: object,
            test: TypeTest::Nullish,
        };
        f.blocks[at].push(test, loc);
        let next = f.blocks.len();
        f.blocks[at].term = Terminator::Branch {
            cond: missing,
            then: copy_at,
            else_: BlockId(next as u32),
        };
        let last = k + 1 == l.objects.len();
        f.blocks.push(if last {
            std::mem::replace(&mut warm, enter(0))
        } else {
            enter(0)
        });
        at = next;
    }
}

/// The instructions of `pre` that give variables the loop assigns their first
/// values, constants and copies of what is still there at its end: of all
/// variables but those that `stays` tells.
fn first_values(f: &Function, pre: &Block, stays: &dyn Fn(Var) -> bool) -> Vec<usize> {
    let mut found = Vec::new();
    // (A handler sees what was set before a failure.)
    let fails = |i: &Inst| pre.handler.is_some() && i.effects(f).may_fail;
    let from = pre.insts.iter().rposition(fails).map_or(0, |i| i + 1);
    for (i, inst) in pre.insts.iter().enumerate().skip(from) {
        let (Inst::Const { dst, .. } | Inst::Copy { dst, .. }) = *inst else {
            continue;
        };
        let mut last = !stays(dst);
        for after in &pre.insts[i + 1..] {
            last &= after.def() != Some(dst);
            after.uses(|v| last &= v != dst);
            inst.uses(|v| last &= after.def() != Some(v));
        }
        if last {
            found.push(i);
        }
    }
    found
}
