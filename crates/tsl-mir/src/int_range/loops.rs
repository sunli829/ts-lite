//! Counted loops as both passes read them: the counter, its start, its step
//! and its limit.

use std::collections::VecDeque;

use tsl_diagnostics::map::{HashMap, HashSet};

use crate::{
    cfg, live, BinOp, BlockId, CmpOp, Const, ConvOp, Function, Inst, MTy, Terminator, Var,
};

pub(super) enum InitKind {
    Const(i32),
    /// `I32` variable already holding the exact initial value at the end of
    /// `pre`.
    I32Var(Var),
}

pub(super) enum LimitKind {
    Const(i32),
    /// `I32` variable holding the exact loop limit at the header compare.
    I32Var(Var),
}

/// The constant that `v` is before instruction `before_inst` of block
/// `block_idx`.
fn exact_f64_const(
    f: &Function,
    facts: &Facts,
    block_idx: usize,
    before_inst: usize,
    v: Var,
) -> Option<f64> {
    // Check backward in the current block first.
    for inst in f.blocks[block_idx].insts[..before_inst].iter().rev() {
        if inst.def() == Some(v) {
            return match *inst {
                Inst::Const {
                    value: Const::F64(x),
                    ..
                } => Some(x),
                _ => None,
            };
        }
    }
    facts.constant(v)
}

/// What the passes ask about a function and its variables.
pub(super) struct Facts {
    pub(super) preds: Vec<Vec<usize>>,
    dom: Vec<Vec<u64>>,
    pub(super) live: live::Liveness,
    /// By variable: how many times it is assigned and read.
    defs: Vec<u32>,
    uses: Vec<u32>,
    /// The variables that are assigned constants, and those that are
    /// converted from `i32` variables. (Facts only of those assigned once:
    /// [`Facts::constant`], [`Facts::converted`].)
    consts: HashMap<Var, f64>,
    convs: HashMap<Var, Var>,
}

impl Facts {
    /// The facts of `f`, if it has loops.
    pub(crate) fn of(f: &Function) -> Option<Self> {
        if f.blocks.len() < 2 || f.vars.is_empty() || !cfg::goes_back(f) {
            return None;
        }
        let mut consts = HashMap::default();
        let mut convs = HashMap::default();
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            match *inst {
                Inst::Const {
                    dst,
                    value: Const::F64(x),
                } => {
                    consts.insert(dst, x);
                }
                Inst::Convert {
                    dst,
                    op: ConvOp::I32ToF64,
                    src,
                } => {
                    convs.insert(dst, src);
                }
                _ => {}
            }
        }
        let preds = cfg::preds(f, false);
        Some(Self {
            dom: cfg::dominators(f.blocks.len(), &preds),
            preds,
            live: live::liveness(f),
            defs: cfg::def_counts(f),
            uses: cfg::use_counts(f),
            consts,
            convs,
        })
    }

    fn assigned_once(&self, v: Var) -> bool {
        self.defs[v.0 as usize] == 1
    }

    /// The constant that `v` always is.
    fn constant(&self, v: Var) -> Option<f64> {
        self.consts
            .get(&v)
            .copied()
            .filter(|_| self.assigned_once(v))
    }

    /// The variable whose value `v`, assigned once, was converted from.
    fn converted(&self, v: Var) -> Option<Var> {
        self.convs
            .get(&v)
            .copied()
            .filter(|_| self.assigned_once(v))
    }
}

/// A loop entered only from `pre`, at `head`, whose first test there compares
/// `F64` variables, and which goes back only from `latch`.
#[derive(Clone)]
pub(super) struct CountedLoop {
    pub(super) pre: usize,
    pub(super) head: usize,
    pub(super) latch: usize,
    pub(super) blocks: HashSet<usize>,
    /// The condition of the test, and where the comparison is in `head`.
    pub(super) cond: Var,
    pub(super) cmp_idx: usize,
    /// The readings of the comparison ([`cmp_orientations`]).
    pub(super) readings: [Reading; 2],
}

