//! Bounds-check elimination (M5.10).
//!
//! Proves `0 <= index < array.length` by forward dataflow over the MIR CFG
//! (with an inductive fixpoint for `ArraySet` so in-bounds writes inside loops
//! do not spuriously invalidate array lengths). Proven `ArrayGet` and
//! `ArraySet` instructions get `checked = false`, which lets the JIT emit
//! direct loads/stores without bounds checks or `ArraySetSlow` branches (also
//! allowing functions whose only potential allocations were `ArraySet` to
//! qualify as leaf functions) and lets the interpreter use unchecked array ops.

use crate::{
    diagnostics::map::{HashMap, HashSet},
    mir::{
        par,
        small::{SmallMap, SmallSet},
        BinOp, CmpOp, Const, ConvOp, Function, Inst, MTy, Program, Terminator, Var,
    },
};

/// Eliminates provably redundant array bounds checks across `prog` (dataflow
/// only, without cloning/versioning counted loops — safe to run before
/// inlining).
pub fn eliminate_bounds_checks_dataflow(prog: &mut Program) {
    par::map_mut_with(&mut prog.funcs, Scratch::default, |s, _, f| {
        eliminate_in_func(f, false, s);
    });
}

/// Eliminates provably redundant array bounds checks across `prog`, including
/// preheader bounds-check versioning for counted `i32` loops.
pub fn eliminate_bounds_checks(prog: &mut Program) {
    par::map_mut_with(&mut prog.funcs, Scratch::default, |s, _, f| {
        eliminate_in_func(f, true, s);
    });
}

#[derive(Debug, Default)]
struct Facts {
    /// Variables proven to be `>= 0` and, for `F64`, whole numbers (or
    /// infinite): an index of another number is that of no element.
    non_neg: SmallSet<Var>,
    /// Pairs `(v, arr)` proven `v < arr.length` (signed `I32` or `F64`).
    lt_len: SmallSet<(Var, Var)>,
    /// Pairs `(v, arr)` proven `v <= arr.length` (signed `I32` or `F64`).
    le_len: SmallSet<(Var, Var)>,
    /// Known non-negative `I32` constants (used to bound small positive steps).
    const_i32: SmallMap<Var, i32>,
    /// `(cond_var) -> (op, ty, lhs, rhs)` for a comparison defined in this
    /// block (used at `Terminator::Branch` to refine successor facts).
    cmps: SmallMap<Var, (CmpOp, MTy, Var, Var)>,
}

/// Gives `to`, which is in none of `pairs`, those of `from`.
fn copy_pairs(pairs: &mut SmallSet<(Var, Var)>, to: Var, from: Var) {
    pairs.derive(|(x, a)| match (x == from, a == from) {
        (true, _) => Some((to, a)),
        (_, true) => Some((x, to)),
        _ => None,
    });
}

/// Pairs `to` with the arrays `from` is paired with too.
fn copy_arrays(pairs: &mut SmallSet<(Var, Var)>, to: Var, from: Var) {
    pairs.derive(|(x, a)| (x == from).then_some((to, a)));
}

impl Facts {
    fn clear(&mut self) {
        self.non_neg.clear();
        self.const_i32.clear();
        self.invalidate_lengths();
        self.cmps.clear();
    }

    /// Becomes a copy of `other`, in the memory this has.
    fn copy_from(&mut self, other: &Facts) {
        self.non_neg.copy_from(&other.non_neg);
        self.lt_len.copy_from(&other.lt_len);
        self.le_len.copy_from(&other.le_len);
        self.const_i32.copy_from(&other.const_i32);
        self.cmps.copy_from(&other.cmps);
    }

    fn kill_var(&mut self, v: Var) {
        self.non_neg.remove(v);
        self.const_i32.remove(v);
        self.lt_len.retain(|(x, a)| x != v && a != v);
        self.le_len.retain(|(x, a)| x != v && a != v);
        self.cmps.retain(|c, (_, _, l, r)| ![c, l, r].contains(&v));
    }

    fn invalidate_lengths(&mut self) {
        self.lt_len.clear();
        self.le_len.clear();
    }

    fn copy_var(&mut self, dst: Var, src: Var) {
        if dst == src {
            return;
        }
        self.kill_var(dst);
        if self.non_neg.contains(src) {
            self.non_neg.insert(dst);
        }
        if let Some(k) = self.const_i32.get(src) {
            self.const_i32.insert(dst, k);
        }
        copy_pairs(&mut self.lt_len, dst, src);
        copy_pairs(&mut self.le_len, dst, src);
    }

    fn is_in_bounds(&self, array: Var, index: Var) -> bool {
        self.non_neg.contains(index) && self.lt_len.contains((index, array))
    }

    fn bounded_non_neg_i32(&self, v: Var) -> bool {
        if let Some(k) = self.const_i32.get(v) {
            return (0..=1024).contains(&k);
        }
        self.non_neg.contains(v) && self.lt_len.iter().any(|(x, _)| x == v)
    }

    fn intersect(&mut self, other: &Facts) -> bool {
        let mut changed = self.non_neg.keep_shared(&other.non_neg);
        changed |= (self.const_i32).retain(|k, v| other.const_i32.get(k) == Some(v));
        changed |= self.lt_len.keep_shared(&other.lt_len);
        changed |= self.le_len.keep_shared(&other.le_len);
        changed |= !self.cmps.is_empty();
        self.cmps.clear();
        changed
    }

