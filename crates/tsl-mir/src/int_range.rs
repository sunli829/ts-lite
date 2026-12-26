//! Integer range inference and loop induction variable narrowing.
//!
//! TypeScript's default numeric type `number` lowers to `MTy::F64`, so
//! idiomatic loops such as `for (let i = 0; i < arr.length; i++)` run with an
//! `f64` induction variable and emit `ToIndex` float-to-integer checks on every
//! array access.
//!
//! This pass identifies natural loops with an `MTy::F64` induction variable
//! whose initial value, constant integer step, and loop bound mathematically
//! guarantee that every iteration stays strictly within signed `i32` range
//! without overflow. It narrows the induction variable to `MTy::I32`, turning
//! `ToIndex(i)` and `F64ToI32(i)` into zero-cost `Copy` instructions and
//! unlocking downstream bounds-check elimination and fused `i32` loop opcodes.

use std::collections::VecDeque;

use tsl_diagnostics::map::{HashMap, HashSet};

use crate::{
    cfg, live, par, BinOp, Block, BlockId, CmpOp, Const, ConvOp, Function, Inst, MTy, MathOp,
    Program, SourceLoc, Terminator, Var,
};

/// Narrows provably `i32`-safe `F64` loop induction variables across `prog`.
/// Returns whether any loop was rewritten.
pub fn narrow_int_loops(prog: &mut Program) -> bool {
    par::any_mut(&mut prog.funcs, |f| {
        let mut changed = false;
        // Loop to allow narrowing nested loops one after another.
        for _ in 0..8 {
            if !narrow_one_loop(f) {
                break;
            }
            changed = true;
        }
        changed
    })
}

enum InitKind {
    Const(i32),
    /// `I32` variable already holding the exact initial value at the end of
    /// `pre`.
    I32Var(Var),
}

enum LimitKind {
    Const(i32),
    /// `I32` variable holding the exact loop limit at the header compare.
    I32Var(Var),
}

struct LatchPattern {
    /// Index of the `Binary(Add|Sub)` instruction in `latch`.
    bin_idx: usize,
    /// Optional index of `Copy { dst: idx, src: tmp }` immediately/later in
    /// `latch`.
    copy_idx: Option<usize>,
    /// Signed integer step (`+k` or `-k`, non-zero, `|step| <= 1024`).
    step: i32,
}

