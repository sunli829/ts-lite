//! Inlining of small functions and calls of known closures (M5.5, M5.9).
//!
//! An inlined body must leave behind only code that does not call anything
//! (it may fail and allocate). Its instructions get inlined locations
//! ([`SourceLoc::inlined`]) recording the inlined function and the call, so
//! an error raised there shows the same frames as without inlining. Bodies
//! are inlined speculatively: a body that calls other functions or closures
//! is expanded at the call site, the closures it calls are resolved where
//! they are known there (a closure created in the same function, or
//! captured by one), and the calls that became direct are inlined in turn;
//! if any call remains, the expansion is undone. GC roots are computed by
//! the code generators from the final code, so allocations in inlined
//! bodies need no special care.

use tsl_diagnostics::map::{HashMap, HashSet};

use tsl_diagnostics::timing::part;

use crate::{
    par, Block, BlockId, Const, FuncId, Function, InlineLoc, Inst, MTy, Program, SourceLoc,
    Terminator, TypeTest, Var,
};

/// Most instructions of a function body that is inlined.
const MAX_INLINE: usize = 32;
/// Most instructions of one speculative expansion (with nested bodies).
const MAX_REGION: usize = 128;
/// Most bodies expanded into one call site.
const MAX_EXPANSIONS: usize = 16;

/// A function body that may be inlined.
struct Body {
    func: FuncId,
    /// Types of the callee's variables.
    vars: Vec<MTy>,
    /// See [`Function::non_null`].
    non_null: Vec<bool>,
    params: Vec<Var>,
    insts: Vec<Inst>,
    /// The locations of `insts` in the callee.
    locs: Vec<SourceLoc>,
    ret: Option<Var>,
}

/// The origins of inlined locations ([`Program::inline_locs`]), each once.
struct Origins {
    locs: Vec<InlineLoc>,
    index: HashMap<InlineLoc, usize>,
}

impl Origins {
    fn new(locs: Vec<InlineLoc>) -> Self {
        let index = locs.iter().enumerate().map(|(i, &l)| (l, i)).collect();
        Self { locs, index }
    }

    /// Adds `origin`, once; its index.
    fn add(&mut self, origin: InlineLoc) -> usize {
        *self.index.entry(origin).or_insert_with(|| {
            self.locs.push(origin);
            self.locs.len() - 1
        })
    }

    /// Adds the origins each function got in a round (`new`, by function),
    /// whose locations then refer to them: as if the functions had been
    /// changed one after another.
    fn merge(&mut self, funcs: &mut [Function], new: Vec<Vec<InlineLoc>>) {
        let base = self.locs.len();
        for (f, new) in funcs.iter_mut().zip(new) {
            if new.is_empty() {
                continue;
            }
            // By place in `new`: the locations (origins refer to earlier
            // ones).
            let mut places: Vec<SourceLoc> = Vec::with_capacity(new.len());
            let place = |places: &[SourceLoc], l: SourceLoc| match l.inlined_index() {
                Some(i) if i >= base => places[i - base],
                _ => l,
            };
            for o in new {
                let call = place(&places, o.call);
                let i = self.add(InlineLoc {
                    func: o.func,
                    loc: place(&places, o.loc),
                    call,
                });
                places.push(inlined_at(i, call));
            }
            for b in &mut f.blocks {
                for l in b.locs.iter_mut().chain([&mut b.term_loc]) {
                    *l = place(&places, *l);
                }
            }
        }
    }
}

/// The location of origin `i`, or `call` when there are too many.
fn inlined_at(i: usize, call: SourceLoc) -> SourceLoc {
    match SourceLoc::inlined(i) {
        SourceLoc::NONE => call,
        l => l,
    }
}

/// The origins of the locations inlined into one function in a round: those
/// of the program so far, and new ones, numbered after them until
/// [`Origins::merge`].
struct NewOrigins<'a> {
    known: &'a Origins,
    locs: Vec<InlineLoc>,
    index: HashMap<InlineLoc, usize>,
}

impl<'a> NewOrigins<'a> {
    fn new(known: &'a Origins) -> Self {
        Self {
            known,
            locs: Vec::new(),
            index: HashMap::default(),
        }
    }

