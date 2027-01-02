//! Null checks.
//!
//! As in JavaScript, any reference may be `null` or `undefined` whatever its
//! static type (an element read out of bounds, a field read before it is
//! assigned, a type assertion), and using one as an object is a
//! `TypeError`. The lowering puts a [`Inst::CheckNonNull`] naming the
//! property before the accesses it knows the names of; this pass makes the
//! checks complete and cheap:
//!
//! * every instruction that dereferences a reference ([`derefs`]) gets a check
//!   before it unless the value is already known not to be `null` or
//!   `undefined` there;
//! * a check of a value already known not to be is removed;
//! * [`Function::non_null`] is recomputed: the variables that hold a non-null
//!   value wherever they are read (every assignment makes one).
//!
//! "Known" is a forward dataflow over the blocks: a variable is non-null
//! after a check of it or an instruction that makes a fresh object, until
//! it is assigned again; on the edge of a branch on a type test that rules
//! out `undefined` / `null`; at a join, when it is on every incoming edge.
//! In the module's initialization, a global variable assigned only once in
//! the program is known non-null after it is assigned a known one.

use crate::mir::{
    cfg, par, BlockId, CmpOp, Function, Inst, MTy, NullKey, NullOp, Program, Terminator, TypeTest,
    Var,
};

/// Completes the null checks of every function and removes redundant ones.
pub fn insert_null_checks(prog: &mut Program) {
    let mut sets = vec![0u32; prog.globals.len()];
    for f in &prog.funcs {
        for b in &f.blocks {
            for inst in &b.insts {
                if let Inst::GlobalSet { global, .. } = inst {
                    sets[*global as usize] += 1;
                }
            }
        }
    }
    let once: Vec<bool> = sets.iter().map(|&n| n == 1).collect();
    let init = prog.init.0 as usize;
    par::map_mut_with(&mut prog.funcs, Scratch::default, |s, i, f| {
        null_checks(f, if i == init { &once } else { &[] }, s);
    });
}

/// The references instruction `inst` dereferences (they must not be
/// `null` or `undefined`).
pub fn derefs(inst: &Inst, mut f: impl FnMut(Var)) {
    match inst {
        Inst::StrLen { string, .. }
        | Inst::StrIndex { string, .. }
        | Inst::StrCodeUnit { string, .. }
        | Inst::StrCodePointStr { string, .. }
        | Inst::StrCharLen { string, .. } => f(*string),
        Inst::ArrayLen { array, .. }
        | Inst::ArrayGet { array, .. }
        | Inst::ArraySet { array, .. }
        | Inst::ArrayStoreCheck { array, .. }
        | Inst::ArrayPush { array, .. }
        | Inst::ArrayPop { array, .. } => f(*array),
        Inst::TypeTest {
            src,
            test: TypeTest::RefElems,
            ..
        } => f(*src),
        Inst::FieldGet { object, .. }
        | Inst::FieldSet { object, .. }
        | Inst::IfaceGet { object, .. }
        | Inst::IfaceSet { object, .. } => f(*object),
        Inst::CallVirtual { args, .. }
        | Inst::CallIface { args, .. }
        | Inst::CallClosure { args, .. } => f(args[0]),
        Inst::DictGet { dict, .. }
        | Inst::DictSet { dict, .. }
        | Inst::DictDelete { dict, .. }
        | Inst::DictHas { dict, .. }
        | Inst::DictKeys { dict, .. } => f(*dict),
        // Boxes and closure environments are made by the compiler and are
        // never `null`; unboxing gives `undefined` / `null` in the
        // primitive's representation; the runtime operations on the other
        // references (comparisons, formatting, type tests) accept `null` and
        // `undefined`, and so do intrinsics, whose arguments the lowering
        // checks by their static types.
        Inst::Const { .. }
        | Inst::Copy { .. }
        | Inst::UnboxPrim { .. }
        | Inst::ArrayTag { .. }
        | Inst::Unary { .. }
        | Inst::Intrinsic { .. }
        | Inst::Math { .. }
        | Inst::Binary { .. }
        | Inst::Compare { .. }
        | Inst::Convert { .. }
        | Inst::Concat { .. }
        | Inst::GlobalGet { .. }
        | Inst::GlobalSet { .. }
        | Inst::Call { .. }
        | Inst::CallHost { .. }
        | Inst::ToIndex { .. }
        | Inst::ArrayNew { .. }
        | Inst::NewObject { .. }
        | Inst::FieldsInit { .. }
        | Inst::FieldsCopy { .. }
        | Inst::InstanceOf { .. }
        | Inst::BoxNew { .. }
        | Inst::BoxGet { .. }
        | Inst::BoxSet { .. }
        | Inst::CaptureGet { .. }
        | Inst::CaptureSet { .. }
        | Inst::NewClosure { .. }
        | Inst::BoxPrim { .. }
        | Inst::TypeTest { .. }
        | Inst::TypeOf { .. }
        | Inst::ValueEq { .. }
        | Inst::CheckNonNull { .. }
        | Inst::CheckedCast { .. }
        | Inst::DynGet { .. }
        | Inst::DictNew { .. }
        | Inst::DynCall { .. }
        | Inst::DynIndex { .. } => {}
    }
}

