//! Integer arithmetic for integral `number` values (design doc 1.3, stage 2).
//!
//! TypeScript code has only `number` (`f64`), but many values are integers
//! of bounded size: integer constants, `x & 1023`, narrowed loop counters
//! ([`crate::narrow_int_loops`]) and sums, differences and products of those.
//! For such values `f64` arithmetic is exact, so the same arithmetic on `i64`
//! gives the same value (as long as it stays within ±2^53).
//!
//! This pass computes, for every `F64` variable, an interval of integers
//! that contains every value assigned to it (flow-insensitively: the join
//! over all its definitions; no `-0`). Each definition of such a variable
//! `x` gets a twin definition of an `I64` shadow `sx` computed with integer
//! instructions, and uses that want an integer (`ToInt32(x)` for `|`, `&`,
//! `>>`, …; `ToInt64(x)`) read the shadow instead. Floating-point
//! definitions nobody reads any more are then removed.

use std::collections::HashMap;

use crate::{BinOp, Const, ConvOp, Function, Inst, MTy, Program, UnOp, Var};

/// Largest magnitude of a tracked value: `f64` represents every integer up
/// to it exactly.
const LIMIT: f64 = 9_007_199_254_740_992.0; // 2^53

/// An interval of integers (bounds are integral `f64` within ±2^53).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Range {
    /// No definition seen yet.
    Bottom,
    Int(f64, f64),
    /// Not known to be an integer in range.
    Top,
}

impl Range {
    fn join(self, other: Range) -> Range {
        match (self, other) {
            (Range::Bottom, r) | (r, Range::Bottom) => r,
            (Range::Int(a, b), Range::Int(c, d)) => Range::Int(a.min(c), b.max(d)),
            _ => Range::Top,
        }
    }

    fn checked(lo: f64, hi: f64) -> Range {
        if lo >= -LIMIT && hi <= LIMIT && lo <= hi {
            Range::Int(lo, hi)
        } else {
            Range::Top
        }
    }
}

/// Rewrites integral `F64` arithmetic to `I64` in every function. Returns
/// whether anything changed.
pub fn integer_arithmetic(prog: &mut Program) -> bool {
    let mut changed = false;
    for f in &mut prog.funcs {
        changed |= function(f);
    }
    changed
}

/// The range of the value an instruction assigns, given the ranges of the
/// variables it reads (`r`).
fn transfer(inst: &Inst, r: &dyn Fn(Var) -> Range, vars: &[MTy]) -> Range {
    match *inst {
        Inst::Const {
            value: Const::F64(x),
            ..
        } => {
            if x.fract() == 0.0 && x.abs() <= LIMIT && !(x == 0.0 && x.is_sign_negative()) {
                Range::Int(x, x)
            } else {
                Range::Top
            }
        }
        Inst::Convert {
            op: ConvOp::I32ToF64,
            ..
        } => Range::Int(f64::from(i32::MIN), f64::from(i32::MAX)),
        Inst::Copy { src, .. } if vars[src.0 as usize] == MTy::F64 => r(src),
        Inst::Unary {
            op: UnOp::Neg,
            ty: MTy::F64,
            src,
            ..
        } => match r(src) {
            // `-0` is not an integer of the domain.
            Range::Int(a, b) if a > 0.0 || b < 0.0 => Range::Int(-b, -a),
            Range::Bottom => Range::Bottom,
            _ => Range::Top,
        },
        Inst::Binary {
            op,
            ty: MTy::F64,
            lhs,
            rhs,
            ..
        } => {
            let (a, b) = (r(lhs), r(rhs));
            if a == Range::Top || b == Range::Top {
                return Range::Top;
            }
            let (Range::Int(a0, a1), Range::Int(b0, b1)) = (a, b) else {
                return Range::Bottom;
            };
            match op {
                BinOp::Add => Range::checked(a0 + b0, a1 + b1),
                BinOp::Sub => Range::checked(a0 - b1, a1 - b0),
                BinOp::Mul => {
                    // `0 * -k` is `-0`.
                    let a_zero = a0 <= 0.0 && a1 >= 0.0;
                    let b_zero = b0 <= 0.0 && b1 >= 0.0;
                    if (a_zero && b0 < 0.0) || (b_zero && a0 < 0.0) {
                        return Range::Top;
                    }
                    let ps = [a0 * b0, a0 * b1, a1 * b0, a1 * b1];
                    let lo = ps.iter().copied().fold(f64::INFINITY, f64::min);
                    let hi = ps.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                    Range::checked(lo, hi)
                }
                _ => Range::Top,
            }
        }
        _ => Range::Top,
    }
}