    /// The location of `loc` in `func`, inlined at `call`.
    fn at(&mut self, func: FuncId, loc: SourceLoc, call: SourceLoc) -> SourceLoc {
        let origin = InlineLoc { func, loc, call };
        let i = match self.known.index.get(&origin) {
            Some(&i) => i,
            None => {
                self.known.locs.len()
                    + *self.index.entry(origin).or_insert_with(|| {
                        self.locs.push(origin);
                        self.locs.len() - 1
                    })
            }
        };
        inlined_at(i, call)
    }
}

/// Inlines calls of small functions and known closures into their callers,
/// bottom up: a function whose calls were all inlined may become small
/// enough to be inlined itself (a few rounds at most).
pub fn inline_small_functions(prog: &mut Program) {
    specialize_closure_args(prog);
    let mut origins = Origins::new(std::mem::take(&mut prog.inline_locs));
    for _ in 0..4 {
        let resolved = part("inline: resolve", || {
            par::any_mut(&mut prog.funcs, resolve_function)
        });
        let inlined_seq = part("inline: round", || inline_round(prog, &mut origins));
        let inlined_const_undef = part("inline: undef guard round", || {
            inline_undef_guard_round(prog, &mut origins)
        });
        let inlined_cfg = part("inline: cfg round", || {
            inline_small_cfg_round(prog, &mut origins)
        });
        if !inlined_seq && !inlined_const_undef && !inlined_cfg && !resolved {
            break;
        }
    }
    prog.inline_locs = origins.locs;
}