impl CountedLoop {
    /// The loop of `f` at block `head`, if it is of this form.
    pub(crate) fn at(f: &Function, facts: &Facts, head: usize) -> Option<Self> {
        let &[p0, p1] = &facts.preds[head][..] else {
            return None;
        };
        let back = |b| cfg::dominates(&facts.dom, head, b);
        let (pre, latch) = match (back(p0), back(p1)) {
            (false, true) => (p0, p1),
            (true, false) => (p1, p0),
            _ => return None,
        };
        let to_head = Terminator::Jump(BlockId(head as u32));
        if f.blocks[pre].term != to_head || f.blocks[latch].term != to_head {
            return None;
        }
        let blocks = natural_loop(&facts.preds, head, latch);
        // Entered only at `head`.
        let inside = |b: &usize| blocks.contains(b);
        if !(blocks.iter()).all(|&b| b == head || facts.preds[b].iter().all(inside)) {
            return None;
        }
        let Terminator::Branch { cond, then, else_ } = f.blocks[head].term else {
            return None;
        };
        // (`then` goes on and `else_` exits: avoids the subtleties of
        // inverting comparisons with `NaN`.)
        if !inside(&(then.0 as usize)) || inside(&(else_.0 as usize)) {
            return None;
        }
        let (cmp_idx, op, lhs, rhs) = parse_header_cmp(f, head, cond)?;
        Some(Self {
            pre,
            head,
            latch,
            blocks,
            cond,
            cmp_idx,
            readings: cmp_orientations(op, lhs, rhs)?,
        })
    }

    /// Whether `v` is assigned in the loop.
    pub(crate) fn assigns(&self, f: &Function, v: Var) -> bool {
        self.blocks.iter().any(|&b| {
            let b = &f.blocks[b];
            b.insts.iter().any(|i| i.def() == Some(v)) || b.handler.is_some_and(|(_, c)| c == v)
        })
    }

    /// Whether the counter of reading `r` is an `F64` variable assigned only
    /// in `latch` that no exception handler reads.
    pub(crate) fn counts(&self, f: &Function, facts: &Facts, r: Reading) -> bool {
        r.counter != r.limit
            && f.vars[r.counter.0 as usize] == MTy::F64
            && f.vars[r.limit.0 as usize] == MTy::F64
            && defined_only_in_latch(f, &self.blocks, self.latch, r.counter)
            && !self.blocks.iter().any(|&b| {
                f.blocks[b]
                    .handler
                    .is_some_and(|(h, _)| facts.live.live_in[h.0 as usize].contains(r.counter))
            })
    }
}

/// The loop goes on while `counter < limit` (`<=` when `inclusive`, `>` or
/// `>=` unless `ascending`).
#[derive(Clone, Copy)]
pub(super) struct Reading {
    pub(super) counter: Var,
    pub(super) limit: Var,
    pub(super) inclusive: bool,
    pub(super) ascending: bool,
}

impl Reading {
    pub(crate) fn cmp_op(self) -> CmpOp {
        match (self.ascending, self.inclusive) {
            (true, false) => CmpOp::Lt,
            (true, true) => CmpOp::Le,
            (false, false) => CmpOp::Gt,
            (false, true) => CmpOp::Ge,
        }
    }
}

/// Where the latch of a loop updates its counter: the `counter +/- step`,
/// and the copy of it into the counter when it is a statement of its own.
#[derive(Clone, Copy)]
pub(super) struct Update {
    pub(super) bin_idx: usize,
    pub(super) copy_idx: Option<usize>,
}

fn parse_header_cmp(f: &Function, head: usize, cond: Var) -> Option<(usize, CmpOp, Var, Var)> {
    let insts = &f.blocks[head].insts;
    for (ii, inst) in insts.iter().enumerate().rev() {
        if let Inst::Compare {
            dst,
            op,
            ty: MTy::F64,
            lhs,
            rhs,
        } = *inst
        {
            if dst == cond {
                // Ensure neither operand nor cond is overwritten after `ii`.
                let clobbered = insts[ii + 1..].iter().any(
                    |after| matches!(after.def(), Some(d) if d == cond || d == lhs || d == rhs),
                );
                if !clobbered {
                    return Some((ii, op, lhs, rhs));
                }
                return None;
            }
        }
        if inst.def() == Some(cond) {
            return None;
        }
    }
    None
}