/// Whether the value instruction `inst` assigns is never `null` or
/// `undefined`, given which variables are (`known`).
pub(crate) fn makes_non_null(inst: &Inst, known: &dyn Fn(Var) -> bool) -> bool {
    match inst {
        Inst::Const { value, .. } => matches!(value, crate::mir::Const::Str(_)),
        Inst::Copy { src, .. } => known(*src),
        Inst::Concat { .. }
        | Inst::StrCodePointStr { .. }
        | Inst::ArrayNew { .. }
        | Inst::NewObject { .. }
        | Inst::BoxNew { .. }
        | Inst::NewClosure { .. }
        | Inst::DictNew { .. }
        | Inst::DictKeys { .. } => true,
        // (A `number` or `boolean` may be `undefined` in its representation.)
        Inst::BoxPrim { kind, .. } => !kind.holds_missing(),
        // Formatting makes a string.
        Inst::Convert { op, .. } => matches!(
            op,
            crate::mir::ConvOp::NullSafeAddr
                | crate::mir::ConvOp::UnionToStr
                | crate::mir::ConvOp::BoolToStr
                | crate::mir::ConvOp::I32ToStr
                | crate::mir::ConvOp::I64ToStr
                | crate::mir::ConvOp::F32ToStr
                | crate::mir::ConvOp::F64ToStr
        ),
        _ => false,
    }
}

/// A set of variables known to be non-null.
#[derive(Default)]
struct Known(Vec<u64>);

/// One [`Known`] a block.
#[derive(Default)]
struct Blocks {
    words: usize,
    sets: Vec<u64>,
}

/// Memory used for one function after another.
#[derive(Default)]
struct Scratch {
    /// What is known where each block starts, and where it ends.
    entry: Blocks,
    exit: Blocks,
    /// What is known at the instruction looked at, and on a way to a block.
    known: Known,
    edge: Known,
    /// By block, whether it is a handler.
    handlers: Vec<bool>,
}

impl Blocks {
    /// Makes every set full: the identity of the meet.
    fn fill(&mut self, blocks: usize, n: usize) {
        self.words = n.div_ceil(64);
        self.sets.clear();
        self.sets.resize(blocks * self.words, u64::MAX);
    }

    fn at(&self, block: usize) -> &[u64] {
        &self.sets[block * self.words..][..self.words]
    }

    fn put(&mut self, block: usize, k: &Known) {
        self.sets[block * self.words..][..self.words].copy_from_slice(&k.0);
    }
}

impl Known {
    fn empty(n: usize) -> Self {
        Known(vec![0; n.div_ceil(64)])
    }

    /// Becomes an empty set of `n` variables.
    fn reset(&mut self, n: usize) {
        self.0.clear();
        self.0.resize(n.div_ceil(64), 0);
    }