/// One round of inlining; returns whether any call was inlined.
fn inline_round(prog: &mut Program, origins: &mut Origins) -> bool {
    let bodies: Vec<Option<Body>> = par::map(&prog.funcs, |i, f| inlinable(FuncId(i as u32), f));
    if bodies.iter().all(Option::is_none) {
        return false;
    }
    let known_origins = &*origins;
    let done = par::map_mut(&mut prog.funcs, |_, f| {
        let mut changed = false;
        let origins = &mut NewOrigins::new(known_origins);
        // The closures known with all of `f`'s instructions: made when first
        // needed, kept as calls are inlined (each call's context is them
        // without it, see `Known::excluded`).
        let mut all: Option<Known> = None;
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
                        let all_known = all.get_or_insert_with(|| {
                            part("inline: known", || {
                                let rest = other_blocks(f, b);
                                Known::of(f, out.iter().chain(&insts[i..]).chain(rest))
                            })
                        });
                        // (Without the call's assignment: when that leaves
                        // its result assigned once, which may make it a
                        // known closure, made again.)
                        let exact;
                        let known = match dst {
                            Some(d) if all_known.defs.get(d) == Some(&2) => {
                                exact = part("inline: known", || {
                                    let rest = other_blocks(f, b);
                                    Known::of(f, out.iter().chain(&insts[i + 1..]).chain(rest))
                                });
                                &exact
                            }
                            _ => {
                                all_known.excluded = *dst;
                                &*all_known
                            }
                        };
                        if verify_known() {
                            let rest = other_blocks(f, b);
                            let want = Known::of(f, out.iter().chain(&insts[i + 1..]).chain(rest));
                            assert!(known.same(&want), "known closures differ in `{}`", f.name);
                        }
                        let call = (*func, *dst, args.as_slice(), loc);
                        let fresh = f.vars.len() as u32;
                        let speculated = part("inline: speculate", || {
                            speculate(f, &bodies, known, call, origins)
                        });
                        all_known.excluded = None;
                        if let Some((region, locs)) = speculated {
                            let kept = all_known.replaced(*dst, &region, fresh);
                            out.extend(region);
                            out_locs.resize(out.len() - locs.len(), loc);
                            out_locs.extend(locs);
                            if !kept {
                                *all_known = part("inline: known", || {
                                    let rest = other_blocks(f, b);
                                    Known::of(f, out.iter().chain(&insts[i + 1..]).chain(rest))
                                });
                            }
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
        (changed, std::mem::take(&mut origins.locs))
    });
    let changed = done.iter().any(|d| d.0);
    let new = done.into_iter().map(|d| d.1).collect();
    origins.merge(&mut prog.funcs, new);
    changed
}

/// `TSL_VERIFY_KNOWN`: checks the closures known at each call inlined
/// against those of its context made again (a test of `Known::replaced`).
fn verify_known() -> bool {
    thread_local!(static ON: bool = std::env::var_os("TSL_VERIFY_KNOWN").is_some());
    ON.with(|on| *on)
}

/// The instructions of `f`'s blocks but `b`.
fn other_blocks(f: &Function, b: usize) -> Vec<&Inst> {
    f.blocks
        .iter()
        .enumerate()
        .filter(|(k, _)| *k != b)
        .flat_map(|(_, bl)| bl.insts.iter())
        .collect()
}

/// The closures known in a function: variables assigned exactly once, by
/// creating a closure or copying a known one, and the number of
/// assignments of every variable.
struct Known {
    defs: HashMap<Var, u32>,
    closures: HashMap<Var, (FuncId, Vec<Var>)>,
    /// A variable with one assignment fewer than `defs` says (that of the
    /// call being inlined, whose context these are).
    excluded: Option<Var>,
}

impl Known {
    fn of<'i>(f: &Function, insts: impl Iterator<Item = &'i Inst> + Clone) -> Known {
        let mut defs: HashMap<Var, u32> = HashMap::default();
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
            closures: HashMap::default(),
            excluded: None,
        };
        k.scan(insts);
        k
    }

    fn single(&self, v: Var) -> bool {
        self.count(v) == 1
    }

    /// Whether these are the closures and assignment counts of `other`.
    fn same(&self, other: &Known) -> bool {
        self.closures == other.closures
            && self
                .defs
                .keys()
                .chain(other.defs.keys())
                .all(|&v| self.count(v) == other.count(v))
    }

    fn count(&self, v: Var) -> u32 {
        let n = self.defs.get(&v).copied().unwrap_or(0);
        n - u32::from(self.excluded == Some(v) && n > 0)
    }

    /// Updates these closures of a function's instructions for the call
    /// assigning `dst` replaced by `region`, whose variables from `fresh`
    /// on are new; `false` when that may change more than the closures
    /// `region` makes (they are then to be made again).
    fn replaced(&mut self, dst: Option<Var>, region: &[Inst], fresh: u32) -> bool {
        let before = dst.map(|d| self.count(d));
        if let Some(d) = dst {
            if let Some(n) = self.defs.get_mut(&d) {
                *n -= 1;
            }
        }
        for inst in region {
            if let Some(v) = inst.def() {
                if v.0 < fresh && Some(v) != dst {
                    return false;
                }
                *self.defs.entry(v).or_default() += 1;
            }
        }
        if dst.map(|d| self.count(d)) != before {
            return false;
        }
        let had = dst.is_some_and(|d| self.closures.contains_key(&d));
        self.scan(region.iter());
        !dst.is_some_and(|d| !had && self.closures.contains_key(&d))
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

/// Expands the call `dst = func(args)` at `loc` in `f`: the body, with the
/// known closures resolved and the calls that became direct expanded in
/// turn. Returns the instructions and their locations if no call remains
/// (they may fail); otherwise undoes it (`f`'s new variables) and returns
/// `None`.
fn speculate(
    f: &mut Function,
    bodies: &[Option<Body>],
    caller: &Known,
    (func, dst, args, loc): (FuncId, Option<Var>, &[Var], SourceLoc),
    origins: &mut NewOrigins,
) -> Option<(Vec<Inst>, Vec<SourceLoc>)> {
    let mark = f.vars.len();
    let mut region = Vec::new();
    let mut locs = Vec::new();
    let body = bodies[func.0 as usize].as_ref()?;
    expand(f, (&mut region, &mut locs), body, dst, args, loc, origins);
    let mut expansions = 1;
    for _ in 0..2 * MAX_EXPANSIONS {
        // Closures known from the caller and from the expansion (the
        // caller's assignments exclude the call being replaced).
        let mut known = Known {
            defs: caller.defs.clone(),
            closures: caller.closures.clone(),
            excluded: caller.excluded,
        };
        for inst in &region {
            if let Some(d) = inst.def() {
                *known.defs.entry(d).or_default() += 1;
            }
        }
        known.scan(region.iter());
        let mut progress = false;
        let mut next = Vec::with_capacity(region.len());
        let mut next_locs = Vec::with_capacity(region.len());
        for (inst, loc) in region.into_iter().zip(locs) {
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
                    let out = (&mut next, &mut next_locs);
                    expand(f, out, body, dst, &args, loc, origins);
                    expansions += 1;
                    progress = true;
                }
                other => {
                    next.push(other);
                    next_locs.push(loc);
                }
            }
        }
        region = next;
        locs = next_locs;
        if !progress || region.len() > MAX_REGION {
            break;
        }
    }
    if region.len() <= MAX_REGION && region.iter().all(local) {
        Some((region, locs))
    } else {
        f.vars.truncate(mark);
        f.non_null.truncate(mark);
        None
    }
}