    fn apply_inst(
        &mut self,
        bi: usize,
        ii: usize,
        inst: &Inst,
        assumed_in_bounds_sets: &SmallSet<(usize, usize)>,
    ) {
        match *inst {
            Inst::Const { dst, value } => {
                self.kill_var(dst);
                match value {
                    Const::I32(k) if k >= 0 => {
                        self.non_neg.insert(dst);
                        self.const_i32.insert(dst, k);
                    }
                    Const::F64(x) if x >= 0.0 && x.is_finite() && x.fract() == 0.0 => {
                        self.non_neg.insert(dst);
                    }
                    _ => {}
                }
            }
            Inst::Copy { dst, src } => {
                self.copy_var(dst, src);
            }
            Inst::ArrayLen { dst, array } => {
                self.kill_var(dst);
                self.non_neg.insert(dst);
                self.le_len.insert((dst, array));
            }
            Inst::StrLen { dst, .. } => {
                self.kill_var(dst);
                self.non_neg.insert(dst);
            }
            Inst::Convert { dst, op, src } => {
                // `I32 -> F64` preserves exact value for array lengths and
                // non-negative `i32` indices.
                let preserve = op == ConvOp::I32ToF64;
                if preserve {
                    self.copy_var(dst, src);
                } else {
                    self.kill_var(dst);
                }
            }
            Inst::ToIndex { dst, src } => {
                // `dst` is `src`, or -1 when that is not a possible index: it
                // is below what `src` is below. It is not negative when `src`
                // is a whole number that is small enough (below a length).
                self.kill_var(dst);
                let mut pairs = self.lt_len.iter().chain(self.le_len.iter());
                if self.non_neg.contains(src) && pairs.any(|(x, _)| x == src) {
                    self.non_neg.insert(dst);
                }
                copy_arrays(&mut self.lt_len, dst, src);
                copy_arrays(&mut self.le_len, dst, src);
            }
            Inst::Binary {
                dst,
                op: BinOp::Add,
                ty: MTy::I32,
                lhs,
                rhs,
            } => {
                // Array lengths are at most `2^30`
                // (`crate::runtime::MAX_ARRAY_LENGTH`), so adding two
                // non-negative values each `< arr.len` (or `<= 1024`) cannot
                // overflow `i32::MAX`.
                let safe_nn = self.bounded_non_neg_i32(lhs) && self.bounded_non_neg_i32(rhs);
                let const_sum = match (self.const_i32.get(lhs), self.const_i32.get(rhs)) {
                    (Some(a), Some(b)) => a.checked_add(b).filter(|&s| s >= 0),
                    _ => None,
                };
                self.kill_var(dst);
                if safe_nn || const_sum.is_some() {
                    self.non_neg.insert(dst);
                }
                if let Some(k) = const_sum {
                    self.const_i32.insert(dst, k);
                }
            }
            Inst::Binary {
                dst,
                op: BinOp::Add,
                ty: MTy::F64,
                lhs,
                rhs,
            } => {
                let nn = self.non_neg.contains(lhs) && self.non_neg.contains(rhs);
                self.kill_var(dst);
                if nn {
                    self.non_neg.insert(dst);
                }
            }
            Inst::Compare {
                dst,
                op,
                ty,
                lhs,
                rhs,
            } => {
                self.kill_var(dst);
                self.non_neg.insert(dst);
                if matches!(ty, MTy::I32 | MTy::F64) {
                    self.cmps.insert(dst, (op, ty, lhs, rhs));
                }
            }
            Inst::ArrayGet { dst, .. } => {
                self.kill_var(dst);
                let valid = inst.valid_index();
                if let Some((array, index)) = valid.filter(|&(a, i)| dst != a && dst != i) {
                    self.non_neg.insert(index);
                    self.lt_len.insert((index, array));
                    self.le_len.insert((index, array));
                }
            }
            Inst::ArraySet { .. } => {
                if !assumed_in_bounds_sets.contains((bi, ii)) {
                    self.invalidate_lengths();
                }
            }
            Inst::ArrayPush { dst, .. } => {
                if let Some(d) = dst {
                    self.kill_var(d);
                    self.non_neg.insert(d);
                }
                self.invalidate_lengths();
            }
            Inst::ArrayPop { dst, .. } => {
                self.kill_var(dst);
                self.invalidate_lengths();
            }
            Inst::Call { dst, .. }
            | Inst::CallHost { dst, .. }
            | Inst::CallVirtual { dst, .. }
            | Inst::CallIface { dst, .. }
            | Inst::CallClosure { dst, .. }
            | Inst::Intrinsic { dst, .. } => {
                if let Some(d) = dst {
                    self.kill_var(d);
                }
                self.invalidate_lengths();
            }
            Inst::DynCall { dst, .. } => {
                self.kill_var(dst);
                self.invalidate_lengths();
            }
            _ => {
                if let Some(d) = inst.def() {
                    self.kill_var(d);
                }
                // (Such as reading a property through an accessor.)
                if inst.may_call() {
                    self.invalidate_lengths();
                }
            }
        }
    }

