//! Inlining of small functions and calls of known closures (M5.5, M5.9).
//!
//! An inlined body must leave behind only code that cannot fail and does
//! not call anything (it may allocate): an error raised in an inlined body
//! would lose its stack frame. Bodies are inlined speculatively: a body
//! that calls other functions or closures is expanded at the call site,
//! the closures it calls are resolved where they are known there (a
//! closure created in the same function, or captured by one), and the
//! calls that became direct are inlined in turn; if any call or failing
//! instruction remains, the expansion is undone. GC roots are computed by
//! the code generators from the final code, so allocations in inlined
//! bodies need no special care.

use std::collections::{HashMap, HashSet};

use crate::{
    BinOp, Block, BlockId, Const, ConvOp, ElemKind, FuncId, Function, Inst, MTy, Program,
    SourceLoc, Terminator, TypeTest, Var,
};

/// Most instructions of a function body that is inlined.
const MAX_INLINE: usize = 32;
/// Most instructions of one speculative expansion (with nested bodies).
const MAX_REGION: usize = 128;
/// Most bodies expanded into one call site.
const MAX_EXPANSIONS: usize = 16;

/// A function body that may be inlined.
struct Body {
    /// Types of the callee's variables.
    vars: Vec<MTy>,
    params: Vec<Var>,
    insts: Vec<Inst>,
    ret: Option<Var>,
}

/// Inlines calls of small functions and known closures into their callers,
/// bottom up: a function whose calls were all inlined may become small
/// enough to be inlined itself (a few rounds at most).
pub fn inline_small_functions(prog: &mut Program) {
    specialize_closure_args(prog);
    for _ in 0..4 {
        let resolved = prog
            .funcs
            .iter_mut()
            .fold(false, |c, f| resolve_function(f) | c);
        let inlined_seq = inline_round(prog);
        let inlined_const_undef = inline_undef_guard_round(prog);
        let inlined_cfg = inline_small_cfg_round(prog);
        if !inlined_seq && !inlined_const_undef && !inlined_cfg && !resolved {
            break;
        }
    }
}

/// One round of inlining; returns whether any call was inlined.
fn inline_round(prog: &mut Program) -> bool {
    let bodies: Vec<Option<Body>> = prog.funcs.iter().map(inlinable).collect();
    if bodies.iter().all(Option::is_none) {
        return false;
    }
    let mut changed = false;
    for f in &mut prog.funcs {
        for b in 0..f.blocks.len() {
            let calls_small = f.blocks[b]
                .insts
                .iter()
                .any(|i| matches!(i, Inst::Call { func, .. } if bodies[func.0 as usize].is_some()));
            if !calls_small {
                continue;
            }
            let insts = std::mem::take(&mut f.blocks[b].insts);
            let old_locs = std::mem::take(&mut f.blocks[b].locs);
            let mut out = Vec::with_capacity(insts.len());
            let mut out_locs = Vec::with_capacity(old_locs.len());
            for (i, inst) in insts.iter().enumerate() {
                let loc = old_locs.get(i).copied().unwrap_or(SourceLoc::NONE);
                if let Inst::Call { dst, func, args } = inst {
                    if bodies[func.0 as usize].is_some() {
                        // The rest of the function, for the closures known
                        // in it (the block being rebuilt is split around
                        // the call).
                        let context: Vec<&Inst> = out
                            .iter()
                            .chain(insts[i + 1..].iter())
                            .chain(
                                f.blocks
                                    .iter()
                                    .enumerate()
                                    .filter(|(k, _)| *k != b)
                                    .flat_map(|(_, bl)| bl.insts.iter()),
                            )
                            .collect();
                        let known = Known::of(f, context.into_iter());
                        if let Some(region) = speculate(f, &bodies, &known, *func, *dst, args) {
                            out.extend(region);
                            out_locs.resize(out.len(), loc);
                            changed = true;
                            continue;
                        }
                    }
                }
                out.push(inst.clone());
                out_locs.push(loc);
            }
            f.blocks[b].insts = out;
            f.blocks[b].locs = out_locs;
        }
    }
    changed
}

/// The closures known in a function: variables assigned exactly once, by
/// creating a closure or copying a known one, and the number of
/// assignments of every variable.
struct Known {
    defs: HashMap<Var, u32>,
    closures: HashMap<Var, (FuncId, Vec<Var>)>,
}