pub(super) fn resolve_init(f: &Function, pre: usize, idx: Var, facts: &Facts) -> Option<InitKind> {
    let insts = &f.blocks[pre].insts;
    let mut cur = idx;
    let mut pos = insts.len();
    for _ in 0..4 {
        let mut found = None;
        for (ii, inst) in insts[..pos].iter().enumerate().rev() {
            if inst.def() == Some(cur) {
                found = Some((ii, inst));
                break;
            }
        }
        let Some((ii, inst)) = found else {
            break;
        };
        match *inst {
            Inst::Const {
                value: Const::F64(x),
                ..
            } => {
                if is_safe_init_f64(x) {
                    return Some(InitKind::Const(x as i32));
                }
                return None;
            }
            Inst::Convert {
                op: ConvOp::I32ToF64,
                src,
                ..
            } if f.vars[src.0 as usize] == MTy::I32 => {
                // Ensure `src` is not overwritten later in `pre`.
                let clobbered = insts[ii + 1..].iter().any(|after| after.def() == Some(src));
                if !clobbered {
                    return Some(InitKind::I32Var(src));
                }
                return None;
            }
            Inst::Copy { src, .. } => {
                cur = src;
                pos = ii;
            }
            _ => return None,
        }
    }
    if let Some(x) = facts.constant(cur) {
        return is_safe_init_f64(x).then_some(InitKind::Const(x as i32));
    }
    let src = facts.converted(cur)?;
    facts.assigned_once(src).then_some(InitKind::I32Var(src))
}

fn is_safe_init_f64(x: f64) -> bool {
    if !x.is_finite() || x.fract() != 0.0 {
        return false;
    }
    // Preserve `-0.0` sign bit distinction in JS (`Object.is(-0, 0)` / `1/-0`).
    if x == 0.0 && x.is_sign_negative() {
        return false;
    }
    x >= (i32::MIN as f64) + 2048.0 && x <= (i32::MAX as f64) - 2048.0
}

/// The only assignment of counter `idx` in `latch`, which does not read it
/// afterwards.
pub(super) fn latch_update(f: &Function, facts: &Facts, latch: usize, idx: Var) -> Option<Update> {
    let insts = &f.blocks[latch].insts;
    let def_idx = insts.iter().position(|i| i.def() == Some(idx))?;
    for inst in &insts[def_idx + 1..] {
        let mut used = inst.def() == Some(idx);
        inst.uses(|v| used |= v == idx);
        if used {
            return None;
        }
    }
    match insts[def_idx] {
        Inst::Binary { .. } => Some(Update {
            bin_idx: def_idx,
            copy_idx: None,
        }),
        Inst::Copy { src, .. } => {
            if !facts.assigned_once(src) || facts.uses[src.0 as usize] != 1 {
                return None;
            }
            let sum = insts[..def_idx]
                .iter()
                .rposition(|i| i.def() == Some(src))?;
            Some(Update {
                bin_idx: sum,
                copy_idx: Some(def_idx),
            })
        }
        _ => None,
    }
}

/// The variable that instruction `bin_idx` of `latch` adds to counter `idx`,
/// and whether it subtracts it instead.
pub(super) fn step_var(
    f: &Function,
    latch: usize,
    bin_idx: usize,
    idx: Var,
) -> Option<(Var, bool)> {
    let Inst::Binary {
        op,
        ty: MTy::F64,
        lhs,
        rhs,
        ..
    } = f.blocks[latch].insts[bin_idx]
    else {
        return None;
    };
    match op {
        BinOp::Add if lhs == idx => Some((rhs, false)),
        BinOp::Add if rhs == idx => Some((lhs, false)),
        BinOp::Sub if lhs == idx => Some((rhs, true)),
        _ => None,
    }
}