    /// What is known besides where the branch on `cond` is taken (or is not).
    fn refine_branch(&mut self, cond: Var, taken: bool) {
        let Some((op, ty, lhs, rhs)) = self.cmps.get(cond) else {
            return;
        };
        let eff = if taken {
            op
        } else {
            match op {
                CmpOp::Lt => CmpOp::Ge,
                CmpOp::Le => CmpOp::Gt,
                CmpOp::Gt => CmpOp::Le,
                CmpOp::Ge => CmpOp::Lt,
                CmpOp::Eq => CmpOp::Ne,
                CmpOp::Ne => CmpOp::Eq,
            }
        };
        // Normalize `Gt`/`Ge` by swapping operands.
        let (norm_op, a, b) = match eff {
            CmpOp::Gt => (CmpOp::Lt, rhs, lhs),
            CmpOp::Ge => (CmpOp::Le, rhs, lhs),
            other => (other, lhs, rhs),
        };
        match norm_op {
            // `a < b`
            CmpOp::Lt => {
                // If `b <= arr.len`, then `a < arr.len`.
                for (_, arr) in self.le_len.iter().filter(|p| p.0 == b) {
                    self.lt_len.insert((a, arr));
                }
                copy_arrays(&mut self.le_len, a, b);
                // If `a >= 0`, then `b >= 0` (in fact `> 0`; but an `F64` may
                // be no whole number).
                if ty == MTy::I32 && self.non_neg.contains(a) {
                    self.non_neg.insert(b);
                }
            }
            // `a <= b`
            CmpOp::Le => {
                // If `b <= arr.len`, then `a <= arr.len`; if `b < arr.len`, `a
                // < arr.len`.
                copy_arrays(&mut self.le_len, a, b);
                copy_arrays(&mut self.lt_len, a, b);
                if ty == MTy::I32 && self.non_neg.contains(a) {
                    self.non_neg.insert(b);
                }
            }
            _ => {}
        }
    }
}

/// The instructions of a function that change what is known of the indices
/// and the lengths of its arrays: in most functions few do.
struct Steps {
    /// Where those of each block start in `list`.
    starts: Vec<u32>,
    /// By block, where they are in it.
    list: Vec<u32>,
}

impl Steps {
    fn of(f: &Function) -> Self {
        let used = decisive(f);
        let used = |v: Var| used[v.0 as usize];
        let mut steps = Self {
            starts: vec![0],
            list: Vec::new(),
        };
        for b in &f.blocks {
            let its = b.insts.iter().enumerate().filter(|(_, inst)| {
                inst.def().is_some_and(used)
                    || inst.may_call()
                    || matches!(
                        inst,
                        Inst::ArrayGet { .. }
                            | Inst::ArraySet { .. }
                            | Inst::ArrayPush { .. }
                            | Inst::ArrayPop { .. }
                            | Inst::Call { .. }
                            | Inst::CallHost { .. }
                            | Inst::CallVirtual { .. }
                            | Inst::CallIface { .. }
                            | Inst::CallClosure { .. }
                            | Inst::Intrinsic { .. }
                            | Inst::DynCall { .. }
                    )
            });
            steps.list.extend(its.map(|(i, _)| i as u32));
            steps.starts.push(steps.list.len() as u32);
        }
        steps
    }

    /// Those of block `block`, with where they are.
    fn in_block<'a>(
        &'a self,
        f: &'a Function,
        block: usize,
    ) -> impl Iterator<Item = (usize, &'a Inst)> {
        let range = self.starts[block] as usize..self.starts[block + 1] as usize;
        let insts = &f.blocks[block].insts;
        (self.list[range].iter()).map(|&i| (i as usize, &insts[i as usize]))
    }
}

/// The variables [`Facts`] of which may decide whether an index is in
/// bounds: the indices, the arrays, and those they are made of or compared
/// with.
fn decisive(f: &Function) -> Vec<bool> {
    let mut used = vec![false; f.vars.len()];
    loop {
        let mut changed = false;
        let mut mark = |used: &mut Vec<bool>, v: Var| {
            changed |= !std::mem::replace(&mut used[v.0 as usize], true);
        };
        for inst in f.blocks.iter().rev().flat_map(|b| b.insts.iter().rev()) {
            match *inst {
                Inst::ArrayGet { array, index, .. } | Inst::ArraySet { array, index, .. } => {
                    mark(&mut used, array);
                    mark(&mut used, index);
                }
                Inst::Copy { dst, src }
                | Inst::Convert { dst, src, .. }
                | Inst::ToIndex { dst, src }
                | Inst::ArrayLen { dst, array: src }
                    if used[dst.0 as usize] =>
                {
                    mark(&mut used, src);
                }
                Inst::Binary { dst, lhs, rhs, .. } if used[dst.0 as usize] => {
                    mark(&mut used, lhs);
                    mark(&mut used, rhs);
                }
                Inst::Compare { dst, lhs, rhs, .. }
                    if [dst, lhs, rhs].iter().any(|v| used[v.0 as usize]) =>
                {
                    for v in [dst, lhs, rhs] {
                        mark(&mut used, v);
                    }
                }
                _ => {}
            }
        }
        if !changed {
            return used;
        }
    }
}

/// What is known where the blocks of a function start.
#[derive(Default)]
struct Starts {
    /// By block, if it is reached. (Those of an earlier function are written
    /// over.)
    facts: Vec<Facts>,
    reached: Vec<bool>,
    /// The blocks whose facts have changed since they were looked at.
    todo: Vec<bool>,
}