impl Known {
    fn of<'i>(f: &Function, insts: impl Iterator<Item = &'i Inst> + Clone) -> Known {
        let mut defs: HashMap<Var, u32> = HashMap::new();
        for p in &f.params {
            *defs.entry(*p).or_default() += 1;
        }
        for inst in insts.clone() {
            if let Some(d) = inst.def() {
                *defs.entry(d).or_default() += 1;
            }
        }
        let mut k = Known {
            defs,
            closures: HashMap::new(),
        };
        k.scan(insts);
        k
    }

    fn single(&self, v: Var) -> bool {
        self.defs.get(&v) == Some(&1)
    }

    /// Records the closures created or copied by `insts` (in order).
    fn scan<'i>(&mut self, insts: impl Iterator<Item = &'i Inst>) {
        // Copies may come before the creation in block order: iterate.
        let insts: Vec<&Inst> = insts.collect();
        loop {
            let before = self.closures.len();
            for inst in &insts {
                match inst {
                    Inst::NewClosure {
                        dst,
                        func,
                        captures,
                    } if self.single(*dst) => {
                        self.closures.insert(*dst, (*func, captures.clone()));
                    }
                    Inst::Copy { dst, src } if self.single(*dst) => {
                        if let Some(c) = self.closures.get(src).cloned() {
                            self.closures.insert(*dst, c);
                        }
                    }
                    _ => {}
                }
            }
            if self.closures.len() == before {
                break;
            }
        }
    }

    /// `inst` with known closures resolved: a captured value read from a
    /// known closure becomes a copy of the (single-assignment) captured
    /// variable, and a call of a known closure a direct call.
    fn resolve(&self, inst: &Inst) -> Option<Inst> {
        match inst {
            Inst::CaptureGet { dst, env, index } => {
                let (_, caps) = self.closures.get(env)?;
                let c = *caps.get(*index as usize)?;
                self.single(c).then_some(Inst::Copy { dst: *dst, src: c })
            }
            Inst::CallClosure { dst, args } => {
                let (func, _) = self.closures.get(args.first()?)?;
                Some(Inst::Call {
                    dst: *dst,
                    func: *func,
                    args: args.clone(),
                })
            }
            _ => None,
        }
    }
}

/// Resolves the known closures of `f` in place; returns whether anything
/// changed.
fn resolve_function(f: &mut Function) -> bool {
    let known = Known::of(f, f.blocks.iter().flat_map(|b| b.insts.iter()));
    if known.closures.is_empty() {
        return false;
    }
    let mut changed = false;
    for block in &mut f.blocks {
        for inst in &mut block.insts {
            if let Some(r) = known.resolve(inst) {
                *inst = r;
                changed = true;
            }
        }
    }
    changed
}

/// Expands the call `dst = func(args)` in `f`: the body, with the known
/// closures resolved and the calls that became direct expanded in turn.
/// Returns the expansion if what remains can neither fail nor call;
/// otherwise undoes it (`f`'s new variables) and returns `None`.
fn speculate(
    f: &mut Function,
    bodies: &[Option<Body>],
    caller: &Known,
    func: FuncId,
    dst: Option<Var>,
    args: &[Var],
) -> Option<Vec<Inst>> {
    let mark = f.vars.len();
    let mut region = Vec::new();
    expand(f, &mut region, bodies[func.0 as usize].as_ref()?, dst, args);
    let mut expansions = 1;
    for _ in 0..2 * MAX_EXPANSIONS {
        // Closures known from the caller and from the expansion (the
        // caller's assignments exclude the call being replaced).
        let mut known = Known {
            defs: caller.defs.clone(),
            closures: caller.closures.clone(),
        };
        for inst in &region {
            if let Some(d) = inst.def() {
                *known.defs.entry(d).or_default() += 1;
            }
        }
        known.scan(region.iter());
        let mut progress = false;
        let mut next = Vec::with_capacity(region.len());
        for inst in region {
            let inst = match known.resolve(&inst) {
                Some(r) => {
                    progress = true;
                    r
                }
                None => inst,
            };
            match inst {
                Inst::Call { dst, func, args }
                    if expansions < MAX_EXPANSIONS && bodies[func.0 as usize].is_some() =>
                {
                    let body = bodies[func.0 as usize].as_ref().expect("body");
                    expand(f, &mut next, body, dst, &args);
                    expansions += 1;
                    progress = true;
                }
                other => next.push(other),
            }
        }
        region = next;
        if !progress || region.len() > MAX_REGION {
            break;
        }
    }
    if region.len() <= MAX_REGION && region.iter().all(|i| settled(f, i, &region)) {
        Some(region)
    } else {
        f.vars.truncate(mark);
        None
    }
}

/// Appends a copy of `body` for the call `dst = callee(args)` to `out`,
/// with fresh variables of `f`.
fn expand(f: &mut Function, out: &mut Vec<Inst>, body: &Body, dst: Option<Var>, args: &[Var]) {
    let base = f.vars.len() as u32;
    f.vars.extend_from_slice(&body.vars);
    let map = |v: Var| Var(base + v.0);
    for (p, a) in body.params.iter().zip(args) {
        out.push(Inst::Copy {
            dst: map(*p),
            src: *a,
        });
    }
    for inst in &body.insts {
        out.push(rename(inst, map));
    }
    if let (Some(d), Some(r)) = (dst, body.ret) {
        out.push(Inst::Copy {
            dst: d,
            src: map(r),
        });
    }
}