    fn has(&self, v: Var) -> bool {
        self.0[v.0 as usize / 64] >> (v.0 % 64) & 1 != 0
    }

    fn set(&mut self, v: Var, on: bool) {
        let (w, b) = (v.0 as usize / 64, v.0 % 64);
        if on {
            self.0[w] |= 1 << b;
        } else {
            self.0[w] &= !(1 << b);
        }
    }

    fn meet(&mut self, other: &[u64]) {
        for (a, b) in self.0.iter_mut().zip(other) {
            *a &= *b;
        }
    }
}

/// The variables known non-null on entry to a function: the closure
/// object of a closure and the parameters marked non-null (a method's
/// receiver).
fn entry_known(f: &Function, n: usize) -> Known {
    let mut k = Known::empty(n);
    for &p in &f.params {
        if f.is_non_null(p) {
            k.set(p, true);
        }
    }
    if f.captures.is_some() {
        if let Some(&env) = f.params.first() {
            k.set(env, true);
        }
    }
    k
}

/// The global variables assigned once in the program (`once`, empty
/// outside the module's initialization), tracked in [`Known`] after the
/// `base` variables.
#[derive(Clone, Copy)]
struct Globals<'a> {
    base: usize,
    once: &'a [bool],
}

impl Globals<'_> {
    fn bit(&self, g: u32) -> Option<Var> {
        self.once
            .get(g as usize)
            .is_some_and(|&o| o)
            .then(|| Var((self.base + g as usize) as u32))
    }
}

/// Applies instruction `inst` to `known` (after its checks).
fn step(inst: &Inst, known: &mut Known, g: Globals) {
    derefs(inst, |v| known.set(v, true));
    match *inst {
        Inst::CheckNonNull { src, .. } => known.set(src, true),
        Inst::GlobalSet { global, src } => {
            if let Some(b) = g.bit(global) {
                known.set(b, known.has(src));
            }
        }
        _ => {}
    }
    if let Some(d) = inst.def() {
        let non_null = match *inst {
            Inst::GlobalGet { global, .. } => g.bit(global).is_some_and(|b| known.has(b)),
            _ => makes_non_null(inst, &|v| known.has(v)),
        };
        known.set(d, non_null);
    }
}