impl Starts {
    /// Those of a function of `blocks` blocks: nothing is known in the first,
    /// and no other is reached yet.
    fn reset(&mut self, blocks: usize) {
        if self.facts.len() < blocks {
            self.facts.resize_with(blocks, Facts::default);
        }
        self.reached.clear();
        self.reached.resize(blocks, false);
        self.todo.clear();
        self.todo.resize(blocks, true);
        self.facts[0].clear();
        self.reached[0] = true;
    }

    /// `facts` hold where block `target` is entered from somewhere. Returns
    /// whether that changes what is known there.
    fn enter(&mut self, target: usize, facts: &Facts) -> bool {
        let known = &mut self.facts[target];
        let changed = if std::mem::replace(&mut self.reached[target], true) {
            known.intersect(facts)
        } else {
            known.copy_from(facts);
            true
        };
        self.todo[target] |= changed;
        changed
    }
}

/// Memory used for one function after another.
#[derive(Default)]
struct Scratch {
    starts: Starts,
    /// What is known at the instruction looked at, and where a branch is
    /// taken.
    cur: Facts,
    taken: Facts,
}

/// Finds what is known where each block of `f` starts (`s.starts`).
fn run_dataflow(
    f: &Function,
    steps: &Steps,
    assumed_in_bounds_sets: &SmallSet<(usize, usize)>,
    s: &mut Scratch,
) {
    let Scratch { starts, cur, taken } = s;
    starts.reset(f.blocks.len());

    loop {
        let mut changed = false;
        for (bi, block) in f.blocks.iter().enumerate() {
            if !std::mem::take(&mut starts.todo[bi]) || !starts.reached[bi] {
                continue;
            }
            cur.copy_from(&starts.facts[bi]);
            for (ii, inst) in steps.in_block(f, bi) {
                cur.apply_inst(bi, ii, inst, assumed_in_bounds_sets);
            }
            match block.term {
                Terminator::Jump(t) => {
                    cur.cmps.clear();
                    changed |= starts.enter(t.0 as usize, cur);
                }
                Terminator::Branch { cond, then, else_ } => {
                    taken.copy_from(cur);
                    taken.refine_branch(cond, true);
                    cur.refine_branch(cond, false);
                    changed |= starts.enter(then.0 as usize, taken);
                    changed |= starts.enter(else_.0 as usize, cur);
                }
                _ => {}
            }
            // Conservatively, exception handler entry has no inherited
            // array-length facts unless already reachable through normal
            // control flow.
            if let Some((h, _)) = block.handler {
                changed |= starts.enter(h.0 as usize, &Facts::default());
            }
        }
        if !changed {
            break;
        }
    }
}

fn eliminate_in_func(f: &mut Function, version_loops: bool, s: &mut Scratch) {
    let has_array_op = f.blocks.iter().any(|b| {
        b.insts
            .iter()
            .any(|i| matches!(i, Inst::ArrayGet { .. } | Inst::ArraySet { .. }))
    });
    if !has_array_op {
        return;
    }

    // Inductive fixpoint: start assuming every `ArraySet` stays in bounds
    // (does not resize), run dataflow, and drop any `ArraySet` not proven
    // in-bounds until every assumed `ArraySet` is verified.
    let blocks = f.blocks.iter().enumerate();
    let mut assumed_sets: SmallSet<(usize, usize)> = blocks
        .flat_map(|(bi, b)| {
            let sets = b.insts.iter().enumerate();
            let sets = sets.filter(|(_, i)| matches!(i, Inst::ArraySet { .. }));
            sets.map(move |(ii, _)| (bi, ii))
        })
        .collect();

    let steps = Steps::of(f);
    let mut to_remove = Vec::new();
    loop {
        run_dataflow(f, &steps, &assumed_sets, s);
        let mut sets = assumed_sets.iter().peekable();
        while let Some((bi, mut last)) = sets.next() {
            while let Some((_, ii)) = sets.next_if(|s| s.0 == bi) {
                last = ii;
            }
            if !s.starts.reached[bi] {
                continue;
            }
            s.cur.copy_from(&s.starts.facts[bi]);
            for (k, inst) in steps.in_block(f, bi).take_while(|s| s.0 <= last) {
                if let Inst::ArraySet { array, index, .. } = *inst {
                    if assumed_sets.contains((bi, k)) && !s.cur.is_in_bounds(array, index) {
                        to_remove.push((bi, k));
                    }
                }
                s.cur.apply_inst(bi, k, inst, &assumed_sets);
            }
        }
        if to_remove.is_empty() {
            break;
        }
        for set in to_remove.drain(..) {
            assumed_sets.remove(set);
        }
    }

    // Apply proven bounds-check eliminations.
    let mut proven = Vec::new();
    for bi in 0..f.blocks.len() {
        if !s.starts.reached[bi] {
            continue;
        }
        let cur = &mut s.cur;
        cur.copy_from(&s.starts.facts[bi]);
        for (ii, inst) in steps.in_block(f, bi) {
            let known = match *inst {
                Inst::ArrayGet { array, index, .. } if cur.is_in_bounds(array, index) => {
                    // (For what is compared with it: an unchecked read is
                    // one of a valid index.)
                    cur.le_len.insert((index, array));
                    true
                }
                Inst::ArraySet { array, index, .. } => {
                    assumed_sets.contains((bi, ii)) && cur.is_in_bounds(array, index)
                }
                _ => false,
            };
            if known {
                proven.push((bi, ii));
            }
            cur.apply_inst(bi, ii, inst, &assumed_sets);
        }
    }
    for (bi, ii) in proven {
        if let Inst::ArrayGet { checked, .. } | Inst::ArraySet { checked, .. } =
            &mut f.blocks[bi].insts[ii]
        {
            *checked = false;
        }
    }

    // Hoist remaining checked array accesses out of simple counted `i32` loops
    // via preheader bounds-check versioning (fast unchecked loop + checked
    // fallback).
    if version_loops {
        version_counted_loops(f);
    }
}