/// `inst` (one accepted by [`candidate`]) with its variables renamed.
fn rename(inst: &Inst, m: impl Fn(Var) -> Var) -> Inst {
    let mut i = inst.clone();
    match &mut i {
        Inst::Const { dst, .. } | Inst::GlobalGet { dst, .. } | Inst::NewObject { dst, .. } => {
            *dst = m(*dst)
        }
        Inst::Copy { dst, src }
        | Inst::Unary { dst, src, .. }
        | Inst::Convert { dst, src, .. }
        | Inst::TypeTest { dst, src, .. } => {
            *dst = m(*dst);
            *src = m(*src);
        }
        Inst::Binary { dst, lhs, rhs, .. } | Inst::Compare { dst, lhs, rhs, .. } => {
            *dst = m(*dst);
            *lhs = m(*lhs);
            *rhs = m(*rhs);
        }
        Inst::Math { dst, a, b, .. } => {
            *dst = m(*dst);
            *a = m(*a);
            *b = m(*b);
        }
        Inst::GlobalSet { src, .. } => *src = m(*src),
        Inst::StrLen { dst, string } => {
            *dst = m(*dst);
            *string = m(*string);
        }
        Inst::StrCodeUnit { dst, string, index } => {
            *dst = m(*dst);
            *string = m(*string);
            *index = m(*index);
        }
        Inst::ArrayLen { dst, array } => {
            *dst = m(*dst);
            *array = m(*array);
        }
        Inst::ArrayNew { dst, items, .. } => {
            *dst = m(*dst);
            for item in items {
                *item = m(*item);
            }
        }
        Inst::ArrayGet {
            dst, array, index, ..
        } => {
            *dst = m(*dst);
            *array = m(*array);
            *index = m(*index);
        }
        Inst::ArraySet {
            array,
            index,
            value,
            ..
        } => {
            *array = m(*array);
            *index = m(*index);
            *value = m(*value);
        }
        Inst::ArrayPush {
            dst, array, value, ..
        } => {
            if let Some(d) = dst {
                *d = m(*d);
            }
            *array = m(*array);
            *value = m(*value);
        }
        Inst::BoxNew { dst, .. } => *dst = m(*dst),
        Inst::BoxGet { dst, boxed } => {
            *dst = m(*dst);
            *boxed = m(*boxed);
        }
        Inst::BoxSet { boxed, value } => {
            *boxed = m(*boxed);
            *value = m(*value);
        }
        Inst::FieldGet { dst, object, .. } => {
            *dst = m(*dst);
            *object = m(*object);
        }
        Inst::FieldSet { object, value, .. } => {
            *object = m(*object);
            *value = m(*value);
        }
        Inst::CaptureGet { dst, env, .. } => {
            *dst = m(*dst);
            *env = m(*env);
        }
        Inst::CaptureSet { env, value, .. } => {
            *env = m(*env);
            *value = m(*value);
        }
        Inst::NewClosure { dst, captures, .. } => {
            *dst = m(*dst);
            for c in captures {
                *c = m(*c);
            }
        }
        Inst::Call { dst, args, .. }
        | Inst::CallClosure { dst, args }
        | Inst::Intrinsic { dst, args, .. } => {
            if let Some(d) = dst {
                *d = m(*d);
            }
            for a in args {
                *a = m(*a);
            }
        }
        other => unreachable!("not inlinable: {other:?}"),
    }
    i
}

/// The body of `f` if calls of it may be inlined: straight-line code of
/// [`candidate`] instructions that reads no variable before assigning it
/// (inlined variables are not reset to zero).
fn inlinable(f: &Function) -> Option<Body> {
    // Follow jumps from the entry block to a return.
    let mut insts = Vec::new();
    let mut b = 0usize;
    let mut seen = vec![false; f.blocks.len()];
    let ret = loop {
        if seen[b] {
            return None;
        }
        seen[b] = true;
        let block = &f.blocks[b];
        if block.handler.is_some() {
            return None;
        }
        insts.extend(block.insts.iter().cloned());
        if insts.len() > MAX_INLINE {
            return None;
        }
        match &block.term {
            Terminator::Jump(t) => b = t.0 as usize,
            Terminator::Return(v) => break *v,
            _ => return None,
        }
    };
    let mut defined = vec![false; f.vars.len()];
    for p in &f.params {
        defined[p.0 as usize] = true;
    }
    for inst in &insts {
        if !candidate(f, inst, &insts) {
            return None;
        }
        let mut ok = true;
        inst.uses(|v| ok &= defined[v.0 as usize]);
        if !ok {
            return None;
        }
        if let Some(d) = inst.def() {
            defined[d.0 as usize] = true;
        }
    }
    if ret.is_some_and(|v| !defined[v.0 as usize]) {
        return None;
    }
    Some(Body {
        vars: f.vars.clone(),
        params: f.params.clone(),
        insts,
        ret,
    })
}

/// Whether `inst` may appear in an inlined body: it cannot fail, or it is
/// a call that speculative inlining may remove.
fn candidate(f: &Function, inst: &Inst, body: &[Inst]) -> bool {
    safe(f, inst, body) || matches!(inst, Inst::Call { .. } | Inst::CallClosure { .. })
}