fn exact_f64_const(
    f: &Function,
    defs: &[u32],
    single_def_const: &HashMap<Var, f64>,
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
    if defs[v.0 as usize] == 1 {
        return single_def_const.get(&v).copied();
    }
    None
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

fn resolve_init(
    f: &Function,
    pre: usize,
    idx: Var,
    defs: &[u32],
    single_def_const: &HashMap<Var, f64>,
    single_def_i32_conv: &HashMap<Var, Var>,
) -> Option<InitKind> {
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
    if defs[cur.0 as usize] == 1 {
        if let Some(&x) = single_def_const.get(&cur) {
            if is_safe_init_f64(x) {
                return Some(InitKind::Const(x as i32));
            }
        }
        if let Some(&src) = single_def_i32_conv.get(&cur) {
            if defs[src.0 as usize] == 1 {
                return Some(InitKind::I32Var(src));
            }
        }
    }
    None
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

fn resolve_latch_step(
    f: &Function,
    latch: usize,
    idx: Var,
    defs: &[u32],
    uses: &[u32],
    single_def_const: &HashMap<Var, f64>,
) -> Option<LatchPattern> {
    let insts = &f.blocks[latch].insts;
    let mut def_pos = None;
    for (ii, inst) in insts.iter().enumerate() {
        if inst.def() == Some(idx) {
            if def_pos.is_some() {
                return None;
            }
            def_pos = Some(ii);
        }
    }
    let def_idx = def_pos?;

    // Reject if `idx` is read in `latch` after its update.
    for inst in &insts[def_idx + 1..] {
        let mut used = false;
        inst.uses(|v| {
            if v == idx {
                used = true;
            }
        });
        if used {
            return None;
        }
    }

    let (bin_idx, copy_idx) = match insts[def_idx] {
        Inst::Binary {
            dst,
            op: BinOp::Add | BinOp::Sub,
            ty: MTy::F64,
            ..
        } if dst == idx => (def_idx, None),
        Inst::Copy { dst, src } if dst == idx => {
            if defs[src.0 as usize] != 1 || uses[src.0 as usize] != 1 {
                return None;
            }
            let b = insts[..def_idx]
                .iter()
                .rposition(|i| i.def() == Some(src))?;
            // Ensure `idx` is not modified between `b` and `def_idx`.
            if insts[b + 1..def_idx].iter().any(|i| i.def() == Some(idx)) {
                return None;
            }
            (b, Some(def_idx))
        }
        _ => return None,
    };

    let Inst::Binary {
        op,
        ty: MTy::F64,
        lhs,
        rhs,
        ..
    } = insts[bin_idx]
    else {
        return None;
    };

    let step_f = match op {
        BinOp::Add => {
            if lhs == idx {
                exact_f64_const(f, defs, single_def_const, latch, bin_idx, rhs)?
            } else if rhs == idx {
                exact_f64_const(f, defs, single_def_const, latch, bin_idx, lhs)?
            } else {
                return None;
            }
        }
        BinOp::Sub if lhs == idx => {
            -exact_f64_const(f, defs, single_def_const, latch, bin_idx, rhs)?
        }
        _ => return None,
    };

    if !step_f.is_finite() || step_f.fract() != 0.0 || step_f == 0.0 {
        return None;
    }
    if step_f < -1024.0 || step_f > 1024.0 {
        return None;
    }
    Some(LatchPattern {
        bin_idx,
        copy_idx,
        step: step_f as i32,
    })
}

#[allow(clippy::too_many_arguments)]
fn resolve_limit(
    f: &Function,
    head: usize,
    cmp_idx: usize,
    limit: Var,
    loop_blocks: &HashSet<usize>,
    defs: &[u32],
    single_def_const: &HashMap<Var, f64>,
    single_def_i32_conv: &HashMap<Var, Var>,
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
    let head_insts = &f.blocks[head].insts;
    let mut cur = limit;
    let mut pos = cmp_idx;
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
                let clobbered = head_insts[ii + 1..cmp_idx]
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

    // Case 2: loop-invariant variable defined once outside `loop_blocks`.
    let modified_in_loop = loop_blocks.iter().any(|&bi| {
        f.blocks[bi]
            .insts
            .iter()
            .any(|inst| inst.def() == Some(limit))
    });
    if modified_in_loop {
        return None;
    }

    if defs[limit.0 as usize] == 1 {
        if let Some(&x) = single_def_const.get(&limit) {
            return check_const(x);
        }
        if let Some(&src) = single_def_i32_conv.get(&limit) {
            let src_modified = loop_blocks.iter().any(|&bi| {
                f.blocks[bi]
                    .insts
                    .iter()
                    .any(|inst| inst.def() == Some(src))
            });
            if !src_modified {
                return check_i32_var(src);
            }
        }
    }
    None
}

fn narrow_one_loop(f: &mut Function) -> bool {
    let n_blocks = f.blocks.len();
    let n_vars = f.vars.len();
    if n_blocks < 2 || n_vars == 0 || !cfg::goes_back(f) {
        return false;
    }

    let preds = cfg::preds(f, false);
    let dom = cfg::dominators(n_blocks, &preds);
    let liv = live::liveness(f);

    let defs = cfg::def_counts(f);
    let mut uses = vec![0u32; n_vars];
    let mut single_def_const: HashMap<Var, f64> = HashMap::default();
    let mut single_def_i32_conv: HashMap<Var, Var> = HashMap::default();

    for block in &f.blocks {
        for inst in &block.insts {
            if let Some(d) = inst.def() {
                match *inst {
                    Inst::Const {
                        value: Const::F64(x),
                        ..
                    } => {
                        single_def_const.insert(d, x);
                    }
                    Inst::Convert {
                        op: ConvOp::I32ToF64,
                        src,
                        ..
                    } => {
                        single_def_i32_conv.insert(d, src);
                    }
                    _ => {}
                }
            }
            inst.uses(|v| uses[v.0 as usize] += 1);
        }
        block.term.uses(|v| uses[v.0 as usize] += 1);
    }

    for head in 0..n_blocks {
        if preds[head].len() != 2 {
            continue;
        }
        let (p0, p1) = (preds[head][0], preds[head][1]);
        let (pre, latch) = if cfg::dominates(&dom, head, p1) && !cfg::dominates(&dom, head, p0) {
            (p0, p1)
        } else if cfg::dominates(&dom, head, p0) && !cfg::dominates(&dom, head, p1) {
            (p1, p0)
        } else {
            continue;
        };

        if f.blocks[pre].term != Terminator::Jump(BlockId(head as u32)) {
            continue;
        }
        if f.blocks[latch].term != Terminator::Jump(BlockId(head as u32)) {
            continue;
        }

        // Collect natural loop blocks via backward BFS from `latch` to `head`.
        let loop_blocks = natural_loop(&preds, head, latch);

        // Verify single-entry natural loop (every non-head block has all preds
        // inside `loop_blocks`).
        let single_entry = loop_blocks
            .iter()
            .all(|&b| b == head || preds[b].iter().all(|p| loop_blocks.contains(p)));
        if !single_entry {
            continue;
        }

        let Terminator::Branch { cond, then, else_ } = f.blocks[head].term else {
            continue;
        };
        let then_b = then.0 as usize;
        let else_b = else_.0 as usize;
        // Require `then` to enter the loop and `else_` to exit (avoids NaN
        // inversion subtleties).
        if !loop_blocks.contains(&then_b) || loop_blocks.contains(&else_b) {
            continue;
        }

        let Some((cmp_idx, raw_op, raw_lhs, raw_rhs)) = parse_header_cmp(f, head, cond) else {
            continue;
        };

        // Try both `(lhs = idx, rhs = limit)` and swapped `(rhs = idx, lhs =
        // limit)`.
        let Some(orientations) = cmp_orientations(raw_op, raw_lhs, raw_rhs) else {
            continue;
        };

        for (idx, limit, inclusive, ascending) in orientations {
            if idx == limit {
                continue;
            }
            if f.vars[idx.0 as usize] != MTy::F64 || f.vars[limit.0 as usize] != MTy::F64 {
                continue;
            }

            // Ensure `idx` is defined ONLY in `latch` inside `loop_blocks`.
            if !defined_only_in_latch(f, &loop_blocks, latch, idx) {
                continue;
            }

            // Reject if any exception handler reachable from inside the loop
            // reads `idx`.
            let handler_uses_idx = loop_blocks.iter().any(|&bi| {
                f.blocks[bi]
                    .handler
                    .is_some_and(|(h, _)| liv.live_in[h.0 as usize].contains(idx))
            });
            if handler_uses_idx {
                continue;
            }

            let Some(latch_pat) =
                resolve_latch_step(f, latch, idx, &defs, &uses, &single_def_const)
            else {
                continue;
            };
            if ascending && latch_pat.step <= 0 {
                continue;
            }
            if !ascending && latch_pat.step >= 0 {
                continue;
            }

            let Some(init_kind) =
                resolve_init(f, pre, idx, &defs, &single_def_const, &single_def_i32_conv)
            else {
                continue;
            };

            let Some(limit_kind) = resolve_limit(
                f,
                head,
                cmp_idx,
                limit,
                &loop_blocks,
                &defs,
                &single_def_const,
                &single_def_i32_conv,
                latch_pat.step,
                inclusive,
            ) else {
                continue;
            };

            // Check all exit targets outside `loop_blocks`: if `idx` is live-in
            // at an exit target `s`, every predecessor of `s` must be inside
            // `loop_blocks` so we can materialize `idx` once at the top of `s`.
            let Some(live_exits) = loop_live_exits(f, &preds, &liv, &loop_blocks, idx) else {
                continue;
            };

            // Count integer-friendly vs f64 uses of `idx` inside the loop
            // (excluding the header compare and latch increment).
            let (int_uses, f64_uses) = count_idx_uses(
                f,
                &loop_blocks,
                idx,
                (head, cmp_idx),
                (latch, latch_pat.bin_idx),
            );

            // Profitable when we eliminate at least one `ToIndex`/`F64ToI32`
            // or when `idx` needs zero `I32ToF64` materializations in the loop.
            if int_uses == 0 && f64_uses > 0 {
                continue;
            }

            // All checks passed! Perform the narrowing rewrite.
            let i_i32 = Var(f.vars.len() as u32);
            f.vars.push(MTy::I32);

            // 1. Initialize `i_i32` at the end of `pre`.
            init_narrowed(f, pre, i_i32, init_kind);

            // 2. Rewrite header compare to `MTy::I32`.
            let cmp_op = match (ascending, inclusive) {
                (true, false) => CmpOp::Lt,
                (true, true) => CmpOp::Le,
                (false, false) => CmpOp::Gt,
                (false, true) => CmpOp::Ge,
            };
            rewrite_header_cmp(f, head, cmp_idx, cond, cmp_op, i_i32, limit_kind);

            // 3. Rewrite latch increment to `MTy::I32`.
            rewrite_latch(f, latch, &latch_pat, i_i32);

            // 4. Rewrite uses of `idx` inside all `loop_blocks`.
            rewrite_idx_uses(f, loop_blocks, idx, i_i32);

            // 5. Materialize `idx` on entry to any exit block where `idx` is
            //    live.
            materialize_at_exits(f, live_exits, idx, i_i32);

            return true;
        }
    }

    false
}

/// The two readings `(idx, limit, inclusive, ascending)` of the header compare
/// `raw_lhs raw_op raw_rhs`; `None` for an operator other than `<`, `<=`, `>`,
/// `>=`.
fn cmp_orientations(
    raw_op: CmpOp,
    raw_lhs: Var,
    raw_rhs: Var,
) -> Option<[(Var, Var, bool, bool); 2]> {
    let orientations = match raw_op {
        CmpOp::Lt => [
            (raw_lhs, raw_rhs, false, true),
            (raw_rhs, raw_lhs, false, false),
        ],
        CmpOp::Le => [
            (raw_lhs, raw_rhs, true, true),
            (raw_rhs, raw_lhs, true, false),
        ],
        CmpOp::Gt => [
            (raw_lhs, raw_rhs, false, false),
            (raw_rhs, raw_lhs, false, true),
        ],
        CmpOp::Ge => [
            (raw_lhs, raw_rhs, true, false),
            (raw_rhs, raw_lhs, true, true),
        ],
        _ => return None,
    };
    Some(orientations)
}

/// Step 1 of the narrowing: initializes `i_i32` at the end of `pre`.
fn init_narrowed(f: &mut Function, pre: usize, i_i32: Var, init_kind: InitKind) {
    let pre_loc = f.blocks[pre].term_loc;
    match init_kind {
        InitKind::Const(c) => f.blocks[pre].insts.push(Inst::Const {
            dst: i_i32,
            value: Const::I32(c),
        }),
        InitKind::I32Var(v) => f.blocks[pre].insts.push(Inst::Copy { dst: i_i32, src: v }),
    }
    if !f.blocks[pre].locs.is_empty() {
        f.blocks[pre].locs.push(pre_loc);
    }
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
fn loop_live_exits(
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
fn count_idx_uses(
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

/// Step 2 of the narrowing: rewrites the header compare `cond` at `cmp_idx` to
/// compare `i_i32` with the `I32` limit.
fn rewrite_header_cmp(
    f: &mut Function,
    head: usize,
    cmp_idx: usize,
    cond: Var,
    cmp_op: CmpOp,
    i_i32: Var,
    limit_kind: LimitKind,
) {
    match limit_kind {
        LimitKind::I32Var(lim_v) => {
            f.blocks[head].insts[cmp_idx] = Inst::Compare {
                dst: cond,
                op: cmp_op,
                ty: MTy::I32,
                lhs: i_i32,
                rhs: lim_v,
            };
        }
        LimitKind::Const(c) => {
            let lim_v = Var(f.vars.len() as u32);
            f.vars.push(MTy::I32);
            let cmp_loc = f.blocks[head].loc_at(cmp_idx);
            f.blocks[head].insts[cmp_idx] = Inst::Compare {
                dst: cond,
                op: cmp_op,
                ty: MTy::I32,
                lhs: i_i32,
                rhs: lim_v,
            };
            f.blocks[head].insts.insert(
                cmp_idx,
                Inst::Const {
                    dst: lim_v,
                    value: Const::I32(c),
                },
            );
            if f.blocks[head].locs.len() >= cmp_idx {
                f.blocks[head].locs.insert(cmp_idx, cmp_loc);
            }
        }
    }
}

/// Step 3 of the narrowing: rewrites the latch increment to an `I32` add of
/// the step to `i_i32`, dropping the dead copy into the old `f64` variable.
fn rewrite_latch(f: &mut Function, latch: usize, latch_pat: &LatchPattern, i_i32: Var) {
    let step_v = Var(f.vars.len() as u32);
    f.vars.push(MTy::I32);
    let old_latch_locs = std::mem::take(&mut f.blocks[latch].locs);
    let mut new_latch = Vec::with_capacity(f.blocks[latch].insts.len() + 1);
    let mut new_latch_locs = Vec::with_capacity(old_latch_locs.len() + 1);
    for (ii, inst) in f.blocks[latch].insts.drain(..).enumerate() {
        let loc = old_latch_locs.get(ii).copied().unwrap_or(SourceLoc::NONE);
        if ii == latch_pat.bin_idx {
            new_latch.push(Inst::Const {
                dst: step_v,
                value: Const::I32(latch_pat.step),
            });
            new_latch.push(Inst::Binary {
                dst: i_i32,
                op: BinOp::Add,
                ty: MTy::I32,
                lhs: i_i32,
                rhs: step_v,
            });
        } else if latch_pat.copy_idx == Some(ii) {
            // Dead copy into old `f64` `idx`; drop it.
        } else {
            new_latch.push(inst);
        }
        new_latch_locs.resize(new_latch.len(), loc);
    }
    f.blocks[latch].insts = new_latch;
    f.blocks[latch].locs = new_latch_locs;
}

/// Step 4 of the narrowing: rewrites the uses of `idx` in `loop_blocks` to
/// `i_i32` (index conversions become copies; other uses get an `I32ToF64`
/// conversion).
fn rewrite_idx_uses(f: &mut Function, loop_blocks: HashSet<usize>, idx: Var, i_i32: Var) {
    let mut sorted_loop: Vec<usize> = loop_blocks.into_iter().collect();
    sorted_loop.sort_unstable();
    for bi in sorted_loop {
        let old_locs = std::mem::take(&mut f.blocks[bi].locs);
        let mut new_insts = Vec::with_capacity(f.blocks[bi].insts.len());
        let mut new_locs = Vec::with_capacity(old_locs.len());
        for (ii, inst) in f.blocks[bi].insts.drain(..).enumerate() {
            let loc = old_locs.get(ii).copied().unwrap_or(SourceLoc::NONE);
            match inst {
                Inst::ToIndex { dst, src } if src == idx => {
                    new_insts.push(Inst::Copy { dst, src: i_i32 });
                }
                Inst::Convert {
                    dst,
                    op: ConvOp::F64ToI32,
                    src,
                } if src == idx => {
                    new_insts.push(Inst::Copy { dst, src: i_i32 });
                }
                mut other => {
                    let mut uses_idx = false;
                    other.uses(|v| {
                        if v == idx {
                            uses_idx = true;
                        }
                    });
                    if uses_idx {
                        let tmp = Var(f.vars.len() as u32);
                        f.vars.push(MTy::F64);
                        new_insts.push(Inst::Convert {
                            dst: tmp,
                            op: ConvOp::I32ToF64,
                            src: i_i32,
                        });
                        replace_var_in_inst(&mut other, idx, tmp);
                    }
                    new_insts.push(other);
                }
            }
            new_locs.resize(new_insts.len(), loc);
        }
        let mut term_uses_idx = false;
        f.blocks[bi].term.uses(|v| {
            if v == idx {
                term_uses_idx = true;
            }
        });
        if term_uses_idx {
            let tmp = Var(f.vars.len() as u32);
            f.vars.push(MTy::F64);
            new_insts.push(Inst::Convert {
                dst: tmp,
                op: ConvOp::I32ToF64,
                src: i_i32,
            });
            new_locs.push(f.blocks[bi].term_loc);
            replace_var_in_term(&mut f.blocks[bi].term, idx, tmp);
        }
        f.blocks[bi].insts = new_insts;
        f.blocks[bi].locs = new_locs;
    }
}

/// Step 5 of the narrowing: materializes `idx` from `i_i32` on entry to the
/// exit blocks where it is live.
fn materialize_at_exits(f: &mut Function, live_exits: HashSet<usize>, idx: Var, i_i32: Var) {
    let mut sorted_exits: Vec<usize> = live_exits.into_iter().collect();
    sorted_exits.sort_unstable();
    for s in sorted_exits {
        let first_loc = f.blocks[s].loc_at(0);
        f.blocks[s].insts.insert(
            0,
            Inst::Convert {
                dst: idx,
                op: ConvOp::I32ToF64,
                src: i_i32,
            },
        );
        if !f.blocks[s].locs.is_empty() {
            f.blocks[s].locs.insert(0, first_loc);
        }
    }
}

/// Replaces the uses of `from` in `inst` with `to`.
fn replace_var_in_inst(inst: &mut Inst, from: Var, to: Var) {
    inst.uses_mut(|v| {
        if *v == from {
            *v = to;
        }
    });
}

/// Replaces the uses of `from` in `term` with `to`.
fn replace_var_in_term(term: &mut Terminator, from: Var, to: Var) {
    term.uses_mut(|v| {
        if *v == from {
            *v = to;
        }
    });
}

/// Narrows `F64` loop induction variables that [`narrow_int_loops`] cannot
/// prove `i32`-safe at compile time, by versioning the loop: guards in the
/// preheader check at run time that the initial value and step are `i32`
/// integers and that the (loop-invariant) limit keeps every value in range;
/// if so the loop runs with an `I32` counter, otherwise an unchanged copy of
/// the loop runs. Handles `for (let i = 0; i < n; i++)` with a parameter `n`,
/// `for (let j = i * 2; j <= n; j += i)` and similar (design doc 1.3).
///
/// Returns whether anything changed and, by function, the blocks of the
/// fallback copies.
pub fn version_int_loops(prog: &mut Program) -> (bool, Vec<HashSet<usize>>) {
    let versioned = par::map_mut(&mut prog.funcs, |_, f| {
        let mut changed = false;
        // Blocks of fallback copies: their loops are not versioned again.
        let mut cold = HashSet::default();
        let size: usize = f.blocks.iter().map(|b| b.insts.len()).sum();
        if size <= MAX_VERSIONED_FUNC_INSTS {
            for _ in 0..8 {
                if !version_one_loop(f, &mut cold) {
                    break;
                }
                changed = true;
            }
        }
        (changed, cold)
    });
    let changed = versioned.iter().any(|v| v.0);
    (changed, versioned.into_iter().map(|v| v.1).collect())
}

/// Functions larger than this are not versioned (code size).
const MAX_VERSIONED_FUNC_INSTS: usize = 20_000;
/// Loops larger than this are not versioned (code size).
const MAX_VERSIONED_LOOP_INSTS: usize = 400;

/// The step of a versioned loop.
#[derive(Clone, Copy)]
enum VStep {
    /// A constant (positive for ascending loops).
    Const(i32),
    /// A loop-invariant `F64` variable; `neg`: the latch subtracts it.
    Var(Var, bool),
}

/// The latch update `idx = idx +/- step` of a versioned loop.
struct VLatch {
    bin_idx: usize,
    copy_idx: Option<usize>,
    step: VStep,
}

fn defined_in(f: &Function, blocks: &HashSet<usize>, v: Var) -> bool {
    blocks.iter().any(|&bi| {
        f.blocks[bi].insts.iter().any(|i| i.def() == Some(v))
            || f.blocks[bi].handler.is_some_and(|(_, c)| c == v)
    })
}

fn resolve_versioned_latch(
    f: &Function,
    latch: usize,
    idx: Var,
    loop_blocks: &HashSet<usize>,
    defs: &[u32],
    uses: &[u32],
    single_def_const: &HashMap<Var, f64>,
) -> Option<VLatch> {
    if let Some(p) = resolve_latch_step(f, latch, idx, defs, uses, single_def_const) {
        return Some(VLatch {
            bin_idx: p.bin_idx,
            copy_idx: p.copy_idx,
            step: VStep::Const(p.step),
        });
    }
    let insts = &f.blocks[latch].insts;
    let def_idx = insts.iter().position(|i| i.def() == Some(idx))?;
    if insts[def_idx + 1..].iter().any(|i| i.def() == Some(idx)) {
        return None;
    }
    for inst in &insts[def_idx + 1..] {
        let mut used = false;
        inst.uses(|v| used |= v == idx);
        if used {
            return None;
        }
    }
    let (bin_idx, copy_idx) = match insts[def_idx] {
        Inst::Binary { dst, .. } if dst == idx => (def_idx, None),
        Inst::Copy { dst, src } if dst == idx => {
            if defs[src.0 as usize] != 1 || uses[src.0 as usize] != 1 {
                return None;
            }
            let b = insts[..def_idx]
                .iter()
                .rposition(|i| i.def() == Some(src))?;
            if insts[b + 1..def_idx].iter().any(|i| i.def() == Some(idx)) {
                return None;
            }
            (b, Some(def_idx))
        }
        _ => return None,
    };
    let Inst::Binary {
        op,
        ty: MTy::F64,
        lhs,
        rhs,
        ..
    } = insts[bin_idx]
    else {
        return None;
    };
    let (s, neg) = match op {
        BinOp::Add if lhs == idx && rhs != idx => (rhs, false),
        BinOp::Add if rhs == idx && lhs != idx => (lhs, false),
        BinOp::Sub if lhs == idx && rhs != idx => (rhs, true),
        _ => return None,
    };
    if f.vars[s.0 as usize] != MTy::F64 || defined_in(f, loop_blocks, s) {
        return None;
    }
    Some(VLatch {
        bin_idx,
        copy_idx,
        step: VStep::Var(s, neg),
    })
}

/// Builds the guards and transformations of one versioned loop.
/// Whether `x` is not `-0` before instruction `at` of block `b`: its last
/// definition there is a conversion from an integer, a constant other than
/// `-0` or a sum with such an operand (`a + b` is `-0` only when both are,
/// `a - b` only when `a` is).
fn not_neg_zero(f: &Function, b: usize, at: usize, x: Var, depth: u32) -> bool {
    if depth == 0 {
        return false;
    }
    let insts = &f.blocks[b].insts[..at];
    let Some(k) = insts.iter().rposition(|i| i.def() == Some(x)) else {
        // A constant defined once in the function.
        if cfg::def_counts(f)[x.0 as usize] != 1 || f.params.contains(&x) {
            return false;
        }
        return f.blocks.iter().flat_map(|b| &b.insts).any(|i| {
            matches!(i, Inst::Const { dst, value: Const::F64(c) }
                if *dst == x && !(*c == 0.0 && c.is_sign_negative()))
        });
    };
    match &insts[k] {
        Inst::Const {
            value: Const::F64(c),
            ..
        } => !(*c == 0.0 && c.is_sign_negative()),
        Inst::Convert {
            op: ConvOp::I32ToF64 | ConvOp::U32ToF64 | ConvOp::I64ToF64,
            ..
        } => true,
        Inst::Binary {
            op: BinOp::Add,
            ty: MTy::F64,
            lhs,
            rhs,
            ..
        } => not_neg_zero(f, b, k, *lhs, depth - 1) || not_neg_zero(f, b, k, *rhs, depth - 1),
        Inst::Binary {
            op: BinOp::Sub,
            ty: MTy::F64,
            lhs,
            ..
        } => not_neg_zero(f, b, k, *lhs, depth - 1),
        Inst::Copy { src, .. } => not_neg_zero(f, b, k, *src, depth - 1),
        _ => false,
    }
}

struct Guards<'a> {
    f: &'a mut Function,
    /// Guard blocks so far: each is `(insts, cond)`.
    steps: Vec<(Vec<Inst>, Var)>,
}

impl Guards<'_> {
    fn var(&mut self, ty: MTy) -> Var {
        let v = Var(self.f.vars.len() as u32);
        self.f.vars.push(ty);
        v
    }

    fn f64_const(&mut self, out: &mut Vec<Inst>, x: f64) -> Var {
        let v = self.var(MTy::F64);
        out.push(Inst::Const {
            dst: v,
            value: Const::F64(x),
        });
        v
    }

    /// `t = ToInt32(x)` with a guard that `x` is exactly `t` (an `i32`
    /// integer, and not `-0` when `no_neg_zero`). Returns `t`.
    fn exact_i32(&mut self, x: Var, no_neg_zero: bool) -> Var {
        let mut insts = Vec::new();
        let t = self.var(MTy::I32);
        let back = self.var(MTy::F64);
        let ok = self.var(MTy::Bool);
        insts.push(Inst::Convert {
            dst: t,
            op: ConvOp::F64ToI32,
            src: x,
        });
        insts.push(Inst::Convert {
            dst: back,
            op: ConvOp::I32ToF64,
            src: t,
        });
        insts.push(Inst::Compare {
            dst: ok,
            op: CmpOp::Eq,
            ty: MTy::F64,
            lhs: back,
            rhs: x,
        });
        self.steps.push((insts, ok));
        if no_neg_zero {
            // `1 / x` is `-Infinity` only for `-0`.
            let mut insts = Vec::new();
            let one = self.f64_const(&mut insts, 1.0);
            let ninf = self.f64_const(&mut insts, f64::NEG_INFINITY);
            let r = self.var(MTy::F64);
            let ok = self.var(MTy::Bool);
            insts.push(Inst::Binary {
                dst: r,
                op: BinOp::Div,
                ty: MTy::F64,
                lhs: one,
                rhs: x,
            });
            insts.push(Inst::Compare {
                dst: ok,
                op: CmpOp::Ne,
                ty: MTy::F64,
                lhs: r,
                rhs: ninf,
            });
            self.steps.push((insts, ok));
        }
        t
    }

    /// A guard `lhs op rhs` on `I32` values.
    fn i32_cmp_const(&mut self, lhs: Var, op: CmpOp, c: i32) {
        let mut insts = Vec::new();
        let k = self.var(MTy::I32);
        let ok = self.var(MTy::Bool);
        insts.push(Inst::Const {
            dst: k,
            value: Const::I32(c),
        });
        insts.push(Inst::Compare {
            dst: ok,
            op,
            ty: MTy::I32,
            lhs,
            rhs: k,
        });
        self.steps.push((insts, ok));
    }
}

fn version_one_loop(f: &mut Function, cold: &mut HashSet<usize>) -> bool {
    let n_blocks = f.blocks.len();
    let n_vars = f.vars.len();
    if n_blocks < 2 || n_vars == 0 || !cfg::goes_back(f) {
        return false;
    }
    let preds = cfg::preds(f, false);
    let dom = cfg::dominators(n_blocks, &preds);
    let liv = live::liveness(f);
    let defs = cfg::def_counts(f);
    let mut uses = vec![0u32; n_vars];
    let mut single_def_const: HashMap<Var, f64> = HashMap::default();
    let mut single_def_i32_conv: HashMap<Var, Var> = HashMap::default();
    for block in &f.blocks {
        for inst in &block.insts {
            if let Some(d) = inst.def() {
                match *inst {
                    Inst::Const {
                        value: Const::F64(x),
                        ..
                    } => {
                        single_def_const.insert(d, x);
                    }
                    Inst::Convert {
                        op: ConvOp::I32ToF64,
                        src,
                        ..
                    } => {
                        single_def_i32_conv.insert(d, src);
                    }
                    _ => {}
                }
            }
            inst.uses(|v| uses[v.0 as usize] += 1);
        }
        block.term.uses(|v| uses[v.0 as usize] += 1);
    }

    // Inner loops first: an outer counter is then still an invariant `F64`
    // variable inside the inner loop (usable as its step or limit).
    for head in (0..n_blocks).rev() {
        if cold.contains(&head) || preds[head].len() != 2 {
            continue;
        }
        let (p0, p1) = (preds[head][0], preds[head][1]);
        let (pre, latch) = if cfg::dominates(&dom, head, p1) && !cfg::dominates(&dom, head, p0) {
            (p0, p1)
        } else if cfg::dominates(&dom, head, p0) && !cfg::dominates(&dom, head, p1) {
            (p1, p0)
        } else {
            continue;
        };
        if f.blocks[pre].term != Terminator::Jump(BlockId(head as u32))
            || f.blocks[latch].term != Terminator::Jump(BlockId(head as u32))
        {
            continue;
        }
        let loop_blocks = natural_loop(&preds, head, latch);
        if !loop_blocks
            .iter()
            .all(|&b| b == head || preds[b].iter().all(|p| loop_blocks.contains(p)))
        {
            continue;
        }
        let loop_size: usize = loop_blocks.iter().map(|&b| f.blocks[b].insts.len()).sum();
        if loop_size > MAX_VERSIONED_LOOP_INSTS {
            continue;
        }
        let Terminator::Branch { cond, then, else_ } = f.blocks[head].term else {
            continue;
        };
        if !loop_blocks.contains(&(then.0 as usize)) || loop_blocks.contains(&(else_.0 as usize)) {
            continue;
        }
        let Some((cmp_idx, raw_op, raw_lhs, raw_rhs)) = parse_header_cmp(f, head, cond) else {
            continue;
        };
        let Some(orientations) = cmp_orientations(raw_op, raw_lhs, raw_rhs) else {
            continue;
        };
        for (idx, limit, inclusive, ascending) in orientations {
            if idx == limit
                || f.vars[idx.0 as usize] != MTy::F64
                || f.vars[limit.0 as usize] != MTy::F64
                || !defined_only_in_latch(f, &loop_blocks, latch, idx)
            {
                continue;
            }
            if loop_blocks.iter().any(|&bi| {
                f.blocks[bi]
                    .handler
                    .is_some_and(|(h, _)| liv.live_in[h.0 as usize].contains(idx))
            }) {
                continue;
            }
            let Some(vl) = resolve_versioned_latch(
                f,
                latch,
                idx,
                &loop_blocks,
                &defs,
                &uses,
                &single_def_const,
            ) else {
                continue;
            };
            if let VStep::Const(k) = vl.step {
                if (ascending && k <= 0) || (!ascending && k >= 0) {
                    continue;
                }
            }
            // The limit: exact as in `narrow_int_loops` (constant step only),
            // otherwise a loop-invariant variable checked by a guard.
            let exact_limit = match vl.step {
                VStep::Const(k) => resolve_limit(
                    f,
                    head,
                    cmp_idx,
                    limit,
                    &loop_blocks,
                    &defs,
                    &single_def_const,
                    &single_def_i32_conv,
                    k,
                    inclusive,
                ),
                VStep::Var(..) => None,
            };
            if exact_limit.is_none() && defined_in(f, &loop_blocks, limit) {
                continue;
            }
            let init = resolve_init(f, pre, idx, &defs, &single_def_const, &single_def_i32_conv);
            // Narrowed even without index uses: the counter's `f64` uses
            // are then integers in `i32` range (see `int_arith`).
            apply_versioning(
                f,
                cold,
                VLoop {
                    pre,
                    head,
                    latch,
                    cmp_idx,
                    cond,
                    idx,
                    limit,
                    ascending,
                    inclusive,
                    loop_blocks,
                    latch_pat: vl,
                    init,
                    exact_limit,
                },
                &liv,
            );
            return true;
        }
    }
    false
}

struct VLoop {
    pre: usize,
    head: usize,
    latch: usize,
    cmp_idx: usize,
    cond: Var,
    idx: Var,
    limit: Var,
    ascending: bool,
    inclusive: bool,
    loop_blocks: HashSet<usize>,
    latch_pat: VLatch,
    init: Option<InitKind>,
    exact_limit: Option<LimitKind>,
}

fn apply_versioning(f: &mut Function, cold: &mut HashSet<usize>, l: VLoop, liv: &live::Liveness) {
    let head_loc = f.blocks[l.head].term_loc;
    let pre_handler = f.blocks[l.pre].handler;
    let i_i32 = Var(f.vars.len() as u32);
    f.vars.push(MTy::I32);

    // Exit edges where `idx` is live (before any block is added).
    let mut sorted_loop: Vec<usize> = l.loop_blocks.iter().copied().collect();
    sorted_loop.sort_unstable();
    let mut live_edges = Vec::new();
    for &bi in &sorted_loop {
        let succs: Vec<usize> = match f.blocks[bi].term {
            Terminator::Jump(t) => vec![t.0 as usize],
            Terminator::Branch { then, else_, .. } => vec![then.0 as usize, else_.0 as usize],
            _ => vec![],
        };
        for s in succs {
            if !l.loop_blocks.contains(&s) && liv.live_in[s].contains(l.idx) {
                live_edges.push((bi, s));
            }
        }
    }

    let mut g = Guards {
        f,
        steps: Vec::new(),
    };
    // Initial value.
    let init_insts = match l.init {
        Some(InitKind::Const(c)) => vec![Inst::Const {
            dst: i_i32,
            value: Const::I32(c),
        }],
        Some(InitKind::I32Var(v)) => vec![Inst::Copy { dst: i_i32, src: v }],
        None => {
            let n = g.f.blocks[l.pre].insts.len();
            let maybe_neg_zero = !not_neg_zero(g.f, l.pre, n, l.idx, 4);
            let t = g.exact_i32(l.idx, maybe_neg_zero);
            vec![Inst::Copy { dst: i_i32, src: t }]
        }
    };
    // Step: a variable step must be an `i32` integer of the loop's direction.
    let mut step_i32 = None;
    let max_step_f64 = match l.latch_pat.step {
        VStep::Const(k) => {
            let mut insts = Vec::new();
            let v = g.f64_const(&mut insts, f64::from(k.unsigned_abs()));
            // No guard: the constant is attached to the first guard block.
            g.steps.push((insts, Var(u32::MAX)));
            v
        }
        VStep::Var(s, neg) => {
            let t = g.exact_i32(s, false);
            // Effective step `+t` (or `-t`): positive when ascending.
            let positive = l.ascending != neg;
            if positive {
                g.i32_cmp_const(t, CmpOp::Ge, 1);
            } else {
                g.i32_cmp_const(t, CmpOp::Le, -1);
            }
            step_i32 = Some(t);
            if positive {
                s
            } else {
                // `|s|` = `-s`.
                let mut insts = Vec::new();
                let zero = g.f64_const(&mut insts, 0.0);
                let a = g.var(MTy::F64);
                insts.push(Inst::Binary {
                    dst: a,
                    op: BinOp::Sub,
                    ty: MTy::F64,
                    lhs: zero,
                    rhs: s,
                });
                g.steps.push((insts, Var(u32::MAX)));
                a
            }
        }
    };
    // Limit: every value stays in `i32` (the last value is at most one step
    // past the limit).
    let mut guarded_limit = None;
    if l.exact_limit.is_none() {
        let mut insts = Vec::new();
        let bound = g.var(MTy::F64);
        let ok = g.var(MTy::Bool);
        if l.ascending {
            // limit + |step| <= i32::MAX
            insts.push(Inst::Binary {
                dst: bound,
                op: BinOp::Add,
                ty: MTy::F64,
                lhs: l.limit,
                rhs: max_step_f64,
            });
            let k = g.f64_const(&mut insts, f64::from(i32::MAX));
            insts.push(Inst::Compare {
                dst: ok,
                op: CmpOp::Le,
                ty: MTy::F64,
                lhs: bound,
                rhs: k,
            });
        } else {
            // limit - |step| >= i32::MIN
            insts.push(Inst::Binary {
                dst: bound,
                op: BinOp::Sub,
                ty: MTy::F64,
                lhs: l.limit,
                rhs: max_step_f64,
            });
            let k = g.f64_const(&mut insts, f64::from(i32::MIN));
            insts.push(Inst::Compare {
                dst: ok,
                op: CmpOp::Ge,
                ty: MTy::F64,
                lhs: bound,
                rhs: k,
            });
        }
        g.steps.push((insts, ok));
        // The other side of `i32` range, so that the rounded limit converts
        // exactly; then an `I32` limit: for an integer `i`, `i < n` is
        // `i < ceil(n)`, `i <= n` is `i <= floor(n)`, `i > n` is
        // `i > floor(n)` and `i >= n` is `i >= ceil(n)`.
        let mut insts = Vec::new();
        let ok = g.var(MTy::Bool);
        let (k, op) = if l.ascending {
            (f64::from(i32::MIN), CmpOp::Ge)
        } else {
            (f64::from(i32::MAX), CmpOp::Le)
        };
        let k = g.f64_const(&mut insts, k);
        insts.push(Inst::Compare {
            dst: ok,
            op,
            ty: MTy::F64,
            lhs: l.limit,
            rhs: k,
        });
        g.steps.push((insts, ok));
        let mut insts = Vec::new();
        let rounded = g.var(MTy::F64);
        let lim = g.var(MTy::I32);
        let round = if l.ascending != l.inclusive {
            MathOp::Ceil
        } else {
            MathOp::Floor
        };
        insts.push(Inst::Math {
            dst: rounded,
            op: round,
            a: l.limit,
            b: l.limit,
        });
        insts.push(Inst::Convert {
            dst: lim,
            op: ConvOp::F64ToI32,
            src: rounded,
        });
        g.steps.push((insts, Var(u32::MAX)));
        guarded_limit = Some(lim);
    }
    let steps = std::mem::take(&mut g.steps);
    let f = g.f;

    // Fallback: an unchanged copy of the loop.
    let has_guard = steps.iter().any(|(_, c)| c.0 != u32::MAX);
    let mut map: HashMap<usize, usize> = HashMap::default();
    if has_guard {
        let base = f.blocks.len();
        for (k, &bi) in sorted_loop.iter().enumerate() {
            map.insert(bi, base + k);
        }
        for &bi in &sorted_loop {
            let mut b = f.blocks[bi].clone();
            remap_block(&mut b, &map);
            f.blocks.push(b);
            cold.insert(map[&bi]);
        }
    }

    // Guard chain: pre -> g1 -> ... -> head, each failing to the copy.
    let mut pending: Vec<Inst> = Vec::new();
    let mut cur = l.pre;
    for (insts, ok) in steps {
        pending.extend(insts);
        if ok.0 == u32::MAX {
            continue;
        }
        push_insts(f, cur, std::mem::take(&mut pending));
        let next = f.blocks.len();
        f.blocks.push(Block {
            insts: Vec::new(),
            locs: Vec::new(),
            term: Terminator::Jump(BlockId(l.head as u32)),
            term_loc: head_loc,
            handler: pre_handler,
        });
        f.blocks[cur].term = Terminator::Branch {
            cond: ok,
            then: BlockId(next as u32),
            else_: BlockId(map[&l.head] as u32),
        };
        cur = next;
    }
    pending.extend(init_insts);
    push_insts(f, cur, pending);

    // Header compare.
    if let Some(k) = l.exact_limit.or(guarded_limit.map(LimitKind::I32Var)) {
        let cmp_op = match (l.ascending, l.inclusive) {
            (true, false) => CmpOp::Lt,
            (true, true) => CmpOp::Le,
            (false, false) => CmpOp::Gt,
            (false, true) => CmpOp::Ge,
        };
        rewrite_header_cmp(f, l.head, l.cmp_idx, l.cond, cmp_op, i_i32, k);
    }
    // Latch.
    match (l.latch_pat.step, step_i32) {
        (VStep::Const(k), _) => rewrite_latch(
            f,
            l.latch,
            &LatchPattern {
                bin_idx: l.latch_pat.bin_idx,
                copy_idx: l.latch_pat.copy_idx,
                step: k,
            },
            i_i32,
        ),
        (VStep::Var(_, neg), Some(t)) => {
            let insts = &mut f.blocks[l.latch].insts;
            insts[l.latch_pat.bin_idx] = Inst::Binary {
                dst: i_i32,
                op: if neg { BinOp::Sub } else { BinOp::Add },
                ty: MTy::I32,
                lhs: i_i32,
                rhs: t,
            };
            if let Some(c) = l.latch_pat.copy_idx {
                // The copy into the old variable is dead; keep the slot.
                insts[c] = Inst::Copy {
                    dst: i_i32,
                    src: i_i32,
                };
            }
        }
        (VStep::Var(..), None) => unreachable!("variable step without a guard"),
    }
    // Other uses.
    rewrite_idx_uses(f, l.loop_blocks, l.idx, i_i32);
    // Exits where `idx` is live: materialize it on the edge.
    for (bi, s) in live_edges {
        let land = f.blocks.len();
        f.blocks.push(Block {
            insts: vec![Inst::Convert {
                dst: l.idx,
                op: ConvOp::I32ToF64,
                src: i_i32,
            }],
            locs: Vec::new(),
            term: Terminator::Jump(BlockId(s as u32)),
            term_loc: f.blocks[bi].term_loc,
            handler: f.blocks[bi].handler,
        });
        let to = BlockId(s as u32);
        let land = BlockId(land as u32);
        match &mut f.blocks[bi].term {
            Terminator::Jump(t) if *t == to => *t = land,
            Terminator::Branch { then, else_, .. } => {
                if *then == to {
                    *then = land;
                }
                if *else_ == to {
                    *else_ = land;
                }
            }
            _ => {}
        }
    }
}

/// Appends `insts` to block `b` (keeping `locs` parallel).
fn push_insts(f: &mut Function, b: usize, insts: Vec<Inst>) {
    let block = &mut f.blocks[b];
    let loc = block.term_loc;
    let keep_locs = !block.locs.is_empty() || block.insts.is_empty();
    for inst in insts {
        block.insts.push(inst);
        if keep_locs {
            block.locs.push(loc);
        }
    }
}

/// Retargets the block references of `b` through `map`.
fn remap_block(b: &mut Block, map: &HashMap<usize, usize>) {
    let re = |t: &mut BlockId| {
        if let Some(&n) = map.get(&(t.0 as usize)) {
            *t = BlockId(n as u32);
        }
    };
    match &mut b.term {
        Terminator::Jump(t) => re(t),
        Terminator::Branch { then, else_, .. } => {
            re(then);
            re(else_);
        }
        _ => {}
    }
    if let Some((h, _)) = &mut b.handler {
        re(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DynRet, DynSig, ElemKind, FuncId, PrimKind};

    fn make_prog(f: Function) -> Program {
        Program {
            funcs: vec![f],
            errors: None,
            classes: vec![],
            n_ifaces: 0,
            ifaces: Vec::new(),
            itables: vec![],
            array_types: Vec::new(),
            globals: vec![],
            strings: vec![],
            init: FuncId(0),
            hosts: vec![],
            casts: vec![],
            types: vec![],
            n_ics: 0,
            key_lists: vec![],
            source_files: vec![],
            inline_locs: vec![],
        }
    }

    #[test]
    fn narrows_f64_array_loop_and_eliminates_to_index() {
        // function sum(a: number[]): number {
        //   let s = 0.0;
        //   for (let i = 0.0; i < a.length; i = i + 1.0) s += a[ToIndex(i)];
        //   return s;
        // }
        let f = Function {
            non_null: Vec::new(),
            name: "sum".into(),
            params: vec![Var(0)],
            ret: Some(MTy::F64),
            vars: vec![
                MTy::Ref,  // v0: a
                MTy::F64,  // v1: s
                MTy::F64,  // v2: i
                MTy::I32,  // v3: len_i32
                MTy::F64,  // v4: len_f64
                MTy::Bool, // v5: cond
                MTy::I32,  // v6: idx
                MTy::F64,  // v7: elem
                MTy::F64,  // v8: 1.0
            ],
            blocks: vec![
                Block {
                    insts: vec![
                        Inst::Const {
                            dst: Var(1),
                            value: Const::F64(0.0),
                        },
                        Inst::Const {
                            dst: Var(2),
                            value: Const::F64(0.0),
                        },
                    ],
                    term: Terminator::Jump(BlockId(1)),
                    handler: None,
                    locs: vec![],
                    term_loc: SourceLoc::NONE,
                },
                Block {
                    insts: vec![
                        Inst::ArrayLen {
                            dst: Var(3),
                            array: Var(0),
                        },
                        Inst::Convert {
                            dst: Var(4),
                            op: ConvOp::I32ToF64,
                            src: Var(3),
                        },
                        Inst::Compare {
                            dst: Var(5),
                            op: CmpOp::Lt,
                            ty: MTy::F64,
                            lhs: Var(2),
                            rhs: Var(4),
                        },
                    ],
                    term: Terminator::Branch {
                        cond: Var(5),
                        then: BlockId(2),
                        else_: BlockId(3),
                    },
                    handler: None,
                    locs: vec![],
                    term_loc: SourceLoc::NONE,
                },
                Block {
                    insts: vec![
                        Inst::ToIndex {
                            dst: Var(6),
                            src: Var(2),
                        },
                        Inst::ArrayGet {
                            dst: Var(7),
                            array: Var(0),
                            index: Var(6),
                            elem: ElemKind::F64,
                            checked: true,
                        },
                        Inst::Binary {
                            dst: Var(1),
                            op: BinOp::Add,
                            ty: MTy::F64,
                            lhs: Var(1),
                            rhs: Var(7),
                        },
                        Inst::Const {
                            dst: Var(8),
                            value: Const::F64(1.0),
                        },
                        Inst::Binary {
                            dst: Var(2),
                            op: BinOp::Add,
                            ty: MTy::F64,
                            lhs: Var(2),
                            rhs: Var(8),
                        },
                    ],
                    term: Terminator::Jump(BlockId(1)),
                    handler: None,
                    locs: vec![],
                    term_loc: SourceLoc::NONE,
                },
                Block {
                    insts: vec![],
                    term: Terminator::Return(Some(Var(1))),
                    handler: None,
                    locs: vec![],
                    term_loc: SourceLoc::NONE,
                },
            ],
            captures: None,
            dyn_sig: DynSig {
                params: vec![],
                ret: DynRet::Prim(PrimKind::F64),
                rest: false,
                types: Vec::new(),
            },
            source: SourceLoc::NONE,
        };
        let mut prog = make_prog(f);
        assert!(narrow_int_loops(&mut prog));
        crate::fold_constants(&mut prog);
        crate::eliminate_bounds_checks(&mut prog);

        let f = &prog.funcs[0];
        let has_to_index = f
            .blocks
            .iter()
            .flat_map(|b| &b.insts)
            .any(|i| matches!(i, Inst::ToIndex { .. }));
        assert!(!has_to_index, "ToIndex should be eliminated");
        let has_checked_get = f
            .blocks
            .iter()
            .flat_map(|b| &b.insts)
            .any(|i| matches!(i, Inst::ArrayGet { checked: true, .. }));
        assert!(
            !has_checked_get,
            "BCE should prove narrowed i32 loop in-bounds"
        );
    }

    #[test]
    fn skips_overflowing_const_bound() {
        // for (let i = 0.0; i < 3e9; i += 1.0) {} -> exceeds i32::MAX, must NOT
        // narrow.
        let f = Function {
            non_null: Vec::new(),
            name: "big".into(),
            params: vec![],
            ret: None,
            vars: vec![MTy::F64, MTy::F64, MTy::Bool, MTy::F64],
            blocks: vec![
                Block {
                    insts: vec![
                        Inst::Const {
                            dst: Var(0),
                            value: Const::F64(0.0),
                        },
                        Inst::Const {
                            dst: Var(1),
                            value: Const::F64(3_000_000_000.0),
                        },
                    ],
                    term: Terminator::Jump(BlockId(1)),
                    handler: None,
                    locs: vec![],
                    term_loc: SourceLoc::NONE,
                },
                Block {
                    insts: vec![Inst::Compare {
                        dst: Var(2),
                        op: CmpOp::Lt,
                        ty: MTy::F64,
                        lhs: Var(0),
                        rhs: Var(1),
                    }],
                    term: Terminator::Branch {
                        cond: Var(2),
                        then: BlockId(2),
                        else_: BlockId(3),
                    },
                    handler: None,
                    locs: vec![],
                    term_loc: SourceLoc::NONE,
                },
                Block {
                    insts: vec![
                        Inst::Const {
                            dst: Var(3),
                            value: Const::F64(1.0),
                        },
                        Inst::Binary {
                            dst: Var(0),
                            op: BinOp::Add,
                            ty: MTy::F64,
                            lhs: Var(0),
                            rhs: Var(3),
                        },
                    ],
                    term: Terminator::Jump(BlockId(1)),
                    handler: None,
                    locs: vec![],
                    term_loc: SourceLoc::NONE,
                },
                Block {
                    insts: vec![],
                    term: Terminator::Return(None),
                    handler: None,
                    locs: vec![],
                    term_loc: SourceLoc::NONE,
                },
            ],
            captures: None,
            dyn_sig: DynSig {
                params: vec![],
                ret: DynRet::Void,
                rest: false,
                types: Vec::new(),
            },
            source: SourceLoc::NONE,
        };
        let mut prog = make_prog(f);
        assert!(!narrow_int_loops(&mut prog));
    }
}