/// Functions with more `F64` definitions than this are skipped.
const MAX_DEFS: usize = 4000;

/// The definitions of `F64` variables, for reaching definitions. Each
/// variable also has a pseudo-definition at the entry (its unknown initial
/// value, or a parameter).
struct Defs {
    /// Definition id -> variable.
    var: Vec<Var>,
    /// `(block, instruction)` -> definition id.
    at: HashMap<(usize, usize), usize>,
    /// Variable -> its definition ids.
    of_var: HashMap<Var, Vec<usize>>,
    /// Number of 64-bit words of a set of definitions.
    words: usize,
    /// Ids below this are the entry pseudo-definitions.
    n_entry: usize,
}

type Set = Vec<u64>;

fn has(s: &Set, d: usize) -> bool {
    s[d / 64] & (1 << (d % 64)) != 0
}

fn put(s: &mut Set, d: usize) {
    s[d / 64] |= 1 << (d % 64);
}

impl Defs {
    fn new(f: &Function) -> Option<(Defs, Set)> {
        let mut var = Vec::new();
        let mut at = HashMap::new();
        let mut of_var: HashMap<Var, Vec<usize>> = HashMap::new();
        for (v, ty) in f.vars.iter().enumerate() {
            if *ty == MTy::F64 {
                of_var.entry(Var(v as u32)).or_default().push(var.len());
                var.push(Var(v as u32));
            }
        }
        let n_entry = var.len();
        for (bi, b) in f.blocks.iter().enumerate() {
            for (ii, inst) in b.insts.iter().enumerate() {
                if let Some(d) = inst.def() {
                    if f.vars[d.0 as usize] == MTy::F64 {
                        at.insert((bi, ii), var.len());
                        of_var.entry(d).or_default().push(var.len());
                        var.push(d);
                    }
                }
            }
        }
        if var.len() == n_entry || var.len() - n_entry > MAX_DEFS {
            return None;
        }
        let words = var.len().div_ceil(64);
        let mut entry = vec![0u64; words];
        for d in 0..n_entry {
            put(&mut entry, d);
        }
        Some((
            Defs {
                var,
                at,
                of_var,
                words,
                n_entry,
            },
            entry,
        ))
    }

    /// After definition `d`: the other definitions of its variable no
    /// longer reach.
    fn assign(&self, s: &mut Set, d: usize) {
        for &o in &self.of_var[&self.var[d]] {
            s[o / 64] &= !(1 << (o % 64));
        }
        put(s, d);
    }

    /// Reaching definitions at the start of each block.
    fn reaching(&self, f: &Function, entry: Set) -> Vec<Set> {
        let n = f.blocks.len();
        let mut ins = vec![vec![0u64; self.words]; n];
        ins[0] = entry;
        let mut work: Vec<usize> = (0..n).collect();
        let mut queued = vec![true; n];
        while let Some(b) = work.pop() {
            queued[b] = false;
            let mut s = ins[b].clone();
            let mut all = s.clone();
            for ii in 0..f.blocks[b].insts.len() {
                if let Some(&d) = self.at.get(&(b, ii)) {
                    self.assign(&mut s, d);
                    put(&mut all, d);
                }
            }
            let mut flow = |t: usize, from: &Set, work: &mut Vec<usize>| {
                let mut grew = false;
                for (w, x) in ins[t].iter_mut().zip(from) {
                    let y = *w | x;
                    grew |= y != *w;
                    *w = y;
                }
                if grew && !queued[t] {
                    queued[t] = true;
                    work.push(t);
                }
            };
            match f.blocks[b].term {
                crate::Terminator::Jump(t) => flow(t.0 as usize, &s, &mut work),
                crate::Terminator::Branch { then, else_, .. } => {
                    flow(then.0 as usize, &s, &mut work);
                    flow(else_.0 as usize, &s, &mut work);
                }
                _ => {}
            }
            // An exception may leave the block after any instruction.
            if let Some((h, _)) = f.blocks[b].handler {
                flow(h.0 as usize, &all, &mut work);
            }
        }
        ins
    }