fn null_checks(f: &mut Function, once: &[bool], s: &mut Scratch) {
    let g = Globals {
        base: f.vars.len(),
        once,
    };
    let n = f.vars.len() + once.len();
    let nb = f.blocks.len();
    if nb == 0 {
        return;
    }
    let preds = cfg::preds(f, false);
    let Scratch {
        entry,
        exit,
        known: k,
        edge,
        handlers,
    } = s;
    handlers.clear();
    handlers.resize(nb, false);
    for (h, _) in f.blocks.iter().filter_map(|b| b.handler) {
        handlers[h.0 as usize] = true;
    }
    // Entry states, iterated to the greatest fixed point (unvisited blocks
    // start as "everything", the identity of the meet).
    let at_entry = entry_known(f, n);
    entry.fill(nb, n);
    exit.fill(nb, n);
    k.reset(n);
    edge.reset(n);
    let facts = BranchFacts::of(f);
    let mut changed = true;
    // (Without a jump back, one round in order finds it all.)
    let again = cfg::goes_back(f);
    while changed {
        changed = false;
        for bi in 0..nb {
            if bi == 0 {
                k.0.copy_from_slice(&at_entry.0);
            } else if handlers[bi] || preds[bi].is_empty() {
                // (Entered from anywhere in the blocks it guards.)
                k.0.fill(0);
            } else {
                k.0.fill(u64::MAX);
                for &p in &preds[bi] {
                    let proven = facts.on_edge(p, bi);
                    if proven.is_empty() {
                        k.meet(exit.at(p));
                    } else {
                        edge.0.copy_from_slice(exit.at(p));
                        for &v in proven {
                            edge.set(v, true);
                        }
                        k.meet(&edge.0);
                    }
                }
            }
            entry.put(bi, k);
            for inst in &f.blocks[bi].insts {
                step(inst, k, g);
            }
            if k.0 != exit.at(bi) {
                exit.put(bi, k);
                changed = again;
            }
        }
    }
    // Rewrite each block from its entry state: the checks to take out, and
    // those to put before an instruction.
    let mut redundant: Vec<usize> = Vec::new();
    let mut missing: Vec<(usize, Var)> = Vec::new();
    for (bi, block) in f.blocks.iter_mut().enumerate() {
        k.0.copy_from_slice(entry.at(bi));
        redundant.clear();
        missing.clear();
        // (Those of instructions added without one are at the end.)
        block.locs.resize(block.insts.len(), Default::default());
        for (i, inst) in block.insts.iter().enumerate() {
            if let Inst::CheckNonNull { src, .. } = *inst {
                if k.has(src) {
                    redundant.push(i);
                    continue;
                }
            }
            derefs(inst, |v| {
                let mut before = missing.iter().rev().take_while(|m| m.0 == i);
                if !k.has(v) && before.all(|m| m.1 != v) {
                    missing.push((i, v));
                }
            });
            step(inst, k, g);
        }
        if redundant.is_empty() && missing.is_empty() {
            continue;
        }
        if missing.is_empty() {
            let mut redundant = redundant.iter().peekable();
            block.retain(|i, _| redundant.next_if_eq(&&i).is_none());
            continue;
        }
        let len = block.insts.len() + missing.len() - redundant.len();
        let old = std::mem::replace(&mut block.insts, Vec::with_capacity(len));
        let old_locs = std::mem::replace(&mut block.locs, Vec::with_capacity(len));
        let mut redundant = redundant.iter().peekable();
        let mut missing = missing.iter().peekable();
        for (i, inst) in old.into_iter().enumerate() {
            if redundant.next_if_eq(&&i).is_some() {
                continue;
            }
            let loc = old_locs[i];
            while let Some(&(_, src)) = missing.next_if(|m| m.0 == i) {
                let check = Inst::CheckNonNull {
                    src,
                    op: NullOp::Use,
                    key: NullKey::None,
                };
                block.push(check, loc);
            }
            block.push(inst, loc);
        }
    }
    f.non_null = always_non_null(f);
}

/// What the branches at the ends of the blocks prove.
struct BranchFacts {
    /// By block: the one it goes to when what it tests is not `undefined`
    /// or `null`, and where the variables holding that end in `vars`.
    edges: Vec<(Option<BlockId>, usize)>,
    vars: Vec<Var>,
}

impl BranchFacts {
    fn of(f: &Function) -> Self {
        let mut facts = Self {
            edges: Vec::with_capacity(f.blocks.len()),
            vars: Vec::new(),
        };
        for b in &f.blocks {
            let to = branch_fact(b, &mut facts.vars);
            facts.edges.push((to, facts.vars.len()));
        }
        facts
    }

    /// The variables known to be non-null where block `from` goes to `to`.
    fn on_edge(&self, from: usize, to: usize) -> &[Var] {
        let (proves, end) = self.edges[from];
        if proves != Some(BlockId(to as u32)) {
            return &[];
        }
        let start = from.checked_sub(1).map_or(0, |b| self.edges[b].1);
        &self.vars[start..end]
    }
}