/// Identifies simple canonical counted `i32` loops of the shape:
/// ```text
/// pre -> head: if (idx <= limit | idx < limit) body else exit
/// body: ... arr[idx] ... -> cont
/// cont: idx = idx + step -> head
/// ```
/// and inserts a preheader guard verifying `idx >= 0 && step > 0 &&
/// limit <= i32::MAX - step && limit < arr.length` (or `<=` for `<`). When
/// the guard holds, execution takes a cloned unchecked fast loop where all
/// `arr[idx]` accesses have `checked = false`.
fn version_counted_loops(f: &mut Function) {
    use crate::mir::{Block, BlockId};

    let n_orig = f.blocks.len();
    let preds = crate::mir::cfg::preds(f, false);

    let mut candidates = Vec::new();
    let mut claimed_blocks: HashSet<usize> = HashSet::default();

    for head in 0..n_orig {
        let Some(cand) = find_counted_loop(f, &preds, head, &claimed_blocks) else {
            continue;
        };
        claimed_blocks.insert(cand.pre);
        claimed_blocks.insert(cand.head);
        claimed_blocks.insert(cand.body);
        claimed_blocks.insert(cand.cont);
        candidates.push(cand);
    }

    for cand in candidates {
        let handler = f.blocks[cand.head].handler;
        let head_fast_id = clone_fast_loop(f, &cand);

        let slow_head = BlockId(cand.head as u32);
        // Helper to append a guard block: checks `cond`; if true continues to
        // next block, else branches to `slow_head`.
        let mut cur_bb = cand.pre;
        let emit_guard = |f: &mut Function, cur: &mut usize, insts: Vec<Inst>, cond: Var| {
            let next_id = BlockId(f.blocks.len() as u32);
            let loc = f.blocks[*cur].term_loc;
            for inst in insts {
                f.blocks[*cur].push(inst, loc);
            }
            f.blocks[*cur].term = Terminator::Branch {
                cond,
                then: next_id,
                else_: slow_head,
            };
            f.blocks.push(Block {
                handler,
                ..Block::empty(Terminator::Jump(head_fast_id), loc)
            });
            *cur = next_id.0 as usize;
        };

        // Guard 1: `idx >= 0`.
        let v_zero = f.new_var(MTy::I32);
        let c_nn = f.new_var(MTy::Bool);
        emit_guard(
            f,
            &mut cur_bb,
            vec![
                Inst::Const {
                    dst: v_zero,
                    value: Const::I32(0),
                },
                Inst::Compare {
                    dst: c_nn,
                    op: CmpOp::Ge,
                    ty: MTy::I32,
                    lhs: cand.idx,
                    rhs: v_zero,
                },
            ],
            c_nn,
        );

        // Guard 2 & 3: `step > 0` and `limit <= i32::MAX - step` (prevents
        // signed overflow on `idx + step`).
        if let Some(sv) = cand.step_var {
            let c_pos = f.new_var(MTy::Bool);
            emit_guard(
                f,
                &mut cur_bb,
                vec![Inst::Compare {
                    dst: c_pos,
                    op: CmpOp::Gt,
                    ty: MTy::I32,
                    lhs: sv,
                    rhs: v_zero,
                }],
                c_pos,
            );
            let v_max = f.new_var(MTy::I32);
            let v_cap = f.new_var(MTy::I32);
            let c_no_ovf = f.new_var(MTy::Bool);
            emit_guard(
                f,
                &mut cur_bb,
                vec![
                    Inst::Const {
                        dst: v_max,
                        value: Const::I32(i32::MAX),
                    },
                    Inst::Binary {
                        dst: v_cap,
                        op: BinOp::Sub,
                        ty: MTy::I32,
                        lhs: v_max,
                        rhs: sv,
                    },
                    Inst::Compare {
                        dst: c_no_ovf,
                        op: CmpOp::Le,
                        ty: MTy::I32,
                        lhs: cand.limit,
                        rhs: v_cap,
                    },
                ],
                c_no_ovf,
            );
        } else if let Some(k) = cand.step_const {
            let v_cap = f.new_var(MTy::I32);
            let c_no_ovf = f.new_var(MTy::Bool);
            emit_guard(
                f,
                &mut cur_bb,
                vec![
                    Inst::Const {
                        dst: v_cap,
                        value: Const::I32(i32::MAX - k),
                    },
                    Inst::Compare {
                        dst: c_no_ovf,
                        op: CmpOp::Le,
                        ty: MTy::I32,
                        lhs: cand.limit,
                        rhs: v_cap,
                    },
                ],
                c_no_ovf,
            );
        }

        // Guard 4: for each array, `limit < arr.length` (if `<=`) or `limit <=
        // arr.length` (if `<`).
        let cmp_op = if cand.inclusive { CmpOp::Lt } else { CmpOp::Le };
        for arr in cand.arrays {
            let v_len = f.new_var(MTy::I32);
            let c_len = f.new_var(MTy::Bool);
            emit_guard(
                f,
                &mut cur_bb,
                vec![
                    Inst::ArrayLen {
                        dst: v_len,
                        array: arr,
                    },
                    Inst::Compare {
                        dst: c_len,
                        op: cmp_op,
                        ty: MTy::I32,
                        lhs: cand.limit,
                        rhs: v_len,
                    },
                ],
                c_len,
            );
        }

        // Final guard block jumps directly into `head_fast_id`.
        f.blocks[cur_bb].term = Terminator::Jump(head_fast_id);
    }
}