/// Marks the copies (from variable `base` on) of the callee variables in
/// `non_null` as never `null`.
fn copy_non_null(f: &mut Function, base: u32, non_null: &[bool]) {
    for (i, &n) in non_null.iter().enumerate() {
        if n {
            f.set_non_null(Var(base + i as u32));
        }
    }
}

/// Appends a copy of `body` for the call `dst = callee(args)` at `call` to
/// `out` (instructions and locations), with fresh variables of `f`.
fn expand(
    f: &mut Function,
    (out, out_locs): (&mut Vec<Inst>, &mut Vec<SourceLoc>),
    body: &Body,
    dst: Option<Var>,
    args: &[Var],
    call: SourceLoc,
    origins: &mut NewOrigins,
) {
    let base = f.vars.len() as u32;
    f.vars.extend_from_slice(&body.vars);
    copy_non_null(f, base, &body.non_null);
    let map = |v: Var| Var(base + v.0);
    for (p, a) in body.params.iter().zip(args) {
        out.push(param_copy(f, map(*p), *a));
        out_locs.push(call);
    }
    for (inst, &loc) in body.insts.iter().zip(&body.locs) {
        out.push(rename(inst, map));
        out_locs.push(origins.at(body.func, loc, call));
    }
    if let (Some(d), Some(r)) = (dst, body.ret) {
        out.push(Inst::Copy {
            dst: d,
            src: map(r),
        });
        out_locs.push(call);
    }
}

/// Passes the argument `src` to the inlined parameter `dst`. A `never`
/// parameter (an instance such as `String<never>`, called only from dead
/// code) holds an `i32` placeholder whatever the argument's type, as the
/// lowering gives it.
fn param_copy(f: &Function, dst: Var, src: Var) -> Inst {
    if f.vars[dst.0 as usize] == MTy::I32 && f.vars[src.0 as usize] != MTy::I32 {
        Inst::Const {
            dst,
            value: Const::I32(0),
        }
    } else {
        Inst::Copy { dst, src }
    }
}

/// `inst` with its variables renamed.
fn rename(inst: &Inst, m: impl Fn(Var) -> Var) -> Inst {
    let mut i = inst.clone();
    if let Some(d) = i.def_mut() {
        *d = m(*d);
    }
    i.uses_mut(|v| *v = m(*v));
    i
}

/// The body of `f` if calls of it may be inlined: straight-line code of
/// [`candidate`] instructions that reads no variable before assigning it
/// (inlined variables are not reset to zero).
fn inlinable(func: FuncId, f: &Function) -> Option<Body> {
    // Follow jumps from the entry block to a return.
    let mut insts = Vec::new();
    let mut locs = Vec::new();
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
        locs.extend((0..block.insts.len()).map(|i| block.loc_at(i)));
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
        if !candidate(inst) {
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
        func,
        vars: f.vars.clone(),
        non_null: f.non_null.clone(),
        params: f.params.clone(),
        insts,
        locs,
        ret,
    })
}

/// Whether `inst` may appear in an inlined body: it calls nothing, or it is
/// a call that speculative inlining may remove.
fn candidate(inst: &Inst) -> bool {
    local(inst) || matches!(inst, Inst::Call { .. } | Inst::CallClosure { .. })
}