/// The block that the branch at the end of `block` goes to when it proves a
/// variable non-null, which is added to `vars` with the copies of it the
/// block made: when the condition is a type test that fails on `undefined`
/// and `null` and passes, `x instanceof A` passes, or `x == null` fails
/// (through `!`).
fn branch_fact(block: &crate::mir::Block, vars: &mut Vec<Var>) -> Option<BlockId> {
    let Terminator::Branch { cond, then, else_ } = block.term else {
        return None;
    };
    if then == else_ {
        return None;
    }
    // Whether the condition is what was found to be tested, not its
    // opposite.
    let mut positive = true;
    let mut c = cond;
    let mut found = None;
    for (i, inst) in block.insts.iter().enumerate().rev() {
        match *inst {
            Inst::Unary {
                dst,
                op: crate::mir::UnOp::Not,
                src,
                ..
            } if dst == c => {
                positive = !positive;
                c = src;
            }
            Inst::Copy { dst, src } if dst == c => c = src,
            Inst::TypeTest { dst, src, test } if dst == c => {
                let passes = match test {
                    TypeTest::Nullish => false,
                    TypeTest::Null | TypeTest::Undefined => return None,
                    _ => true,
                };
                found = Some((i, src, if passes == positive { then } else { else_ }));
                break;
            }
            // (Nothing missing is an instance of a class.)
            Inst::InstanceOf { dst, object, .. } if dst == c => {
                found = Some((i, object, if positive { then } else { else_ }));
                break;
            }
            _ if inst.def() == Some(c) => return None,
            _ => {}
        }
    }
    let (at, x, to) = found?;
    // The variables holding the tested value at the end of the block: `x`
    // and its copies, made before or after the test, while not reassigned.
    let start = vars.len();
    vars.push(x);
    for (i, inst) in block.insts.iter().enumerate() {
        let Some(d) = inst.def() else { continue };
        match *inst {
            Inst::Copy { src, .. } if vars[start..].contains(&src) => {
                if !vars[start..].contains(&d) {
                    vars.push(d);
                }
            }
            _ if d == x && i < at => {
                vars.truncate(start);
                vars.push(x);
            }
            _ => {
                if let Some(i) = vars[start..].iter().position(|&v| v == d) {
                    vars.remove(start + i);
                }
            }
        }
    }
    Some(to)
}