/// What instruction `bin_idx` of `latch` adds to counter `idx`, when it is a
/// small integer constant.
pub(super) fn const_step(
    f: &Function,
    facts: &Facts,
    latch: usize,
    bin_idx: usize,
    idx: Var,
) -> Option<i32> {
    let (step, neg) = step_var(f, latch, bin_idx, idx)?;
    let x = exact_f64_const(f, facts, latch, bin_idx, step)?;
    let x = if neg { -x } else { x };
    (x.fract() == 0.0 && x != 0.0 && x.abs() <= 1024.0).then_some(x as i32)
}

pub(super) fn resolve_limit(
    f: &Function,
    facts: &Facts,
    l: &CountedLoop,
    limit: Var,
    step: i32,
    inclusive: bool,
) -> Option<LimitKind> {
    let check_const = |x: f64| -> Option<LimitKind> {
        if !x.is_finite() || x.fract() != 0.0 {
            return None;
        }
        if step > 0 {
            if x >= (i32::MIN as f64) && x <= (i32::MAX as f64) - (step as f64) {
                return Some(LimitKind::Const(x as i32));
            }
        } else if x >= (i32::MIN as f64) - (step as f64) && x <= (i32::MAX as f64) {
            return Some(LimitKind::Const(x as i32));
        }
        None
    };

    let check_i32_var = |v: Var| -> Option<LimitKind> {
        if f.vars[v.0 as usize] != MTy::I32 {
            return None;
        }
        // Strict inequality with unit step is mathematically overflow-free for
        // EVERY possible `i32` value (even `i32::MAX` / `i32::MIN`).
        if !inclusive && (step == 1 || step == -1) {
            return Some(LimitKind::I32Var(v));
        }
        None
    };

    // Case 1: defined in `head` before `cmp_idx`.
    let head_insts = &f.blocks[l.head].insts;
    let mut cur = limit;
    let mut pos = l.cmp_idx;
    let mut found_in_head = false;
    for _ in 0..4 {
        let Some(ii) = head_insts[..pos].iter().rposition(|i| i.def() == Some(cur)) else {
            break;
        };
        found_in_head = true;
        match head_insts[ii] {
            Inst::Const {
                value: Const::F64(x),
                ..
            } => return check_const(x),
            Inst::Convert {
                op: ConvOp::I32ToF64,
                src,
                ..
            } => {
                // Ensure `src` is not overwritten between `ii` and `cmp_idx`.
                let clobbered = head_insts[ii + 1..l.cmp_idx]
                    .iter()
                    .any(|after| after.def() == Some(src));
                if !clobbered {
                    return check_i32_var(src);
                }
                return None;
            }
            Inst::Copy { src, .. } => {
                cur = src;
                pos = ii;
            }
            _ => return None,
        }
    }
    if found_in_head {
        return None;
    }

    // Case 2: loop-invariant variable defined once outside the loop.
    if l.assigns(f, limit) {
        return None;
    }
    if let Some(x) = facts.constant(limit) {
        return check_const(x);
    }
    let src = facts.converted(limit)?;
    if l.assigns(f, src) {
        return None;
    }
    check_i32_var(src)
}

/// The two readings of the comparison `lhs op rhs`; `None` for an operator
/// other than `<`, `<=`, `>`, `>=`.
fn cmp_orientations(op: CmpOp, lhs: Var, rhs: Var) -> Option<[Reading; 2]> {
    let (inclusive, ascending) = match op {
        CmpOp::Lt => (false, true),
        CmpOp::Le => (true, true),
        CmpOp::Gt => (false, false),
        CmpOp::Ge => (true, false),
        CmpOp::Eq | CmpOp::Ne => return None,
    };
    let reading = |counter, limit, ascending| Reading {
        counter,
        limit,
        inclusive,
        ascending,
    };
    Some([reading(lhs, rhs, ascending), reading(rhs, lhs, !ascending)])
}

