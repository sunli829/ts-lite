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

use crate::{
    cfg, par, BlockId, Function, Inst, MTy, NullKey, NullOp, Program, Terminator, TypeTest, Var,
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
    par::map_mut(&mut prog.funcs, |i, f| {
        null_checks(f, if i == init { &once } else { &[] })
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
        Inst::Const { value, .. } => matches!(value, crate::Const::Str(_)),
        Inst::Copy { src, .. } => known(*src),
        Inst::Concat { .. }
        | Inst::StrCodePointStr { .. }
        | Inst::ArrayNew { .. }
        | Inst::NewObject { .. }
        | Inst::BoxNew { .. }
        | Inst::NewClosure { .. }
        | Inst::BoxPrim { .. }
        | Inst::DictNew { .. }
        | Inst::DictKeys { .. } => true,
        // Formatting makes a string.
        Inst::Convert { op, .. } => matches!(
            op,
            crate::ConvOp::NullSafeAddr
                | crate::ConvOp::UnionToStr
                | crate::ConvOp::BoolToStr
                | crate::ConvOp::I32ToStr
                | crate::ConvOp::I64ToStr
                | crate::ConvOp::F32ToStr
                | crate::ConvOp::F64ToStr
        ),
        _ => false,
    }
}

/// A set of variables known to be non-null.
#[derive(Clone, PartialEq)]
struct Known(Vec<u64>);

impl Known {
    fn empty(n: usize) -> Self {
        Known(vec![0; n.div_ceil(64)])
    }

    fn full(n: usize) -> Self {
        Known(vec![u64::MAX; n.div_ceil(64)])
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

    fn meet(&mut self, other: &Known) {
        for (a, b) in self.0.iter_mut().zip(&other.0) {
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

fn null_checks(f: &mut Function, once: &[bool]) {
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
    let handlers: Vec<bool> = {
        let mut h = vec![false; nb];
        for b in &f.blocks {
            if let Some((hb, _)) = b.handler {
                h[hb.0 as usize] = true;
            }
        }
        h
    };
    // Entry states, iterated to the greatest fixed point (unvisited blocks
    // start as "everything", the identity of the meet).
    let mut entry: Vec<Known> = vec![Known::full(n); nb];
    entry[0] = entry_known(f, n);
    let mut exit: Vec<Known> = vec![Known::full(n); nb];
    let mut changed = true;
    // (Without a jump back, one round in order finds it all.)
    let again = cfg::goes_back(f);
    while changed {
        changed = false;
        for bi in 0..nb {
            let mut k = if bi == 0 {
                entry_known(f, n)
            } else if handlers[bi] || preds[bi].is_empty() {
                // (Entered from anywhere in the blocks it guards.)
                Known::empty(n)
            } else {
                let mut k = Known::full(n);
                for &p in &preds[bi] {
                    match branch_fact(&f.blocks[p], BlockId(bi as u32)) {
                        Some(vs) => {
                            let mut e = exit[p].clone();
                            for v in vs {
                                e.set(v, true);
                            }
                            k.meet(&e);
                        }
                        None => k.meet(&exit[p]),
                    }
                }
                k
            };
            entry[bi] = k.clone();
            for inst in &f.blocks[bi].insts {
                step(inst, &mut k, g);
            }
            if k != exit[bi] {
                exit[bi] = k;
                changed = again;
            }
        }
    }
    // Rewrite each block from its entry state.
    for (bi, k0) in entry.into_iter().enumerate() {
        let mut k = k0;
        let block = &mut f.blocks[bi];
        let old = std::mem::take(&mut block.insts);
        let old_locs = std::mem::take(&mut block.locs);
        let mut insts = Vec::with_capacity(old.len());
        let mut locs = Vec::with_capacity(old.len());
        for (i, inst) in old.into_iter().enumerate() {
            let loc = old_locs.get(i).copied().unwrap_or_default();
            if let Inst::CheckNonNull { src, .. } = inst {
                if k.has(src) {
                    continue;
                }
            }
            let mut missing = Vec::new();
            derefs(&inst, |v| {
                if !k.has(v) && !missing.contains(&v) {
                    missing.push(v);
                }
            });
            for v in missing {
                insts.push(Inst::CheckNonNull {
                    src: v,
                    op: NullOp::Use,
                    key: NullKey::None,
                });
                locs.push(loc);
                k.set(v, true);
            }
            step(&inst, &mut k, g);
            insts.push(inst);
            locs.push(loc);
        }
        block.insts = insts;
        block.locs = locs;
    }
    f.non_null = always_non_null(f);
}

/// The variables a branch at the end of `block` proves non-null on its
/// edge to `succ`: the tested variable (and the copies of it the block
/// made) when the condition is a type test that fails on `undefined` and
/// `null` and the edge is taken when it passes, or `x == null` and the edge
/// is taken when it fails (through `!`).
fn branch_fact(block: &crate::Block, succ: BlockId) -> Option<Vec<Var>> {
    let Terminator::Branch { cond, then, else_ } = block.term else {
        return None;
    };
    if then == else_ {
        return None;
    }
    let mut positive = then == succ;
    let mut c = cond;
    let mut at = None;
    for (i, inst) in block.insts.iter().enumerate().rev() {
        match *inst {
            Inst::Unary {
                dst,
                op: crate::UnOp::Not,
                src,
                ..
            } if dst == c => {
                positive = !positive;
                c = src;
            }
            Inst::Copy { dst, src } if dst == c => c = src,
            Inst::TypeTest { dst, src, test } if dst == c => {
                let proves = match test {
                    TypeTest::Nullish => !positive,
                    TypeTest::Null | TypeTest::Undefined => false,
                    _ => positive,
                };
                if !proves {
                    return None;
                }
                at = Some((i, src));
                break;
            }
            _ if inst.def() == Some(c) => return None,
            _ => {}
        }
    }
    let (at, x) = at?;
    // The variables holding the tested value at the end of the block: `x`
    // and its copies, made before or after the test, while not reassigned.
    let mut same = vec![x];
    for (i, inst) in block.insts.iter().enumerate() {
        let Some(d) = inst.def() else { continue };
        match *inst {
            Inst::Copy { src, .. } if same.contains(&src) => {
                if !same.contains(&d) {
                    same.push(d);
                }
            }
            _ if d == x && i < at => same = vec![x],
            _ => same.retain(|&v| v != d),
        }
    }
    Some(same)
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
                | Inst::DictKeys { .. } => {}
                // (They write no variable.)
                Inst::GlobalSet { .. }
                | Inst::ArraySet { .. }
                | Inst::FieldSet { .. }
                | Inst::IfaceSet { .. }
                | Inst::BoxSet { .. }
                | Inst::CaptureSet { .. }
                | Inst::CheckNonNull { .. }
                | Inst::ArrayTag { .. }
                | Inst::ArrayStoreCheck { .. }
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
