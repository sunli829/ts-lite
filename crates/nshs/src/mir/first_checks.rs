//! Checks a loop needs to do once.
//!
//! `for (...) t += x.m(i)` checks in every round that `x` is not `undefined`,
//! though the first round has found out. The check cannot go ahead of the
//! loop, which may run no round. What the loop does without `x` can: nothing
//! when its test fails, and otherwise the check, which throws.
//!
//! ```text
//! pre:  a = x or zeros; f = a.f          pre:  if (x is missing) cold else warm
//!       i = 0; jump head                 cold: i = 0; if (i < n) none else exit
//! head: if (i < n) body else exit        none: check x
//! body: check x; t += f + i; ...         warm: f = x.f; i = 0; jump head
//! ```
//!
//! The check in the loop is then of a value known to be there, and goes
//! ([`crate::mir::insert_null_checks`]). Only for checks that come before
//! anything the program could notice in every round, of variables that the
//! loop does not assign and whose reads have moved out of it
//! ([`crate::mir::hoist_loop_invariants`]).

use crate::{
    diagnostics::map::{HashMap, HashSet},
    mir::{
        cfg::{def_counts, dominators, goes_back, preds, Preds},
        licm::loop_body,
        Block, BlockId, CmpOp, Const, ConvOp, Function, Inst, MTy, SourceLoc, Terminator, TypeTest,
        Var,
    },
};

/// The most instructions of a loop's test.
const TEST: usize = 6;

/// The most loops of a function.
const LOOPS: usize = 16;

/// Moves the checks of `f`.
pub(crate) fn check_before_loops(f: &mut Function) {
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
    if objects.is_empty() || !goes_back(f) {
        return;
    }
    // The loops, and what is known to be there in each.
    let mut done: Vec<(HashSet<usize>, Var)> = Vec::new();
    for _ in 0..LOOPS {
        if !check_before_loop(f, &objects, &mut done) {
            break;
        }
    }
}

struct Loop {
    body: HashSet<usize>,
    pre: usize,
    head: usize,
    first: BlockId,
    exit: BlockId,
}

/// Moves the checks of one loop, an outer one before those in it.
fn check_before_loop(
    f: &mut Function,
    objects: &HashSet<Var>,
    done: &mut Vec<(HashSet<usize>, Var)>,
) -> bool {
    let preds = preds(f, true);
    let dom = dominators(f.blocks.len(), &preds);
    let mut loops: Vec<Loop> = (0..f.blocks.len())
        .filter_map(|head| loop_at(f, &preds, &|a, b| dom.dominates(a, b), head))
        .collect();
    loops.sort_by_key(|l| std::cmp::Reverse(l.body.len()));
    let defs = def_counts(f);
    for l in loops {
        let mut assigned: HashSet<Var> = HashSet::default();
        for &b in &l.body {
            let block = &f.blocks[b];
            assigned.extend(block.insts.iter().filter_map(Inst::def));
            assigned.extend(block.handler.map(|(_, v)| v));
        }
        let known = |v: Var| {
            let there = |(body, of): &(HashSet<usize>, Var)| *of == v && body.contains(&l.head);
            done.iter().any(there)
        };
        let mut checks: Vec<(Inst, SourceLoc, Var)> = Vec::new();
        for (b, i) in first_checks(f, &preds, &defs, &l) {
            let inst = &f.blocks[b].insts[i];
            let Inst::CheckNonNull { src, .. } = *inst else {
                break;
            };
            let mut same = true;
            inst.uses(|v| same &= !assigned.contains(&v));
            if !same {
                break;
            }
            if f.vars[src.0 as usize].is_ref() && checks.iter().all(|c| c.2 != src) {
                checks.push((inst.clone(), f.blocks[b].loc_at(i), src));
            }
        }
        // (All up to the last that is worth it: they throw in their order.)
        let worth = |c: &(Inst, SourceLoc, Var)| objects.contains(&c.2) && !known(c.2);
        let Some(last) = checks.iter().rposition(worth) else {
            continue;
        };
        checks.truncate(last + 1);
        checks.retain(|c| !known(c.2));
        if move_checks(f, &l, &defs, &mut checks) {
            done.extend(checks.iter().map(|c| (l.body.clone(), c.2)));
            return true;
        }
    }
    false
}