/// The blocks of the natural loop of back edge `latch -> head` (backward BFS
/// from `latch` to `head`).
fn natural_loop(preds: &[Vec<usize>], head: usize, latch: usize) -> HashSet<usize> {
    let mut loop_blocks = HashSet::default();
    loop_blocks.insert(head);
    let mut queue = VecDeque::new();
    if loop_blocks.insert(latch) {
        queue.push_back(latch);
    }
    while let Some(b) = queue.pop_front() {
        for &p in &preds[b] {
            if loop_blocks.insert(p) {
                queue.push_back(p);
            }
        }
    }
    loop_blocks
}

/// Whether `idx` is defined exactly once in `loop_blocks`, in `latch` (and is
/// not a catch variable of any of them).
fn defined_only_in_latch(
    f: &Function,
    loop_blocks: &HashSet<usize>,
    latch: usize,
    idx: Var,
) -> bool {
    let mut idx_defs_in_loop = 0u32;
    let mut idx_def_only_in_latch = true;
    for &bi in loop_blocks {
        if let Some((_, c)) = f.blocks[bi].handler {
            if c == idx {
                idx_def_only_in_latch = false;
                break;
            }
        }
        for inst in &f.blocks[bi].insts {
            if inst.def() == Some(idx) {
                idx_defs_in_loop += 1;
                if bi != latch {
                    idx_def_only_in_latch = false;
                }
            }
        }
    }
    idx_def_only_in_latch && idx_defs_in_loop == 1
}

/// The exit targets of `loop_blocks` where `idx` is live-in; `None` if such a
/// target has a predecessor outside the loop (so `idx` cannot be
/// materialized once at its top).
pub(super) fn loop_live_exits(
    f: &Function,
    preds: &[Vec<usize>],
    liv: &live::Liveness,
    loop_blocks: &HashSet<usize>,
    idx: Var,
) -> Option<HashSet<usize>> {
    let mut live_exits = HashSet::default();
    let mut exits_ok = true;
    for &bi in loop_blocks {
        let succs: Vec<usize> = match f.blocks[bi].term {
            Terminator::Jump(t) => vec![t.0 as usize],
            Terminator::Branch { then, else_, .. } => {
                vec![then.0 as usize, else_.0 as usize]
            }
            _ => vec![],
        };
        for s in succs {
            if !loop_blocks.contains(&s) && liv.live_in[s].contains(idx) {
                if preds[s].iter().all(|p| loop_blocks.contains(p)) {
                    live_exits.insert(s);
                } else {
                    exits_ok = false;
                    break;
                }
            }
        }
        if !exits_ok {
            break;
        }
    }
    exits_ok.then_some(live_exits)
}

/// Counts the integer-friendly (`ToIndex` / `F64ToI32`) and the `f64` uses of
/// `idx` in `loop_blocks`, excluding the instructions at `skip_cmp` (header
/// compare) and `skip_step` (latch increment), as `(block, index)`.
pub(super) fn count_idx_uses(
    f: &Function,
    loop_blocks: &HashSet<usize>,
    idx: Var,
    skip_cmp: (usize, usize),
    skip_step: (usize, usize),
) -> (u32, u32) {
    let (head, cmp_idx) = skip_cmp;
    let (latch, bin_idx) = skip_step;
    let mut int_uses = 0u32;
    let mut f64_uses = 0u32;
    for &bi in loop_blocks {
        for (ii, inst) in f.blocks[bi].insts.iter().enumerate() {
            if bi == head && ii == cmp_idx {
                continue;
            }
            if bi == latch && ii == bin_idx {
                continue;
            }
            match *inst {
                Inst::ToIndex { src, .. } if src == idx => int_uses += 1,
                Inst::Convert {
                    op: ConvOp::F64ToI32,
                    src,
                    ..
                } if src == idx => int_uses += 1,
                _ => {
                    inst.uses(|v| {
                        if v == idx {
                            f64_uses += 1;
                        }
                    });
                }
            }
        }
        f.blocks[bi].term.uses(|v| {
            if v == idx {
                f64_uses += 1;
            }
        });
    }
    (int_uses, f64_uses)
}
