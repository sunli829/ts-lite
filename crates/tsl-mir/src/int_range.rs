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

use std::collections::{HashMap, HashSet, VecDeque};

use crate::{
    live, BinOp, BlockId, CmpOp, Const, ConvOp, Function, Inst, MTy, Program, SourceLoc,
    Terminator, Var,
};

/// Narrows provably `i32`-safe `F64` loop induction variables across `prog`.
/// Returns whether any loop was rewritten.
pub fn narrow_int_loops(prog: &mut Program) -> bool {
    let mut changed = false;
    for f in &mut prog.funcs {
        // Loop to allow narrowing nested loops one after another.
        for _ in 0..8 {
            if !narrow_one_loop(f) {
                break;
            }
            changed = true;
        }
    }
    changed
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

fn compute_preds(f: &Function) -> Vec<Vec<usize>> {
    let n = f.blocks.len();
    let mut preds = vec![Vec::new(); n];
    for (bi, b) in f.blocks.iter().enumerate() {
        match b.term {
            Terminator::Jump(t) => preds[t.0 as usize].push(bi),
            Terminator::Branch { then, else_, .. } => {
                preds[then.0 as usize].push(bi);
                if else_ != then {
                    preds[else_.0 as usize].push(bi);
                }
            }
            _ => {}
        }
    }
    preds
}

/// Computes block dominator sets (dense bitsets over `0..n`) for reachable
/// blocks.
fn compute_dominators(n: usize, preds: &[Vec<usize>]) -> Vec<Vec<u64>> {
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

    loop {
        let mut changed = false;
        for b in 1..n {
            if preds[b].is_empty() {
                continue;
            }
            let mut next = vec![u64::MAX; words];
            for &p in &preds[b] {
                for w in 0..words {
                    next[w] &= dom[p][w];
                }
            }
            next[b / 64] |= 1u64 << (b % 64);
            if next != dom[b] {
                dom[b] = next;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    dom
}

fn dominates(dom: &[Vec<u64>], a: usize, b: usize) -> bool {
    (dom[b][a / 64] >> (a % 64)) & 1 != 0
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
    if n_blocks < 2 || n_vars == 0 {
        return false;
    }

    let preds = compute_preds(f);
    let dom = compute_dominators(n_blocks, &preds);
    let liv = live::liveness(f);

    let mut defs = vec![0u32; n_vars];
    let mut uses = vec![0u32; n_vars];
    let mut single_def_const: HashMap<Var, f64> = HashMap::new();
    let mut single_def_i32_conv: HashMap<Var, Var> = HashMap::new();

    for &p in &f.params {
        defs[p.0 as usize] += 1;
    }
    for block in &f.blocks {
        if let Some((_, c)) = block.handler {
            defs[c.0 as usize] += 1;
        }
        for inst in &block.insts {
            if let Some(d) = inst.def() {
                defs[d.0 as usize] += 1;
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
        let (pre, latch) = if dominates(&dom, head, p1) && !dominates(&dom, head, p0) {
            (p0, p1)
        } else if dominates(&dom, head, p0) && !dominates(&dom, head, p1) {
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
        let mut loop_blocks = HashSet::new();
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
            _ => continue,
        };

        for (idx, limit, inclusive, ascending) in orientations {
            if idx == limit {
                continue;
            }
            if f.vars[idx.0 as usize] != MTy::F64 || f.vars[limit.0 as usize] != MTy::F64 {
                continue;
            }

            // Ensure `idx` is defined ONLY in `latch` inside `loop_blocks`.
            let mut idx_defs_in_loop = 0u32;
            let mut idx_def_only_in_latch = true;
            for &bi in &loop_blocks {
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
            if !idx_def_only_in_latch || idx_defs_in_loop != 1 {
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
            let mut live_exits = HashSet::new();
            let mut exits_ok = true;
            for &bi in &loop_blocks {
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
            if !exits_ok {
                continue;
            }

            // Count integer-friendly vs f64 uses of `idx` inside the loop
            // (excluding the header compare and latch increment).
            let mut int_uses = 0u32;
            let mut f64_uses = 0u32;
            for &bi in &loop_blocks {
                for (ii, inst) in f.blocks[bi].insts.iter().enumerate() {
                    if bi == head && ii == cmp_idx {
                        continue;
                    }
                    if bi == latch && ii == latch_pat.bin_idx {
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

            // Profitable when we eliminate at least one `ToIndex`/`F64ToI32`
            // or when `idx` needs zero `I32ToF64` materializations in the loop.
            if int_uses == 0 && f64_uses > 0 {
                continue;
            }

            // All checks passed! Perform the narrowing rewrite.
            let i_i32 = Var(f.vars.len() as u32);
            f.vars.push(MTy::I32);

            // 1. Initialize `i_i32` at the end of `pre`.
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

            // 2. Rewrite header compare to `MTy::I32`.
            let cmp_op = match (ascending, inclusive) {
                (true, false) => CmpOp::Lt,
                (true, true) => CmpOp::Le,
                (false, false) => CmpOp::Gt,
                (false, true) => CmpOp::Ge,
            };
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

            // 3. Rewrite latch increment to `MTy::I32`.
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

            // 4. Rewrite uses of `idx` inside all `loop_blocks`.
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

            // 5. Materialize `idx` on entry to any exit block where `idx` is
            //    live.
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

            return true;
        }
    }

    false
}

fn replace_var_in_inst(inst: &mut Inst, from: Var, to: Var) {
    let rep = |v: &mut Var| {
        if *v == from {
            *v = to;
        }
    };
    match inst {
        Inst::Const { .. }
        | Inst::GlobalGet { .. }
        | Inst::NewObject { .. }
        | Inst::BoxNew { .. } => {}
        Inst::Copy { src, .. }
        | Inst::Unary { src, .. }
        | Inst::Convert { src, .. }
        | Inst::GlobalSet { src, .. }
        | Inst::ToIndex { src, .. }
        | Inst::BoxPrim { src, .. }
        | Inst::UnboxPrim { src, .. }
        | Inst::TypeTest { src, .. }
        | Inst::TypeOf { src, .. }
        | Inst::CheckNonNull { src }
        | Inst::CheckedCast { src, .. }
        | Inst::JsonParse { src, .. }
        | Inst::ToError { src, .. } => rep(src),
        Inst::Math { a, b, .. } => {
            rep(a);
            rep(b);
        }
        Inst::Binary { lhs, rhs, .. }
        | Inst::Compare { lhs, rhs, .. }
        | Inst::ValueEq { lhs, rhs, .. }
        | Inst::DynAdd { lhs, rhs, .. } => {
            rep(lhs);
            rep(rhs);
        }
        Inst::Concat { parts, .. } => parts.iter_mut().for_each(rep),
        Inst::Call { args, .. }
        | Inst::CallHost { args, .. }
        | Inst::Intrinsic { args, .. }
        | Inst::CallVirtual { args, .. }
        | Inst::CallIface { args, .. }
        | Inst::CallClosure { args, .. } => args.iter_mut().for_each(rep),
        Inst::StrLen { string, .. } => rep(string),
        Inst::StrIndex { string, index, .. }
        | Inst::StrCodeUnit { string, index, .. }
        | Inst::StrCharAt { string, index, .. }
        | Inst::StrCharLen { string, index, .. } => {
            rep(string);
            rep(index);
        }
        Inst::ArrayNew { items, .. } => items.iter_mut().for_each(rep),
        Inst::ArrayLen { array, .. } | Inst::ArrayPop { array, .. } => rep(array),
        Inst::ArrayGet { array, index, .. } => {
            rep(array);
            rep(index);
        }
        Inst::ArraySet {
            array,
            index,
            value,
            ..
        } => {
            rep(array);
            rep(index);
            rep(value);
        }
        Inst::ArrayPush { array, value, .. } => {
            rep(array);
            rep(value);
        }
        Inst::FieldGet { object, .. }
        | Inst::InstanceOf { object, .. }
        | Inst::IfaceGet { object, .. }
        | Inst::DynGet { object, .. }
        | Inst::DynDelete { object, .. } => rep(object),
        Inst::FieldSet { object, value, .. }
        | Inst::IfaceSet { object, value, .. }
        | Inst::DynSet { object, value, .. } => {
            rep(object);
            rep(value);
        }
        Inst::BoxGet { boxed, .. } => rep(boxed),
        Inst::BoxSet { boxed, value } => {
            rep(boxed);
            rep(value);
        }
        Inst::CaptureGet { env, .. } => rep(env),
        Inst::CaptureSet { env, value, .. } => {
            rep(env);
            rep(value);
        }
        Inst::NewClosure { captures, .. } => captures.iter_mut().for_each(rep),
        Inst::DynObject { values, .. } | Inst::DictNew { values, .. } => {
            values.iter_mut().for_each(rep);
        }
        Inst::DictGet { dict, key, .. }
        | Inst::DictDelete { dict, key, .. }
        | Inst::DictHas { dict, key, .. } => {
            rep(dict);
            rep(key);
        }
        Inst::DictSet { dict, key, value } => {
            rep(dict);
            rep(key);
            rep(value);
        }
        Inst::DictKeys { dict, .. } => rep(dict),
        Inst::DynCall { callee, args, .. } => {
            rep(callee);
            args.iter_mut().for_each(rep);
        }
        Inst::DynIndex { object, index, .. } => {
            rep(object);
            rep(index);
        }
        Inst::DynSetIndex {
            object,
            index,
            value,
        } => {
            rep(object);
            rep(index);
            rep(value);
        }
    }
}

fn replace_var_in_term(term: &mut Terminator, from: Var, to: Var) {
    match term {
        Terminator::Branch { cond, .. } if *cond == from => *cond = to,
        Terminator::Return(Some(v)) if *v == from => *v = to,
        Terminator::Throw(v) if *v == from => *v = to,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Block, DynRet, DynSig, ElemKind, FuncId, PrimKind};

    fn make_prog(f: Function) -> Program {
        Program {
            funcs: vec![f],
            errors: None,
            classes: vec![],
            n_ifaces: 0,
            itables: vec![],
            globals: vec![],
            strings: vec![],
            init: FuncId(0),
            hosts: vec![],
            casts: vec![],
            json_types: vec![],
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
            },
            source: SourceLoc::NONE,
        };
        let mut prog = make_prog(f);
        assert!(!narrow_int_loops(&mut prog));
    }
}