/// A canonical counted loop found by [`find_counted_loop`].
struct CountedLoop {
    pub(super) pre: usize,
    pub(super) head: usize,
    body: usize,
    cont: usize,
    exit: usize,
    idx: Var,
    limit: Var,
    /// True for `idx <= limit`, false for `idx < limit`.
    inclusive: bool,
    /// Step variable (or constant positive step in `cont`).
    step_var: Option<Var>,
    step_const: Option<i32>,
    arrays: Vec<Var>,
}

/// Recognizes the canonical counted loop with header `head` for
/// [`version_counted_loops`] (none of its blocks in `claimed_blocks`).
fn find_counted_loop(
    f: &Function,
    preds: &crate::mir::cfg::Preds,
    head: usize,
    claimed_blocks: &HashSet<usize>,
) -> Option<CountedLoop> {
    use crate::mir::BlockId;
    if claimed_blocks.contains(&head) || preds[head].len() != 2 {
        return None;
    }
    let Terminator::Branch { cond, then, else_ } = f.blocks[head].term else {
        return None;
    };
    let body = then.0 as usize;
    let exit = else_.0 as usize;
    if body == head || body == exit || preds[body] != [head] {
        return None;
    }
    let Terminator::Jump(cont_id) = f.blocks[body].term else {
        return None;
    };
    let cont = cont_id.0 as usize;
    if cont == head || cont == body || preds[cont] != [body] {
        return None;
    }
    if f.blocks[cont].term != Terminator::Jump(BlockId(head as u32)) {
        return None;
    }
    // Identify the single entry predecessor `pre` (other than `cont`).
    let pre = if preds[head][0] == cont {
        preds[head][1]
    } else if preds[head][1] == cont {
        preds[head][0]
    } else {
        return None;
    };
    if pre == head || pre == body || pre == cont || claimed_blocks.contains(&pre) {
        return None;
    }
    // Require `pre` to end with an unconditional jump to `head` so we can
    // replace it with the preheader guard chain cleanly.
    if f.blocks[pre].term != Terminator::Jump(BlockId(head as u32)) {
        return None;
    }
    let handler = f.blocks[head].handler;
    if f.blocks[body].handler != handler
        || f.blocks[cont].handler != handler
        || f.blocks[pre].handler != handler
    {
        return None;
    }

    // Parse header condition: `cond = Cmp(Le | Lt, I32, idx, limit)` (or
    // reversed).
    let (idx, limit, inclusive) = parse_head_cmp(&f.blocks[head].insts, cond)?;
    if f.vars[idx.0 as usize] != MTy::I32 || f.vars[limit.0 as usize] != MTy::I32 {
        return None;
    }

    // Parse latch increment in `cont`: `idx = idx + step` (step var or
    // positive const).
    let (step_var, step_const) = parse_cont_step(&f.blocks[cont].insts, idx)?;

    // Check that `body` contains at least one checked `ArrayGet`/`ArraySet`
    // indexed by `idx`, has no mutating/calling ops, and does not modify
    // `idx`, `limit`, `step_var`, or any accessed array.
    let mut arrays = Vec::new();
    let mut body_ok = true;
    for inst in &f.blocks[body].insts {
        if let Some(d) = inst.def() {
            if d == idx || d == limit || step_var == Some(d) {
                body_ok = false;
                break;
            }
        }
        match *inst {
            Inst::ArrayGet {
                array,
                index,
                checked: true,
                ..
            }
            | Inst::ArraySet {
                array,
                index,
                checked: true,
                ..
            } if index == idx => {
                if !arrays.contains(&array) {
                    arrays.push(array);
                }
            }
            Inst::Const { .. }
            | Inst::Copy { .. }
            | Inst::Unary { .. }
            | Inst::Binary { .. }
            | Inst::Compare { .. }
            | Inst::Convert { .. }
            | Inst::ArrayLen { .. }
            | Inst::ArrayTag { .. }
            | Inst::ArrayGet { .. }
            | Inst::ArraySet { checked: false, .. }
            | Inst::FieldGet { .. }
            | Inst::FieldSet { .. } => {}
            _ => {
                body_ok = false;
                break;
            }
        }
    }
    if !body_ok || arrays.is_empty() {
        return None;
    }
    // Ensure none of the accessed arrays are redefined in `head`, `body`,
    // or `cont`.
    let array_modified = [head, body, cont].iter().any(|&bi| {
        f.blocks[bi]
            .insts
            .iter()
            .filter_map(Inst::def)
            .any(|d| arrays.contains(&d))
    });
    if array_modified {
        return None;
    }
    // Also ensure `head` doesn't modify `idx`, `limit`, or `step_var`.
    let head_modifies = f.blocks[head]
        .insts
        .iter()
        .filter_map(Inst::def)
        .any(|d| d == idx || d == limit || step_var == Some(d));
    if head_modifies {
        return None;
    }

    Some(CountedLoop {
        pre,
        head,
        body,
        cont,
        exit,
        idx,
        limit,
        inclusive,
        step_var,
        step_const,
        arrays,
    })
}