/// Whether `inst` cannot call code of the program or of the host (it may
/// fail and allocate).
fn local(inst: &Inst) -> bool {
    !inst.may_call()
        && !matches!(
            inst,
            Inst::CaptureSet { .. }
                | Inst::DictNew { .. }
                | Inst::DictGet { .. }
                | Inst::DictSet { .. }
                | Inst::DictDelete { .. }
                | Inst::DictHas { .. }
                | Inst::DictKeys { .. }
                | Inst::CheckedCast { .. }
                | Inst::IfaceGet { .. }
                | Inst::IfaceSet { .. }
        )
}

/// Maximum blocks and instructions for acyclic multi-block function inlining
/// (not counting cold blocks).
const MAX_CFG_BLOCKS: usize = 12;
const MAX_CFG_INSTS: usize = 32;
/// Maximum cold blocks (every path from them throws) and their instructions.
const MAX_COLD_BLOCKS: usize = 4;
const MAX_COLD_INSTS: usize = 32;
/// Cap caller block count after multi-block inlining to avoid code bloat.
const MAX_CALLER_BLOCKS: usize = 256;

struct CfgBody {
    func: FuncId,
    vars: Vec<MTy>,
    non_null: Vec<bool>,
    params: Vec<Var>,
    blocks: Vec<Block>,
    /// See [`cold_blocks`].
    cold: Vec<bool>,
}

/// The blocks every path from which ends in a `throw`: error paths. They
/// may call anything when inlined, since they do not run normally.
fn cold_blocks(f: &Function) -> Vec<bool> {
    let mut cold = vec![false; f.blocks.len()];
    loop {
        let mut changed = false;
        for (b, block) in f.blocks.iter().enumerate() {
            if cold[b] {
                continue;
            }
            let now = match block.term {
                Terminator::Throw(_) => true,
                Terminator::Return(_) | Terminator::Unreachable => false,
                Terminator::Jump(_) | Terminator::Branch { .. } => {
                    block.term.successors().into_iter().all(|t| cold[t])
                }
            };
            if now {
                cold[b] = true;
                changed = true;
            }
        }
        if !changed {
            return cold;
        }
    }
}