/// Whether `inst` may remain in an expansion: it neither fails nor calls.
fn settled(f: &Function, inst: &Inst, region: &[Inst]) -> bool {
    safe(f, inst, region)
}

/// Whether `inst` can neither fail nor call (it may allocate).
fn safe(f: &Function, inst: &Inst, body: &[Inst]) -> bool {
    match inst {
        Inst::Const { .. }
        | Inst::Copy { .. }
        | Inst::Unary { .. }
        | Inst::Math { .. }
        | Inst::Compare { .. }
        | Inst::GlobalGet { .. }
        | Inst::GlobalSet { .. }
        | Inst::StrLen { .. }
        | Inst::StrCodeUnit { .. }
        | Inst::ArrayLen { .. }
        | Inst::ArrayNew { .. }
        | Inst::ArrayPush { .. }
        | Inst::ArrayGet { checked: false, .. }
        | Inst::ArraySet { checked: false, .. }
        | Inst::BoxNew { .. }
        | Inst::BoxGet { .. }
        | Inst::BoxSet { .. }
        | Inst::FieldSet { .. }
        | Inst::CaptureGet { .. }
        | Inst::NewClosure { .. }
        | Inst::NewObject { .. }
        | Inst::TypeTest {
            test: TypeTest::Null | TypeTest::Undefined | TypeTest::Nullish,
            ..
        } => true,
        // Integer division by zero fails; by a non-zero constant it cannot.
        Inst::Binary { op, ty, rhs, .. } => {
            !matches!(op, BinOp::Div | BinOp::Rem)
                || matches!(ty, MTy::F64 | MTy::F32)
                || nonzero_constant(f, *rhs, body)
        }
        Inst::Convert { dst, op, .. } => {
            !f.vars[dst.0 as usize].is_ref() && *op != ConvOp::StrToF64
        }
        // Reading a reference field fails when it is not initialized yet.
        Inst::FieldGet { elem, .. } => *elem != ElemKind::Ref,
        Inst::Intrinsic { op, .. } => !op.can_fail(),
        _ => false,
    }
}

/// Whether `v` is only ever set to non-zero integer constants in `body`.
fn nonzero_constant(f: &Function, v: Var, body: &[Inst]) -> bool {
    if f.params.contains(&v) {
        return false;
    }
    let mut any = false;
    for inst in body {
        if inst.def() == Some(v) {
            match inst {
                Inst::Const {
                    value: Const::I32(c),
                    ..
                } if *c != 0 => any = true,
                Inst::Const {
                    value: Const::I64(c),
                    ..
                } if *c != 0 => any = true,
                _ => return false,
            }
        }
    }
    any
}

/// Maximum blocks and instructions for acyclic multi-block function inlining.
const MAX_CFG_BLOCKS: usize = 10;
const MAX_CFG_INSTS: usize = 32;
/// Cap caller block count after multi-block inlining to avoid code bloat.
const MAX_CALLER_BLOCKS: usize = 256;

struct CfgBody {
    vars: Vec<MTy>,
    params: Vec<Var>,
    blocks: Vec<Block>,
}