/// Appends to `f` the fast copy of the loop `cand` (head, body, cont) with
/// unchecked array accesses; returns the id of the fast head.
fn clone_fast_loop(f: &mut Function, cand: &CountedLoop) -> crate::mir::BlockId {
    use crate::mir::BlockId;
    let head_fast_id = BlockId(f.blocks.len() as u32);
    let body_fast_id = BlockId(head_fast_id.0 + 1);
    let cont_fast_id = BlockId(head_fast_id.0 + 2);

    // Clone `head`, `body`, `cont` into fast versions with `checked =
    // false`.
    let mut head_fast = f.blocks[cand.head].clone();
    head_fast.term = Terminator::Branch {
        cond: match head_fast.term {
            Terminator::Branch { cond, .. } => cond,
            _ => unreachable!(),
        },
        then: body_fast_id,
        else_: BlockId(cand.exit as u32),
    };
    let mut body_fast = f.blocks[cand.body].clone();
    for inst in &mut body_fast.insts {
        match inst {
            Inst::ArrayGet {
                array,
                index,
                checked,
                ..
            }
            | Inst::ArraySet {
                array,
                index,
                checked,
                ..
            } if *index == cand.idx && cand.arrays.contains(array) => {
                *checked = false;
            }
            _ => {}
        }
    }
    body_fast.term = Terminator::Jump(cont_fast_id);
    let mut cont_fast = f.blocks[cand.cont].clone();
    cont_fast.term = Terminator::Jump(head_fast_id);

    f.blocks.push(head_fast);
    f.blocks.push(body_fast);
    f.blocks.push(cont_fast);
    head_fast_id
}

fn parse_head_cmp(insts: &[Inst], cond: Var) -> Option<(Var, Var, bool)> {
    // Allow simple header containing only `Cmp` (and pure consts/copies).
    let mut found = None;
    for inst in insts {
        match *inst {
            Inst::Compare {
                dst,
                op,
                ty: MTy::I32,
                lhs,
                rhs,
            } if dst == cond => {
                found = match op {
                    CmpOp::Le => Some((lhs, rhs, true)),
                    CmpOp::Lt => Some((lhs, rhs, false)),
                    CmpOp::Ge => Some((rhs, lhs, true)),
                    CmpOp::Gt => Some((rhs, lhs, false)),
                    _ => None,
                };
            }
            Inst::Const { .. } | Inst::Copy { .. } => {}
            _ => return None,
        }
    }
    found
}