    /// The join of the ranges of the definitions of `v` in `s`.
    fn range(&self, s: &Set, v: Var, ranges: &[Range]) -> Range {
        let Some(ds) = self.of_var.get(&v) else {
            return Range::Top;
        };
        ds.iter()
            .filter(|&&d| has(s, d))
            .fold(Range::Bottom, |acc, &d| acc.join(ranges[d]))
    }
}

fn function(f: &mut Function) -> bool {
    let Some((defs, entry)) = Defs::new(f) else {
        return false;
    };
    let ins = defs.reaching(f, entry);
    let n_defs = defs.var.len();
    let mut ranges = vec![Range::Bottom; n_defs];
    // Entry pseudo-definitions (parameters, unassigned values) are unknown.
    for r in &mut ranges[..defs.n_entry] {
        *r = Range::Top;
    }
    // Fixpoint; a definition whose range keeps changing is widened to `Top`.
    // Definitions still `Bottom` afterwards (only fed by themselves) are
    // unknown, and the fixpoint runs again with that.
    let mut changes = vec![0u8; n_defs];
    for round in 0..2 {
        if round == 1 {
            for r in &mut ranges {
                if *r == Range::Bottom {
                    *r = Range::Top;
                }
            }
        }
        loop {
            let mut changed = false;
            for (bi, b) in f.blocks.iter().enumerate() {
                let mut s = ins[bi].clone();
                for (ii, inst) in b.insts.iter().enumerate() {
                    let Some(&d) = defs.at.get(&(bi, ii)) else {
                        continue;
                    };
                    if ranges[d] != Range::Top {
                        let r = |v: Var| defs.range(&s, v, &ranges);
                        let new = ranges[d].join(transfer(inst, &r, &f.vars));
                        if new != ranges[d] {
                            changes[d] = changes[d].saturating_add(1);
                            ranges[d] = if changes[d] > 4 { Range::Top } else { new };
                            changed = true;
                        }
                    }
                    defs.assign(&mut s, d);
                }
            }
            if !changed {
                break;
            }
        }
    }

    // Rewrite, walking the blocks with the reaching definitions again.
    let is_int = |s: &Set, v: Var| matches!(defs.range(s, v, &ranges), Range::Int(..));
    let mut shadow: HashMap<Var, Var> = HashMap::new();
    for (d, r) in ranges.iter().enumerate() {
        if matches!(r, Range::Int(..)) && !shadow.contains_key(&defs.var[d]) {
            let s = Var(f.vars.len() as u32);
            f.vars.push(MTy::I64);
            shadow.insert(defs.var[d], s);
        }
    }
    if shadow.is_empty() {
        return false;
    }
    let mut wanted = false;
    let mut blocks = std::mem::take(&mut f.blocks);
    for (bi, b) in blocks.iter_mut().enumerate() {
        let mut s = ins[bi].clone();
        let old = std::mem::take(&mut b.insts);
        let old_locs = std::mem::take(&mut b.locs);
        let keep_locs = !old_locs.is_empty();
        let mut insts = Vec::with_capacity(old.len());
        let mut locs = Vec::with_capacity(old_locs.len());
        for (ii, inst) in old.into_iter().enumerate() {
            let loc = old_locs.get(ii).copied().unwrap_or(crate::SourceLoc::NONE);
            // Integer uses read the shadow.
            let inst = match inst {
                Inst::Convert {
                    dst,
                    op: ConvOp::F64ToI32,
                    src,
                } if is_int(&s, src) => {
                    wanted = true;
                    Inst::Convert {
                        dst,
                        op: ConvOp::I64ToI32,
                        src: shadow[&src],
                    }
                }
                Inst::Convert {
                    dst,
                    op: ConvOp::F64ToI64,
                    src,
                } if is_int(&s, src) => {
                    wanted = true;
                    Inst::Copy {
                        dst,
                        src: shadow[&src],
                    }
                }
                other => other,
            };
            let def = defs.at.get(&(bi, ii)).copied();
            let twin = def
                .filter(|&d| matches!(ranges[d], Range::Int(..)))
                .map(|d| twin_of(&inst, shadow[&defs.var[d]], &shadow));
            insts.push(inst);
            if keep_locs {
                locs.push(loc);
            }
            if let Some(t) = twin {
                insts.push(t);
                if keep_locs {
                    locs.push(loc);
                }
            }
            if let Some(d) = def {
                defs.assign(&mut s, d);
            }
        }
        b.insts = insts;
        b.locs = locs;
    }
    f.blocks = blocks;
    // Without an integer use the twins are all dead.
    remove_dead(f);
    wanted
}