/// The loop with the test `head`, if it has one way in and one way back, calls
/// no code and starts its rounds in a block of their own.
fn loop_at(
    f: &Function,
    preds: &Preds,
    dominates: &dyn Fn(usize, usize) -> bool,
    head: usize,
) -> Option<Loop> {
    let Terminator::Branch { then, else_, .. } = f.blocks[head].term else {
        return None;
    };
    let &[a, b] = &preds[head] else {
        return None;
    };
    let (pre, latch) = match (dominates(head, a), dominates(head, b)) {
        (false, true) => (a, b),
        (true, false) => (b, a),
        _ => return None,
    };
    let to_head = Terminator::Jump(BlockId(head as u32));
    if f.blocks[pre].term != to_head || f.blocks[head].insts.len() > TEST {
        return None;
    }
    let body = loop_body(head, &[latch], preds);
    let inside = |b: BlockId| body.contains(&(b.0 as usize));
    let (first, exit) = match (inside(then), inside(else_)) {
        (true, false) => (then, else_),
        (false, true) => (else_, then),
        _ => return None,
    };
    let handler = f.blocks[head].handler;
    if f.blocks[pre].handler != handler || f.blocks[first.0 as usize].handler != handler {
        return None;
    }
    let insts = || body.iter().flat_map(|&b| &f.blocks[b].insts);
    if preds[first.0 as usize] != [head] || insts().any(|i| i.effects(f).calls) {
        return None;
    }
    Some(Loop {
        body,
        pre,
        head,
        first,
        exit,
    })
}