fn parse_cont_step(insts: &[Inst], idx: Var) -> Option<(Option<Var>, Option<i32>)> {
    // Match `tmp = Add(I32, idx, step); idx = Copy(tmp)` or `idx = Add(I32,
    // idx, step)` (with optional `step = Const(I32(k))` where `k > 0`).
    let mut local_consts: HashMap<Var, i32> = HashMap::default();
    let mut add_dst: Option<Var> = None;
    let mut step_v: Option<Var> = None;
    let mut updated = false;

    for inst in insts {
        match *inst {
            Inst::Const {
                dst,
                value: Const::I32(k),
            } if dst != idx => {
                local_consts.insert(dst, k);
            }
            Inst::Binary {
                dst,
                op: BinOp::Add,
                ty: MTy::I32,
                lhs,
                rhs,
            } if add_dst.is_none() => {
                let s = if lhs == idx {
                    rhs
                } else if rhs == idx {
                    lhs
                } else {
                    return None;
                };
                add_dst = Some(dst);
                step_v = Some(s);
                if dst == idx {
                    updated = true;
                }
            }
            Inst::Copy { dst, src } if dst == idx && add_dst == Some(src) && !updated => {
                updated = true;
            }
            _ => return None,
        }
    }
    if !updated {
        return None;
    }
    let s = step_v?;
    if let Some(&k) = local_consts.get(&s) {
        if k > 0 {
            Some((None, Some(k)))
        } else {
            None
        }
    } else if s != idx {
        Some((Some(s), None))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mir::{Block, BlockId, ElemKind};

    fn make_loop_func(with_push: bool, elem: ElemKind) -> Function {
        // v0: arr (Ref), v1: i (I32), v2: n (I32), v3: cond (Bool),
        // v4: one (I32), v5: val (F64), v6: sum (F64), v7: next (I32)
        let vars = vec![
            MTy::Ref,
            MTy::I32,
            MTy::I32,
            MTy::Bool,
            MTy::I32,
            MTy::F64,
            MTy::F64,
            MTy::I32,
        ];
        let mut body_insts = vec![
            Inst::ArrayGet {
                dst: Var(5),
                array: Var(0),
                index: Var(1),
                elem,
                checked: true,
            },
            Inst::ArraySet {
                array: Var(0),
                index: Var(1),
                value: Var(5),
                elem,
                checked: true,
                ty: 0,
            },
        ];
        if with_push {
            body_insts.push(Inst::ArrayPush {
                dst: None,
                array: Var(0),
                value: Var(5),
                elem,
                ty: 0,
            });
        }
        body_insts.extend([
            Inst::Const {
                dst: Var(4),
                value: Const::I32(1),
            },
            Inst::Binary {
                dst: Var(7),
                op: BinOp::Add,
                ty: MTy::I32,
                lhs: Var(1),
                rhs: Var(4),
            },
            Inst::Copy {
                dst: Var(1),
                src: Var(7),
            },
        ]);
        Function {
            non_null: Vec::new(),
            predicate: false,
            name: "test".into(),
            params: vec![Var(0)],
            ret: Some(MTy::F64),
            vars,
            blocks: vec![
                Block {
                    insts: vec![
                        Inst::Const {
                            dst: Var(1),
                            value: Const::I32(0),
                        },
                        Inst::ArrayLen {
                            dst: Var(2),
                            array: Var(0),
                        },
                        Inst::Const {
                            dst: Var(6),
                            value: Const::F64(0.0),
                        },
                    ],
                    term: Terminator::Jump(BlockId(1)),
                    locs: Vec::new(),
                    term_loc: crate::mir::SourceLoc::NONE,
                    handler: None,
                },
                Block {
                    insts: vec![Inst::Compare {
                        dst: Var(3),
                        op: CmpOp::Lt,
                        ty: MTy::I32,
                        lhs: Var(1),
                        rhs: Var(2),
                    }],
                    term: Terminator::Branch {
                        cond: Var(3),
                        then: BlockId(2),
                        else_: BlockId(3),
                    },
                    locs: Vec::new(),
                    term_loc: crate::mir::SourceLoc::NONE,
                    handler: None,
                },
                Block {
                    insts: body_insts,
                    term: Terminator::Jump(BlockId(1)),
                    locs: Vec::new(),
                    term_loc: crate::mir::SourceLoc::NONE,
                    handler: None,
                },
                Block {
                    insts: vec![],
                    term: Terminator::Return(Some(Var(6))),
                    locs: Vec::new(),
                    term_loc: crate::mir::SourceLoc::NONE,
                    handler: None,
                },
            ],
            captures: None,
            dyn_sig: crate::mir::DynSig {
                params: Vec::new(),
                ret: crate::mir::DynRet::Void,
                rest: false,
                entry: None,
                types: Vec::new(),
                closure: Default::default(),
            },
            source: crate::mir::SourceLoc::NONE,
        }
    }

    #[test]
    fn eliminates_checked_loop_get_and_set() {
        let mut f = make_loop_func(false, ElemKind::F64);
        eliminate_in_func(&mut f, true, &mut Scratch::default());
        assert!(matches!(
            f.blocks[2].insts[0],
            Inst::ArrayGet { checked: false, .. }
        ));
        assert!(matches!(
            f.blocks[2].insts[1],
            Inst::ArraySet { checked: false, .. }
        ));
    }

    #[test]
    fn keeps_checks_when_loop_mutates_length() {
        let mut f = make_loop_func(true, ElemKind::I32);
        eliminate_in_func(&mut f, true, &mut Scratch::default());
        // `ArrayPush` invalidates length across loop iterations, so the first
        // `ArrayGet` must remain checked; the immediately following `ArraySet`
        // at the same index is dominated by that check.
        assert!(matches!(
            f.blocks[2].insts[0],
            Inst::ArrayGet { checked: true, .. }
        ));
        assert!(matches!(
            f.blocks[2].insts[1],
            Inst::ArraySet { checked: false, .. }
        ));
        // If `ArrayPush` happens between `ArrayGet` and `ArraySet`, the set
        // must also stay checked.
        let mut f2 = make_loop_func(true, ElemKind::I32);
        let push = f2.blocks[2].insts.remove(2);
        f2.blocks[2].insts.insert(1, push);
        eliminate_in_func(&mut f2, true, &mut Scratch::default());
        assert!(matches!(
            f2.blocks[2].insts[0],
            Inst::ArrayGet { checked: true, .. }
        ));
        assert!(matches!(
            f2.blocks[2].insts[2],
            Inst::ArraySet { checked: true, .. }
        ));
    }

    #[test]
    fn reading_undefined_proves_no_index() {
        // Out of range, the get gives `undefined`: the set still appends.
        let mut f = make_loop_func(true, ElemKind::F64);
        eliminate_in_func(&mut f, true, &mut Scratch::default());
        assert!(matches!(
            f.blocks[2].insts[1],
            Inst::ArraySet { checked: true, .. }
        ));
    }

    #[test]
    fn accessors_may_change_the_length() {
        let mut f = make_loop_func(false, ElemKind::F64);
        let object = Var(f.vars.len() as u32);
        f.vars.extend([MTy::Ref, MTy::Ref]);
        f.blocks[2].insts.insert(
            0,
            Inst::DynGet {
                dst: Var(object.0 + 1),
                object,
                name: crate::mir::StrId(0),
                ic: 0,
            },
        );
        eliminate_in_func(&mut f, true, &mut Scratch::default());
        assert!(matches!(
            f.blocks[2].insts[1],
            Inst::ArrayGet { checked: true, .. }
        ));
    }
}