/// Computes which functions in `prog` can never fail (throw / bounds / div0 /
/// null-check / unknown call) by a simple fixpoint over direct calls.
fn compute_no_fail(prog: &Program) -> Vec<bool> {
    let n = prog.funcs.len();
    let mut no_fail = vec![true; n];
    loop {
        let mut changed = false;
        for (fi, f) in prog.funcs.iter().enumerate() {
            if !no_fail[fi] {
                continue;
            }
            let ok = f.blocks.iter().all(|b| {
                b.handler.is_none()
                    && matches!(
                        b.term,
                        Terminator::Jump(_) | Terminator::Branch { .. } | Terminator::Return(_)
                    )
                    && b.insts.iter().all(|inst| match inst {
                        Inst::Call { func, .. } => no_fail[func.0 as usize],
                        _ => safe(f, inst, &b.insts),
                    })
            });
            if !ok {
                no_fail[fi] = false;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    no_fail
}

/// Returns `Some(CfgBody)` if `f` is a small acyclic multi-block function
/// (`2..=MAX_CFG_BLOCKS`, `<= MAX_CFG_INSTS`) that cannot fail, has no
/// exception handlers, and defines every local before any read on all paths.
fn inlinable_cfg(f: &Function, fi: usize, no_fail: &[bool]) -> Option<CfgBody> {
    let nb = f.blocks.len();
    if !(2..=MAX_CFG_BLOCKS).contains(&nb) {
        return None;
    }
    let total_insts: usize = f.blocks.iter().map(|b| b.insts.len()).sum();
    if total_insts > MAX_CFG_INSTS {
        return None;
    }
    // Check acyclic (DFS 3-color) and non-failing instructions/terminators.
    let mut color = vec![0u8; nb]; // 0=unvisited, 1=visiting, 2=done
    fn check_acyclic(f: &Function, b: usize, color: &mut [u8]) -> bool {
        color[b] = 1;
        let ok = match f.blocks[b].term {
            Terminator::Jump(t) => {
                let ti = t.0 as usize;
                color[ti] != 1 && (color[ti] == 2 || check_acyclic(f, ti, color))
            }
            Terminator::Branch { then, else_, .. } => {
                let t = then.0 as usize;
                let e = else_.0 as usize;
                color[t] != 1
                    && (color[t] == 2 || check_acyclic(f, t, color))
                    && color[e] != 1
                    && (color[e] == 2 || check_acyclic(f, e, color))
            }
            Terminator::Return(_) => true,
            Terminator::Throw(_) | Terminator::Unreachable => false,
        };
        color[b] = 2;
        ok
    }
    if !check_acyclic(f, 0, &mut color) {
        return None;
    }
    for (bi, b) in f.blocks.iter().enumerate() {
        if color[bi] == 0 {
            continue;
        }
        if b.handler.is_some() {
            return None;
        }
        for inst in &b.insts {
            let ok = match inst {
                Inst::Call { func, .. } => func.0 as usize != fi && no_fail[func.0 as usize],
                _ => safe(f, inst, &b.insts),
            };
            if !ok {
                return None;
            }
        }
    }

    // Verify every variable read in any reachable block is defined along all
    // paths from entry (so inlining inside a loop can never observe stale
    // values).
    let nv = f.vars.len();
    let mut def_in: Vec<Option<Vec<bool>>> = vec![None; nb];
    let mut entry_def = vec![false; nv];
    for p in &f.params {
        entry_def[p.0 as usize] = true;
    }
    def_in[0] = Some(entry_def);
    loop {
        let mut changed = false;
        for bi in 0..nb {
            let Some(mut cur) = def_in[bi].clone() else {
                continue;
            };
            for inst in &f.blocks[bi].insts {
                if let Some(d) = inst.def() {
                    cur[d.0 as usize] = true;
                }
            }
            let mut prop = |t: usize, out: &[bool]| match &mut def_in[t] {
                None => {
                    def_in[t] = Some(out.to_vec());
                    changed = true;
                }
                Some(prev) => {
                    for i in 0..nv {
                        if prev[i] && !out[i] {
                            prev[i] = false;
                            changed = true;
                        }
                    }
                }
            };
            match f.blocks[bi].term {
                Terminator::Jump(t) => prop(t.0 as usize, &cur),
                Terminator::Branch { then, else_, .. } => {
                    prop(then.0 as usize, &cur);
                    prop(else_.0 as usize, &cur);
                }
                _ => {}
            }
        }
        if !changed {
            break;
        }
    }
    for bi in 0..nb {
        let Some(mut cur) = def_in[bi].clone() else {
            continue;
        };
        for inst in &f.blocks[bi].insts {
            let mut ok = true;
            inst.uses(|v| ok &= cur[v.0 as usize]);
            if !ok {
                return None;
            }
            if let Some(d) = inst.def() {
                cur[d.0 as usize] = true;
            }
        }
        match f.blocks[bi].term {
            Terminator::Branch { cond, .. } if !cur[cond.0 as usize] => return None,
            Terminator::Return(Some(v)) if !cur[v.0 as usize] => return None,
            _ => {}
        }
    }

    let blocks = f
        .blocks
        .iter()
        .enumerate()
        .map(|(bi, b)| {
            if color[bi] == 0 {
                Block {
                    insts: Vec::new(),
                    locs: Vec::new(),
                    term: Terminator::Unreachable,
                    term_loc: SourceLoc::NONE,
                    handler: None,
                }
            } else {
                b.clone()
            }
        })
        .collect();
    Some(CfgBody {
        vars: f.vars.clone(),
        params: f.params.clone(),
        blocks,
    })
}

/// Inlines direct calls to small acyclic non-failing multi-block functions.
fn inline_small_cfg_round(prog: &mut Program) -> bool {
    let no_fail = compute_no_fail(prog);
    let bodies: Vec<Option<CfgBody>> = prog
        .funcs
        .iter()
        .enumerate()
        .map(|(fi, f)| inlinable_cfg(f, fi, &no_fail))
        .collect();
    if bodies.iter().all(Option::is_none) {
        return false;
    }

    let mut changed = false;
    for (fi, f) in prog.funcs.iter_mut().enumerate() {
        let mut bi = 0usize;
        while bi < f.blocks.len() && f.blocks.len() < MAX_CALLER_BLOCKS {
            let call_pos = f.blocks[bi].insts.iter().position(|inst| {
                matches!(
                    inst,
                    Inst::Call { func, .. }
                        if func.0 as usize != fi && bodies[func.0 as usize].is_some()
                )
            });
            let Some(ii) = call_pos else {
                bi += 1;
                continue;
            };
            let Inst::Call { dst, func, args } = f.blocks[bi].insts[ii].clone() else {
                unreachable!()
            };
            let body = bodies[func.0 as usize].as_ref().expect("cfg body");
            if f.blocks.len() + body.blocks.len() + 1 > MAX_CALLER_BLOCKS {
                bi += 1;
                continue;
            }

            let caller_handler = f.blocks[bi].handler;
            let orig_term = std::mem::replace(&mut f.blocks[bi].term, Terminator::Unreachable);
            let orig_term_loc = std::mem::replace(&mut f.blocks[bi].term_loc, SourceLoc::NONE);
            let call_loc = f.blocks[bi].loc_at(ii);
            let tail_insts = f.blocks[bi].insts.split_off(ii + 1);
            let tail_locs = if f.blocks[bi].locs.len() > ii + 1 {
                f.blocks[bi].locs.split_off(ii + 1)
            } else {
                Vec::new()
            };
            f.blocks[bi].insts.pop(); // remove the `Inst::Call`
            let keep = f.blocks[bi].insts.len();
            if f.blocks[bi].locs.len() > keep {
                f.blocks[bi].locs.truncate(keep);
            }

            let var_base = f.vars.len() as u32;
            f.vars.extend_from_slice(&body.vars);
            let vmap = |v: Var| Var(var_base + v.0);

            let entry_id = BlockId(f.blocks.len() as u32);
            let blk_base = entry_id.0;
            let cont_id = BlockId(blk_base + body.blocks.len() as u32);

            // Parameter copies in caller block, then jump to callee entry.
            for (p, a) in body.params.iter().zip(&args) {
                f.blocks[bi].insts.push(Inst::Copy {
                    dst: vmap(*p),
                    src: *a,
                });
                f.blocks[bi].locs.push(call_loc);
            }
            f.blocks[bi].term = Terminator::Jump(entry_id);
            f.blocks[bi].term_loc = call_loc;

            // Cloned callee blocks with remapped vars/blocks and returns ->
            // jump to cont_id.
            for cb in &body.blocks {
                let mut insts: Vec<Inst> = cb.insts.iter().map(|i| rename(i, vmap)).collect();
                let term = match cb.term {
                    Terminator::Jump(t) => Terminator::Jump(BlockId(blk_base + t.0)),
                    Terminator::Branch { cond, then, else_ } => Terminator::Branch {
                        cond: vmap(cond),
                        then: BlockId(blk_base + then.0),
                        else_: BlockId(blk_base + else_.0),
                    },
                    Terminator::Return(ret_v) => {
                        if let (Some(d), Some(r)) = (dst, ret_v) {
                            insts.push(Inst::Copy {
                                dst: d,
                                src: vmap(r),
                            });
                        }
                        Terminator::Jump(cont_id)
                    }
                    Terminator::Unreachable => Terminator::Unreachable,
                    Terminator::Throw(_) => unreachable!(),
                };
                let locs = vec![call_loc; insts.len()];
                f.blocks.push(Block {
                    insts,
                    locs,
                    term,
                    term_loc: call_loc,
                    handler: caller_handler,
                });
            }

            // Continuation block holds the rest of the caller block (placed
            // after callee blocks so returns jump forward, not backward).
            f.blocks.push(Block {
                insts: tail_insts,
                locs: tail_locs,
                term: orig_term,
                term_loc: orig_term_loc,
                handler: caller_handler,
            });
            changed = true;
            // Re-scan from continuation block (or next block) on subsequent
            // iterations.
            bi += 1;
        }
    }
    changed
}

/// Straight-line body obtained when parameter `param_idx` is known to be
/// `undefined` (e.g. `new Promise()` omitting optional `executor`).
struct UndefGuardBody {
    param_idx: usize,
    body: Body,
}

fn inlinable_undef_guard(f: &Function) -> Option<UndefGuardBody> {
    if f.blocks.len() < 2 || f.blocks.len() > 8 {
        return None;
    }
    let b0 = &f.blocks[0];
    if b0.handler.is_some() {
        return None;
    }
    let Terminator::Branch { cond, then, else_ } = b0.term else {
        return None;
    };
    // Look for `cond = TypeTest(Undefined, param)` or `!TypeTest(Undefined,
    // param)` (or `Compare(Eq/Ne, param, Const::Undefined)`) in block 0.
    let mut undef_vars: HashSet<Var> = HashSet::new();
    let mut is_undef_test: HashMap<Var, (usize, bool)> = HashMap::new(); // var -> (param_idx, true_when_undef)
    for inst in &b0.insts {
        if !safe(f, inst, &b0.insts) {
            return None;
        }
        match *inst {
            Inst::Const {
                dst,
                value: Const::Undefined,
            } => {
                undef_vars.insert(dst);
            }
            Inst::TypeTest {
                dst,
                src,
                test: TypeTest::Undefined | TypeTest::Nullish,
            } => {
                if let Some(pi) = f.params.iter().position(|&p| p == src) {
                    is_undef_test.insert(dst, (pi, true));
                }
            }
            Inst::Unary {
                dst,
                op: crate::UnOp::Not,
                src,
                ..
            } => {
                if let Some(&(pi, twu)) = is_undef_test.get(&src) {
                    is_undef_test.insert(dst, (pi, !twu));
                }
            }
            Inst::Compare {
                dst,
                op: crate::CmpOp::Eq | crate::CmpOp::Ne,
                lhs,
                rhs,
                ..
            } => {
                let eq = matches!(
                    inst,
                    Inst::Compare {
                        op: crate::CmpOp::Eq,
                        ..
                    }
                );
                if undef_vars.contains(&rhs) {
                    if let Some(pi) = f.params.iter().position(|&p| p == lhs) {
                        is_undef_test.insert(dst, (pi, eq));
                    }
                } else if undef_vars.contains(&lhs) {
                    if let Some(pi) = f.params.iter().position(|&p| p == rhs) {
                        is_undef_test.insert(dst, (pi, eq));
                    }
                }
            }
            _ => {}
        }
    }
    let &(param_idx, true_when_undef) = is_undef_test.get(&cond)?;
    let taken = if true_when_undef { then } else { else_ };

    // Follow straight-line blocks from `taken` to a `Return`.
    let mut insts = b0.insts.clone();
    let mut cur = taken.0 as usize;
    let mut seen = vec![false; f.blocks.len()];
    seen[0] = true;
    let ret = loop {
        if seen[cur] {
            return None;
        }
        seen[cur] = true;
        let blk = &f.blocks[cur];
        if blk.handler.is_some() {
            return None;
        }
        for inst in &blk.insts {
            if !safe(f, inst, &blk.insts) {
                return None;
            }
        }
        insts.extend(blk.insts.iter().cloned());
        if insts.len() > MAX_INLINE {
            return None;
        }
        match blk.term {
            Terminator::Jump(t) => cur = t.0 as usize,
            Terminator::Return(v) => break v,
            _ => return None,
        }
    };
    let mut defined = vec![false; f.vars.len()];
    for p in &f.params {
        defined[p.0 as usize] = true;
    }
    for inst in &insts {
        let mut ok = true;
        inst.uses(|v| ok &= defined[v.0 as usize]);
        if !ok {
            return None;
        }
        if let Some(d) = inst.def() {
            defined[d.0 as usize] = true;
        }
    }
    if ret.is_some_and(|v| !defined[v.0 as usize]) {
        return None;
    }
    Some(UndefGuardBody {
        param_idx,
        body: Body {
            vars: f.vars.clone(),
            params: f.params.clone(),
            insts,
            ret,
        },
    })
}

/// Specializes calls passing a known `Const::Undefined` to a callee whose entry
/// branches on that parameter and returns via a safe straight-line path.
fn inline_undef_guard_round(prog: &mut Program) -> bool {
    let guards: Vec<Option<UndefGuardBody>> =
        prog.funcs.iter().map(inlinable_undef_guard).collect();
    if guards.iter().all(Option::is_none) {
        return false;
    }
    let mut changed = false;
    for f in &mut prog.funcs {
        for bi in 0..f.blocks.len() {
            let has_candidate = f.blocks[bi].insts.iter().any(|inst| {
                matches!(
                    inst,
                    Inst::Call { func, .. } if guards[func.0 as usize].is_some()
                )
            });
            if !has_candidate {
                continue;
            }
            let insts = std::mem::take(&mut f.blocks[bi].insts);
            let old_locs = std::mem::take(&mut f.blocks[bi].locs);
            let mut out = Vec::with_capacity(insts.len());
            let mut out_locs = Vec::with_capacity(old_locs.len());
            let mut undef_vars: HashSet<Var> = HashSet::new();
            for (i, inst) in insts.into_iter().enumerate() {
                let loc = old_locs.get(i).copied().unwrap_or(SourceLoc::NONE);
                if let Inst::Call {
                    dst,
                    func,
                    ref args,
                } = inst
                {
                    if let Some(ref g) = guards[func.0 as usize] {
                        if args
                            .get(g.param_idx)
                            .is_some_and(|a| undef_vars.contains(a))
                        {
                            expand(f, &mut out, &g.body, dst, args);
                            out_locs.resize(out.len(), loc);
                            if let Some(d) = dst {
                                undef_vars.remove(&d);
                            }
                            changed = true;
                            continue;
                        }
                    }
                }
                match inst {
                    Inst::Const {
                        dst,
                        value: Const::Undefined,
                    } => {
                        undef_vars.insert(dst);
                    }
                    Inst::Copy { dst, src } => {
                        if undef_vars.contains(&src) {
                            undef_vars.insert(dst);
                        } else {
                            undef_vars.remove(&dst);
                        }
                    }
                    _ => {
                        if let Some(d) = inst.def() {
                            undef_vars.remove(&d);
                        }
                    }
                }
                out.push(inst);
                out_locs.push(loc);
            }
            f.blocks[bi].insts = out;
            f.blocks[bi].locs = out_locs;
        }
    }
    changed
}

/// Most specialized copies made for one program.
const MAX_SPECIALIZED: usize = 256;
/// Most instructions of a function that is specialized.
const MAX_SPECIALIZE_SIZE: usize = 512;

/// Specializes functions for the known closures passed to them (array
/// methods with an arrow function, M-S7): a call `g(.., c, ..)` where `c`
/// is a closure of function `l` created in the caller and `g` only calls
/// its parameter becomes a call of a copy of `g` in which the closure
/// calls are direct calls of `l`. The inliner can then inline `l` into
/// the loops of the copy. Copies are shared by all calls passing closures
/// of the same function.
fn specialize_closure_args(prog: &mut Program) {
    let mut memo: HashMap<(FuncId, usize, FuncId), FuncId> = HashMap::new();
    let mut made = 0;
    // New copies are visited too: they may pass other known closures on.
    let mut fi = 0;
    while fi < prog.funcs.len() {
        let f = &prog.funcs[fi];
        let known = Known::of(f, f.blocks.iter().flat_map(|b| b.insts.iter()));
        if known.closures.is_empty() {
            fi += 1;
            continue;
        }
        let mut calls: Vec<ClosureCall> = Vec::new();
        for (b, block) in f.blocks.iter().enumerate() {
            for (i, inst) in block.insts.iter().enumerate() {
                if let Inst::Call { func, args, .. } = inst {
                    let ks: Vec<(usize, FuncId)> = args
                        .iter()
                        .enumerate()
                        .filter_map(|(k, a)| known.closures.get(a).map(|(l, _)| (k, *l)))
                        .collect();
                    if !ks.is_empty() {
                        calls.push((b, i, ks, *func));
                    }
                }
            }
        }
        for (b, i, ks, mut g) in calls {
            let orig = g;
            for (k, l) in ks {
                if let Some(&s) = memo.get(&(g, k, l)) {
                    g = s;
                    continue;
                }
                if made >= MAX_SPECIALIZED {
                    break;
                }
                let Some(copy) = specialized(&prog.funcs[g.0 as usize], k, l) else {
                    continue;
                };
                let id = FuncId(prog.funcs.len() as u32);
                prog.funcs.push(copy);
                memo.insert((g, k, l), id);
                made += 1;
                g = id;
            }
            if g != orig {
                if let Inst::Call { func, .. } = &mut prog.funcs[fi].blocks[b].insts[i] {
                    *func = g;
                }
            }
        }
        fi += 1;
    }
}

/// A call passing known closures: block, instruction, the closure
/// arguments (index and function) and the callee.
type ClosureCall = (usize, usize, Vec<(usize, FuncId)>, FuncId);

/// A copy of `g` calling `l` directly where it calls its parameter `k`, if
/// `g` does nothing else with the parameter (it may copy it).
fn specialized(g: &Function, k: usize, l: FuncId) -> Option<Function> {
    if g.captures.is_some() || k >= g.params.len() {
        return None;
    }
    let size: usize = g.blocks.iter().map(|b| b.insts.len()).sum();
    if size > MAX_SPECIALIZE_SIZE {
        return None;
    }
    let insts = || g.blocks.iter().flat_map(|b| b.insts.iter());
    let mut defs: HashMap<Var, u32> = HashMap::new();
    for p in &g.params {
        *defs.entry(*p).or_default() += 1;
    }
    for inst in insts() {
        if let Some(d) = inst.def() {
            *defs.entry(d).or_default() += 1;
        }
    }
    let single = |v: &Var| defs.get(v) == Some(&1);
    // The parameter and its (single-assignment) copies.
    let mut alias = vec![g.params[k]];
    if !single(&alias[0]) {
        return None;
    }
    loop {
        let before = alias.len();
        for inst in insts() {
            if let Inst::Copy { dst, src } = inst {
                if alias.contains(src) && !alias.contains(dst) && single(dst) {
                    alias.push(*dst);
                }
            }
        }
        if alias.len() == before {
            break;
        }
    }
    let mut calls = 0;
    for block in &g.blocks {
        for inst in &block.insts {
            match inst {
                Inst::Copy { dst, src } if alias.contains(src) && alias.contains(dst) => {}
                Inst::CallClosure { args, .. } if alias.contains(&args[0]) => {
                    if args[1..].iter().any(|a| alias.contains(a)) {
                        return None;
                    }
                    calls += 1;
                }
                _ => {
                    let mut escapes = false;
                    inst.uses(|v| escapes |= alias.contains(&v));
                    if escapes {
                        return None;
                    }
                }
            }
        }
        let mut escapes = false;
        block.term.uses(|v| escapes |= alias.contains(&v));
        if escapes {
            return None;
        }
    }
    if calls == 0 {
        return None;
    }
    let mut copy = g.clone();
    for block in &mut copy.blocks {
        for inst in &mut block.insts {
            if let Inst::CallClosure { dst, args } = inst {
                if alias.contains(&args[0]) {
                    *inst = Inst::Call {
                        dst: *dst,
                        func: l,
                        args: std::mem::take(args),
                    };
                }
            }
        }
    }
    Some(copy)
}