/// Computes which functions in `prog` call nothing but such functions
/// (their instructions may fail), by a simple fixpoint over direct calls.
fn compute_leaves(prog: &Program) -> Vec<bool> {
    let n = prog.funcs.len();
    let mut leaves = vec![true; n];
    loop {
        let mut changed = false;
        for (fi, f) in prog.funcs.iter().enumerate() {
            if !leaves[fi] {
                continue;
            }
            let ok = f.blocks.iter().all(|b| {
                b.handler.is_none()
                    && matches!(
                        b.term,
                        Terminator::Jump(_) | Terminator::Branch { .. } | Terminator::Return(_)
                    )
                    && b.insts.iter().all(|inst| match inst {
                        Inst::Call { func, .. } => leaves[func.0 as usize],
                        _ => local(inst),
                    })
            });
            if !ok {
                leaves[fi] = false;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    leaves
}

/// Returns `Some(CfgBody)` if `f` is a small acyclic multi-block function
/// (`2..=MAX_CFG_BLOCKS`, `<= MAX_CFG_INSTS`) that calls only functions of
/// [`compute_leaves`] on its hot paths (cold blocks, from which every path
/// throws, may call anything), has no exception handlers, and defines every
/// local before any read on all paths.
fn inlinable_cfg(f: &Function, fi: usize, leaves: &[bool]) -> Option<CfgBody> {
    let nb = f.blocks.len();
    // (Unreachable blocks do not count, but bound the work.)
    if !(2..=4 * (MAX_CFG_BLOCKS + MAX_COLD_BLOCKS)).contains(&nb) {
        return None;
    }
    let cold = cold_blocks(f);
    if cold[0] {
        return None;
    }
    // Check acyclic (DFS 3-color) and non-failing instructions/terminators.
    let mut color = vec![0u8; nb]; // 0=unvisited, 1=visiting, 2=done
    fn check_acyclic(f: &Function, b: usize, color: &mut [u8]) -> bool {
        color[b] = 1;
        let ok = match f.blocks[b].term {
            Terminator::Return(_) | Terminator::Throw(_) => true,
            Terminator::Unreachable => false,
            Terminator::Jump(_) | Terminator::Branch { .. } => f.blocks[b]
                .term
                .successors()
                .into_iter()
                .all(|t| color[t] != 1 && (color[t] == 2 || check_acyclic(f, t, color))),
        };
        color[b] = 2;
        ok
    }
    if !check_acyclic(f, 0, &mut color) {
        return None;
    }
    // Size limits over the reachable blocks.
    let (mut hot_blocks, mut hot_insts, mut cold_count, mut cold_insts) = (0, 0, 0, 0);
    for (b, block) in f.blocks.iter().enumerate() {
        if color[b] == 0 {
            continue;
        }
        if block.insts.is_empty() && matches!(block.term, Terminator::Jump(_)) {
            // Left over by earlier inlining; costs nothing once merged.
            continue;
        }
        // Copies mostly disappear in copy propagation.
        let size = block
            .insts
            .iter()
            .filter(|i| !matches!(i, Inst::Copy { .. }))
            .count();
        if cold[b] {
            cold_count += 1;
            cold_insts += size;
        } else {
            hot_blocks += 1;
            hot_insts += size;
        }
    }
    if hot_blocks > MAX_CFG_BLOCKS
        || hot_insts > MAX_CFG_INSTS
        || cold_count > MAX_COLD_BLOCKS
        || cold_insts > MAX_COLD_INSTS
    {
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
            let ok = cold[bi]
                || match inst {
                    Inst::Call { func, .. } => func.0 as usize != fi && leaves[func.0 as usize],
                    _ => local(inst),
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
            for t in f.blocks[bi].term.successors() {
                prop(t, &cur);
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
            Terminator::Return(Some(v)) | Terminator::Throw(v) if !cur[v.0 as usize] => {
                return None
            }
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
        func: FuncId(fi as u32),
        vars: f.vars.clone(),
        non_null: f.non_null.clone(),
        params: f.params.clone(),
        blocks,
        cold,
    })
}

/// Inlines direct calls to small acyclic non-failing multi-block functions.
fn inline_small_cfg_round(prog: &mut Program, origins: &mut Origins) -> bool {
    let leaves = compute_leaves(prog);
    let bodies: Vec<Option<CfgBody>> = par::map(&prog.funcs, |fi, f| inlinable_cfg(f, fi, &leaves));
    if bodies.iter().all(Option::is_none) {
        return false;
    }

    let classes = &prog.classes;
    let known_origins = &*origins;
    let done = par::map_mut(&mut prog.funcs, |fi, f| {
        let origins = &mut NewOrigins::new(known_origins);
        // Calls on error paths are not worth inlining.
        let mut cold = cold_blocks(f);
        let mut changed_here = false;
        let mut bi = 0usize;
        while bi < f.blocks.len() && f.blocks.len() < MAX_CALLER_BLOCKS {
            if cold[bi] {
                bi += 1;
                continue;
            }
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
            copy_non_null(f, var_base, &body.non_null);
            let vmap = |v: Var| Var(var_base + v.0);

            let entry_id = BlockId(f.blocks.len() as u32);
            let blk_base = entry_id.0;
            let cont_id = BlockId(blk_base + body.blocks.len() as u32);

            // Parameter copies in caller block, then jump to callee entry.
            for (p, a) in body.params.iter().zip(&args) {
                let copy = param_copy(f, vmap(*p), *a);
                f.blocks[bi].insts.push(copy);
                f.blocks[bi].locs.push(call_loc);
            }
            f.blocks[bi].term = Terminator::Jump(entry_id);
            f.blocks[bi].term_loc = call_loc;

            // Cloned callee blocks with remapped vars/blocks and returns ->
            // jump to cont_id.
            for cb in &body.blocks {
                let mut insts: Vec<Inst> = cb.insts.iter().map(|i| rename(i, vmap)).collect();
                let mut locs: Vec<SourceLoc> = (0..insts.len())
                    .map(|i| origins.at(body.func, cb.loc_at(i), call_loc))
                    .collect();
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
                            locs.push(call_loc);
                        }
                        Terminator::Jump(cont_id)
                    }
                    Terminator::Unreachable => Terminator::Unreachable,
                    // Thrown to the caller's handler, with the frames of
                    // the inlined function (inlined locations).
                    Terminator::Throw(v) => Terminator::Throw(vmap(v)),
                };
                let term_loc = origins.at(body.func, cb.term_loc, call_loc);
                f.blocks.push(Block {
                    insts,
                    locs,
                    term,
                    term_loc,
                    handler: caller_handler,
                });
            }

            cold.extend_from_slice(&body.cold);
            cold.push(false);
            // Continuation block holds the rest of the caller block (placed
            // after callee blocks so returns jump forward, not backward).
            f.blocks.push(Block {
                insts: tail_insts,
                locs: tail_locs,
                term: orig_term,
                term_loc: orig_term_loc,
                handler: caller_handler,
            });
            changed_here = true;
            // Re-scan from continuation block (or next block) on subsequent
            // iterations.
            bi += 1;
        }
        if changed_here {
            // Unions boxed for the inlined body, and branches on what it
            // tests of them, go away, so that the function may be inlined
            // in turn.
            crate::escape::scalar_replace_function(f, classes);
            crate::cfg::simplify_function(f);
        }
        (changed_here, std::mem::take(&mut origins.locs))
    });
    let changed = done.iter().any(|d| d.0);
    let new = done.into_iter().map(|d| d.1).collect();
    origins.merge(&mut prog.funcs, new);
    changed
}

/// Straight-line body obtained when parameter `param_idx` is known to be
/// `undefined` (e.g. `new Promise()` omitting optional `executor`).
struct UndefGuardBody {
    param_idx: usize,
    body: Body,
}

fn inlinable_undef_guard(func: FuncId, f: &Function) -> Option<UndefGuardBody> {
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
    let mut undef_vars: HashSet<Var> = HashSet::default();
    let mut is_undef_test: HashMap<Var, (usize, bool)> = HashMap::default(); // var -> (param_idx, true_when_undef)
    for inst in &b0.insts {
        if !local(inst) {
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
    let mut locs: Vec<SourceLoc> = (0..b0.insts.len()).map(|i| b0.loc_at(i)).collect();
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
            if !local(inst) {
                return None;
            }
        }
        insts.extend(blk.insts.iter().cloned());
        locs.extend((0..blk.insts.len()).map(|i| blk.loc_at(i)));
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
            func,
            vars: f.vars.clone(),
            non_null: f.non_null.clone(),
            params: f.params.clone(),
            insts,
            locs,
            ret,
        },
    })
}