/// The variables every assignment of which makes a non-null value
/// (parameters are assigned by the caller, so are not, except the closure
/// object of a closure and those marked non-null, a method's receiver).
fn always_non_null(f: &Function) -> Vec<bool> {
    let n = f.vars.len();
    let mut out = vec![true; n];
    for &p in &f.params {
        out[p.0 as usize] = f.is_non_null(p);
    }
    if f.captures.is_some() {
        if let Some(&env) = f.params.first() {
            out[env.0 as usize] = true;
        }
    }
    for b in &f.blocks {
        if let Some((_, v)) = b.handler {
            out[v.0 as usize] = false;
        }
    }
    // Copies depend on their sources: iterate to a fixed point.
    loop {
        let mut changed = false;
        for b in &f.blocks {
            for inst in &b.insts {
                if let Some(d) = inst.def() {
                    if out[d.0 as usize] && !makes_non_null(inst, &|v| out[v.0 as usize]) {
                        out[d.0 as usize] = false;
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    // Variables never assigned (unused) are left out.
    let mut assigned = vec![false; n];
    for &p in &f.params {
        assigned[p.0 as usize] = true;
    }
    for b in &f.blocks {
        for inst in &b.insts {
            if let Some(d) = inst.def() {
                assigned[d.0 as usize] = true;
            }
        }
    }
    for (o, a) in out.iter_mut().zip(assigned) {
        *o &= a;
    }
    // Nor those read where nothing may have been assigned yet (a `var` of a
    // block that did not run). Asked only where comparing strings relies on it,
    // as finding out takes a pass of its own, and not for those assigned
    // before in the same block or in the first one (most literals).
    let assigns = |insts: &[Inst], v: Var| insts.iter().rev().any(|i| i.def() == Some(v));
    let first = &f.blocks[0].insts;
    let relies = |b: usize, i: usize, v: Var| {
        out[v.0 as usize]
            && !assigns(&f.blocks[b].insts[..i], v)
            && (b == 0 || !assigns(first, v))
            && !f.params.contains(&v)
    };
    let compares = |b: usize, i: usize, inst: &Inst| match *inst {
        Inst::Compare {
            op: CmpOp::Eq | CmpOp::Ne,
            ty: MTy::Str,
            lhs,
            rhs,
            ..
        } => relies(b, i, lhs) || relies(b, i, rhs),
        _ => false,
    };
    let unsure =
        f.blocks.iter().enumerate().any(|(b, block)| {
            (block.insts.iter().enumerate()).any(|(i, inst)| compares(b, i, inst))
        });
    if unsure {
        for v in crate::mir::live::liveness(f).live_in.of(0).iter() {
            out[v.0 as usize] &= f.params.contains(&v);
        }
    }
    out
}

/// The variables of `f` that, when `boolean`, are always `false` or `true`
/// (0 / 1): each definition computes a truth value. Parameters, caught
/// values, reads of slots and call results may also be `undefined` /
/// `null` in the boolean representation (2 / 4), so a branch on them tests
/// the low bit.
pub fn plain_bools(f: &Function) -> Vec<bool> {
    let mut plain: Vec<bool> = f.vars.iter().map(|&t| t == MTy::Bool).collect();
    for p in &f.params {
        plain[p.0 as usize] = false;
    }
    let mut copies = Vec::new();
    for block in &f.blocks {
        if let Some((_, v)) = block.handler {
            plain[v.0 as usize] = false;
        }
        for inst in &block.insts {
            let Some(dst) = inst.def() else { continue };
            if !plain[dst.0 as usize] {
                continue;
            }
            match *inst {
                Inst::Copy { dst, src } => copies.push((dst, src)),
                Inst::GlobalGet { .. }
                | Inst::Call { .. }
                | Inst::CallHost { .. }
                | Inst::ArrayGet { .. }
                | Inst::ArrayPop { .. }
                | Inst::FieldGet { .. }
                | Inst::CallVirtual { .. }
                | Inst::IfaceGet { .. }
                | Inst::CallIface { .. }
                | Inst::BoxGet { .. }
                | Inst::CaptureGet { .. }
                | Inst::CallClosure { .. }
                | Inst::UnboxPrim { .. }
                | Inst::CheckedCast { .. }
                | Inst::DynGet { .. }
                | Inst::DictGet { .. }
                | Inst::DynCall { .. }
                | Inst::DynIndex { .. } => plain[dst.0 as usize] = false,
                // (All others, so that a new instruction is thought about.)
                Inst::Const { .. }
                | Inst::Unary { .. }
                | Inst::Math { .. }
                | Inst::Binary { .. }
                | Inst::Compare { .. }
                | Inst::Convert { .. }
                | Inst::Concat { .. }
                | Inst::Intrinsic { .. }
                | Inst::StrLen { .. }
                | Inst::StrIndex { .. }
                | Inst::StrCodeUnit { .. }
                | Inst::StrCodePointStr { .. }
                | Inst::StrCharLen { .. }
                | Inst::ToIndex { .. }
                | Inst::ArrayNew { .. }
                | Inst::ArrayLen { .. }
                | Inst::ArrayPush { .. }
                | Inst::NewObject { .. }
                | Inst::InstanceOf { .. }
                | Inst::BoxNew { .. }
                | Inst::NewClosure { .. }
                | Inst::BoxPrim { .. }
                | Inst::TypeTest { .. }
                | Inst::TypeOf { .. }
                | Inst::ValueEq { .. }
                | Inst::DictNew { .. }
                | Inst::DictDelete { .. }
                | Inst::DictHas { .. }
                | Inst::ArrayStoreCheck { .. }
                | Inst::DictKeys { .. } => {}
                // (They write no variable.)
                Inst::GlobalSet { .. }
                | Inst::ArraySet { .. }
                | Inst::FieldSet { .. }
                | Inst::FieldsInit { .. }
                | Inst::FieldsCopy { .. }
                | Inst::IfaceSet { .. }
                | Inst::BoxSet { .. }
                | Inst::CaptureSet { .. }
                | Inst::CheckNonNull { .. }
                | Inst::ArrayTag { .. }
                | Inst::DictSet { .. } => {}
            }
        }
    }
    // A copy is plain when its source is (to a fixed point: copies form
    // cycles through loops).
    let mut changed = true;
    while changed {
        changed = false;
        for &(dst, src) in &copies {
            if plain[dst.0 as usize] && !plain[src.0 as usize] {
                plain[dst.0 as usize] = false;
                changed = true;
            }
        }
    }
    plain
}