/// Whether moved.
fn move_checks(
    f: &mut Function,
    l: &Loop,
    defs: &[u32],
    checks: &mut Vec<(Inst, SourceLoc, Var)>,
) -> bool {
    let once = |v: Var| defs.get(v.0 as usize) == Some(&1);
    // (An object read from another is not there yet where that is tested.)
    let mut safe: HashSet<Var> = HashSet::default();
    for inst in &f.blocks[l.pre].insts {
        let mut uses = matches!(
            inst,
            Inst::Convert {
                op: ConvOp::NullSafeAddr,
                ..
            }
        );
        inst.uses(|v| uses |= safe.contains(&v));
        safe.extend(inst.def().filter(|_| uses));
    }
    let ready = checks.iter().take_while(|(check, ..)| {
        let mut ready = true;
        check.uses(|v| ready &= !safe.contains(&v));
        ready
    });
    let ready = ready.count();
    checks.truncate(ready);
    if checks.is_empty() {
        return false;
    }
    let of = |v: Var| checks.iter().any(|c| c.2 == v);
    // What `pre` reads of the objects comes after the tests, as does what it
    // sets for the loop (where the passes that look at the counter expect it).
    let insts = &f.blocks[l.pre].insts;
    let mut late = vec![false; insts.len()];
    let mut read: HashSet<Var> = HashSet::default();
    for (i, inst) in insts.iter().enumerate() {
        let safe = matches!(inst, Inst::Convert { op: ConvOp::NullSafeAddr, src, .. } if of(*src));
        let mut uses = safe;
        inst.uses(|v| uses |= read.contains(&v));
        if uses {
            let Some(d) = inst.def().filter(|d| once(*d) && unnoticed(f, inst)) else {
                return false;
            };
            read.insert(d);
            late[i] = true;
        }
    }
    let reads = late.iter().position(|l| *l).unwrap_or(insts.len());
    if !insts[reads..].iter().all(|i| unnoticed(f, i)) {
        return false;
    }
    let mut first_values = Vec::new();
    for (i, inst) in insts.iter().enumerate() {
        let (Inst::Const { dst, .. } | Inst::Copy { dst, .. }) = *inst else {
            continue;
        };
        if once(dst) || late[i] || of(dst) {
            continue;
        }
        let mut last = true;
        for after in &insts[i + 1..] {
            last &= after.def() != Some(dst);
            after.uses(|v| last &= v != dst);
            inst.uses(|v| last &= after.def() != Some(v));
        }
        if last {
            late[i] = true;
            first_values.push(i);
        }
    }
    // The test, for when there is no object: it reads nothing of one.
    let (mut reads_object, mut noticed) = (false, false);
    for inst in &f.blocks[l.head].insts {
        inst.uses(|v| reads_object |= read.contains(&v));
        noticed |= !unnoticed(f, inst);
        noticed |= matches!(inst, Inst::FieldGet { .. } | Inst::ArrayLen { .. });
    }
    if reads_object || noticed {
        return false;
    }
    // (What only the test sets is set by this one under another name, as
    // variables set once stay so.)
    let head_only: HashSet<Var> = (f.blocks[l.head].insts.iter())
        .filter_map(Inst::def)
        .filter(|d| once(*d))
        .collect();
    let mut outside = false;
    for (b, block) in f.blocks.iter().enumerate() {
        if !l.body.contains(&b) && b != l.pre {
            let mut used = |v| outside |= head_only.contains(&v) || read.contains(&v);
            block.insts.iter().for_each(|i| i.uses(&mut used));
            block.term.uses(&mut used);
        }
    }
    if outside {
        return false;
    }

    // (A handler could read what the test assigns.)
    let sets = f.blocks[l.head].insts.iter().filter_map(Inst::def);
    let unseen = f.blocks[l.head].handler.is_none() || { sets }.all(once);
    let always = unseen && first_test(f, defs, l.pre, l.head) == Some(l.first);
    let (handler, loc) = (f.blocks[l.pre].handler, f.blocks[l.pre].term_loc);
    let empty = |term: Terminator| {
        let mut block = Block::empty(term, loc);
        block.handler = handler;
        block
    };
    let old = std::mem::replace(&mut f.blocks[l.pre], empty(Terminator::Unreachable));
    let mut warm = empty(old.term.clone());
    // (Read from the object itself: it is there.)
    let mut objects: HashMap<Var, Var> = HashMap::default();
    for (i, inst) in old.insts.iter().enumerate() {
        let loc = old.loc_at(i);
        match *inst {
            _ if !late[i] => f.blocks[l.pre].push(inst.clone(), loc),
            Inst::Convert {
                dst,
                op: ConvOp::NullSafeAddr,
                src,
            } if of(src) => {
                objects.insert(dst, src);
            }
            _ => {
                let mut inst = inst.clone();
                inst.uses_mut(|v| *v = objects.get(v).copied().unwrap_or(*v));
                warm.push(inst, loc);
            }
        }
    }
    for &b in &l.body {
        for inst in &mut f.blocks[b].insts {
            inst.uses_mut(|v| *v = objects.get(v).copied().unwrap_or(*v));
        }
    }
    if always {
        let pre = &mut f.blocks[l.pre];
        let (values, reads): (Vec<usize>, Vec<usize>) =
            (0..warm.insts.len()).partition(|&i| warm.insts[i].def().is_some_and(|d| !once(d)));
        for i in values {
            pre.push(warm.insts[i].clone(), warm.loc_at(i));
        }
        for (check, loc, _) in checks.iter() {
            pre.push(check.clone(), *loc);
        }
        for i in reads {
            pre.push(warm.insts[i].clone(), warm.loc_at(i));
        }
        pre.term = warm.term;
        return true;
    }

    let add = |f: &mut Function, block: Block| {
        f.blocks.push(block);
        BlockId(f.blocks.len() as u32 - 1)
    };
    let warm = add(f, warm);
    // Without one of the objects.
    let mut none = Block::empty(Terminator::Unreachable, loc);
    none.handler = f.blocks[l.first.0 as usize].handler;
    for (check, loc, _) in checks.iter() {
        none.push(check.clone(), *loc);
    }
    let none = add(f, none);
    let test = f.blocks[l.head].clone();
    let mut cold = empty(Terminator::Unreachable);
    cold.handler = test.handler;
    for &i in &first_values {
        cold.push(old.insts[i].clone(), old.loc_at(i));
    }
    let mut names: HashMap<Var, Var> = HashMap::default();
    for (i, inst) in test.insts.iter().enumerate() {
        let mut inst = inst.clone();
        inst.uses_mut(|v| *v = names.get(v).copied().unwrap_or(*v));
        if let Some(d) = inst.def_mut().filter(|d| head_only.contains(d)) {
            let new = f.new_var(f.vars[d.0 as usize]);
            names.insert(*d, new);
            *d = new;
        }
        cold.push(inst, test.loc_at(i));
    }
    cold.term = test.term.clone();
    cold.term
        .uses_mut(|v| *v = names.get(v).copied().unwrap_or(*v));
    let other = |t: BlockId| if t == l.first { none } else { l.exit };
    if let Terminator::Branch { then, else_, .. } = &mut cold.term {
        (*then, *else_) = (other(*then), other(*else_));
    }
    let cold = add(f, cold);
    // (The loop keeps a way out of its own, where its counter is converted.)
    let mut out = Block::empty(Terminator::Jump(l.exit), test.term_loc);
    out.handler = test.handler;
    let out = add(f, out);
    if let Terminator::Branch { then, else_, .. } = &mut f.blocks[l.head].term {
        for t in [then, else_] {
            if *t == l.exit {
                *t = out;
            }
        }
    }
    // The tests.
    let mut at = l.pre;
    for (k, &(_, _, object)) in checks.iter().enumerate() {
        let missing = f.new_var(MTy::Bool);
        let test = Inst::TypeTest {
            dst: missing,
            src: object,
            test: TypeTest::Nullish,
        };
        f.blocks[at].push(test, loc);
        let next = if k + 1 == checks.len() {
            warm
        } else {
            add(f, empty(Terminator::Unreachable))
        };
        f.blocks[at].term = Terminator::Branch {
            cond: missing,
            then: cold,
            else_: next,
        };
        at = next.0 as usize;
    }
    true
}