/// Specializes calls passing a known `Const::Undefined` to a callee whose entry
/// branches on that parameter and returns via a safe straight-line path.
fn inline_undef_guard_round(prog: &mut Program, origins: &mut Origins) -> bool {
    let guards: Vec<Option<UndefGuardBody>> = par::map(&prog.funcs, |i, f| {
        inlinable_undef_guard(FuncId(i as u32), f)
    });
    if guards.iter().all(Option::is_none) {
        return false;
    }
    let known_origins = &*origins;
    let done = par::map_mut(&mut prog.funcs, |_, f| {
        let mut changed = false;
        let origins = &mut NewOrigins::new(known_origins);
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
            let mut undef_vars: HashSet<Var> = HashSet::default();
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
                            let o = (&mut out, &mut out_locs);
                            expand(f, o, &g.body, dst, args, loc, origins);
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
        (changed, std::mem::take(&mut origins.locs))
    });
    let changed = done.iter().any(|d| d.0);
    let new = done.into_iter().map(|d| d.1).collect();
    origins.merge(&mut prog.funcs, new);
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
    let mut memo: HashMap<(FuncId, usize, FuncId), FuncId> = HashMap::default();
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
    let defs = crate::cfg::def_counts(g);
    let single = |v: &Var| defs[v.0 as usize] == 1;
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
