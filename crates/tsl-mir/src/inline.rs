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

use std::collections::HashMap;

use crate::{
    BinOp, Const, ConvOp, ElemKind, FuncId, Function, Inst, MTy, Program, Terminator, TypeTest, Var,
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
        if !inline_round(prog) && !resolved {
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
            let mut out = Vec::with_capacity(insts.len());
            for (i, inst) in insts.iter().enumerate() {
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
                            changed = true;
                            continue;
                        }
                    }
                }
                out.push(inst.clone());
            }
            f.blocks[b].insts = out;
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
        Inst::NewClosure { dst, captures, .. } => {
            *dst = m(*dst);
            for c in captures {
                *c = m(*c);
            }
        }
        Inst::Call { dst, args, .. } | Inst::CallClosure { dst, args } => {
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