/// The checks the rounds of `l` start with, with nothing before them that the
/// program could notice: their blocks and where they are there. Goes on to the
/// only block after one when it is entered only from there, and into a loop
/// that runs at least once.
fn first_checks(f: &Function, preds: &Preds, defs: &[u32], l: &Loop) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut b = l.first.0 as usize;
    let handler = f.blocks[b].handler;
    for _ in 0..8 {
        for (i, inst) in f.blocks[b].insts.iter().enumerate() {
            if matches!(inst, Inst::CheckNonNull { .. }) {
                found.push((b, i));
            } else if handler.is_some() || !unnoticed(f, inst) {
                // (A handler could read what was assigned.)
                return found;
            }
        }
        let next = match f.blocks[b].term {
            Terminator::Jump(to) => {
                let to = to.0 as usize;
                match f.blocks[to].term {
                    // (Its way back is the other one that leads to it.)
                    Terminator::Branch { .. } if preds[to].len() == 2 => {
                        let test = &f.blocks[to];
                        if !test.insts.iter().all(|i| unnoticed(f, i)) || test.handler != handler {
                            return found;
                        }
                        match first_test(f, defs, b, to) {
                            Some(first) => first.0 as usize,
                            None => return found,
                        }
                    }
                    _ => to,
                }
            }
            _ => return found,
        };
        if preds[next].len() != 1 || f.blocks[next].handler != handler || !l.body.contains(&next) {
            return found;
        }
        b = next;
    }
    found
}

/// Whether `inst` only sets its variable, and cannot fail (but for its object
/// being missing, which has a check of its own before it).
fn unnoticed(f: &Function, inst: &Inst) -> bool {
    match inst {
        Inst::FieldGet { .. } | Inst::ArrayLen { .. } => true,
        Inst::ArrayPop { .. } | Inst::DictDelete { .. } => false,
        _ => {
            let e = inst.effects(f);
            inst.def().is_some() && !(e.calls || e.may_fail || e.allocates || e.writes_fields)
        }
    }
}

/// Where the test `head` goes when it is entered from `from`, if it compares
/// constants.
fn first_test(f: &Function, defs: &[u32], from: usize, head: usize) -> Option<BlockId> {
    let Terminator::Branch { cond, then, else_ } = f.blocks[head].term else {
        return None;
    };
    let near = || f.blocks[from].insts.iter().chain(&f.blocks[head].insts);
    let value = |v: Var| {
        let set = near().rev().find(|i| i.def() == Some(v)).or_else(|| {
            let once = defs.get(v.0 as usize) == Some(&1);
            let mut all = f.blocks.iter().flat_map(|b| &b.insts);
            once.then(|| all.find(|i| i.def() == Some(v))).flatten()
        });
        match set? {
            Inst::Const { value, .. } => match *value {
                Const::F64(x) => Some(x),
                Const::I32(x) => Some(f64::from(x)),
                _ => None,
            },
            _ => None,
        }
    };
    let mut test = f.blocks[head].insts.iter().rev();
    let &Inst::Compare { op, lhs, rhs, .. } = test.find(|i| i.def() == Some(cond))? else {
        return None;
    };
    let (a, b) = (value(lhs)?, value(rhs)?);
    let goes_on = match op {
        CmpOp::Lt => a < b,
        CmpOp::Le => a <= b,
        CmpOp::Gt => a > b,
        CmpOp::Ge => a >= b,
        CmpOp::Eq => a == b,
        CmpOp::Ne => a != b,
    };
    Some(if goes_on { then } else { else_ })
}