/// The `I64` twin of `inst` (a definition of a tracked variable) writing
/// shadow `s`.
fn twin_of(inst: &Inst, s: Var, shadow: &HashMap<Var, Var>) -> Inst {
    match *inst {
        Inst::Const {
            value: Const::F64(x),
            ..
        } => Inst::Const {
            dst: s,
            value: Const::I64(x as i64),
        },
        Inst::Convert {
            op: ConvOp::I32ToF64,
            src,
            ..
        } => Inst::Convert {
            dst: s,
            op: ConvOp::I32ToI64,
            src,
        },
        Inst::Copy { src, .. } => Inst::Copy {
            dst: s,
            src: shadow[&src],
        },
        Inst::Unary { op, src, .. } => Inst::Unary {
            dst: s,
            op,
            ty: MTy::I64,
            src: shadow[&src],
        },
        Inst::Binary { op, lhs, rhs, .. } => Inst::Binary {
            dst: s,
            op,
            ty: MTy::I64,
            lhs: shadow[&lhs],
            rhs: shadow[&rhs],
        },
        _ => unreachable!("not a tracked definition: {inst:?}"),
    }
}

/// Whether `inst` has no effect besides writing its destination.
fn is_pure(inst: &Inst) -> bool {
    match inst {
        Inst::Const { .. } | Inst::Copy { .. } => true,
        Inst::Unary { ty, .. } => matches!(ty, MTy::F64 | MTy::I32 | MTy::I64),
        Inst::Convert { op, .. } => matches!(
            op,
            ConvOp::I32ToI64
                | ConvOp::I32ToF64
                | ConvOp::I64ToI32
                | ConvOp::I64ToF64
                | ConvOp::F64ToI32
                | ConvOp::F64ToI64
        ),
        Inst::Binary { op, ty, .. } => match ty {
            MTy::F64 => true,
            MTy::I32 | MTy::I64 => !matches!(op, BinOp::Div | BinOp::Rem | BinOp::Pow),
            _ => false,
        },
        _ => false,
    }
}

/// Removes pure definitions of variables nothing reads.
fn remove_dead(f: &mut Function) {
    loop {
        let mut uses = vec![0u32; f.vars.len()];
        for b in &f.blocks {
            for inst in &b.insts {
                inst.uses(|v| uses[v.0 as usize] += 1);
            }
            b.term.uses(|v| uses[v.0 as usize] += 1);
            if let Some((_, c)) = b.handler {
                uses[c.0 as usize] += 1;
            }
        }
        for &p in &f.params {
            uses[p.0 as usize] += 1;
        }
        let mut removed = false;
        for b in &mut f.blocks {
            let keep: Vec<bool> = b
                .insts
                .iter()
                .map(|inst| match inst.def() {
                    Some(d) if is_pure(inst) => uses[d.0 as usize] > 0,
                    _ => true,
                })
                .collect();
            if keep.iter().all(|&k| k) {
                continue;
            }
            removed = true;
            let mut k = keep.iter();
            b.insts.retain(|_| *k.next().unwrap());
            if !b.locs.is_empty() {
                let mut k = keep.iter();
                b.locs.retain(|_| *k.next().unwrap());
            }
        }
        if !removed {
            break;
        }
    }
}
