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
//! `>>`, …; `ToInt64(x)`), array indices (`ToIndex(x)`) and comparisons of
//! two such values read the shadow instead. A variable taking part in that
//! integer computation whose every read sees a tracked value is read from
//! its shadow everywhere (converted back where a `number` is wanted), so its
//! floating-point definitions become dead and are removed.
//!
//! An array access `a[ToIndex(x)]` that proves its index valid
//! ([`Inst::valid_index`]) also narrows the range of `x` (when already known
//! to be an integer) to valid indices, and so does a comparison with an
//! element, such as `a[ToIndex(x)] < y`, where it holds: that of `undefined`
//! never does.
//!
//! A call whose arguments for the integer parameters of the callee's
//! integer version ([`crate::version_int_params`]) are known `i32` integers
//! calls that version.

use tsl_diagnostics::map::{HashMap, HashSet};

use crate::{
    par, BinOp, CmpOp, Const, ConvOp, FuncId, Function, Inst, IntVersion, MTy, Program, UnOp, Var,
};

/// Largest valid array index (lengths are `i32`).
const MAX_INDEX: f64 = (i32::MAX - 1) as f64;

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
pub fn integer_arithmetic(prog: &mut Program, versions: &HashMap<FuncId, IntVersion>) -> bool {
    par::any_mut(&mut prog.funcs, |f| function(f, versions))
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
    /// `(block, instruction)` of an array access whose index is
    /// `ToIndex(x)` -> the id of a pseudo-definition of `x` after it (the
    /// same value, now known to be a valid index).
    refine: HashMap<(usize, usize), usize>,
    /// Block -> the ids of such pseudo-definitions where the condition it
    /// ends with holds.
    refine_then: HashMap<usize, Vec<usize>>,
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
        let mut at = HashMap::default();
        let mut of_var: HashMap<Var, Vec<usize>> = HashMap::default();
        for (v, ty) in f.vars.iter().enumerate() {
            if *ty == MTy::F64 {
                of_var.entry(Var(v as u32)).or_default().push(var.len());
                var.push(Var(v as u32));
            }
        }
        let n_entry = var.len();
        let mut refine = HashMap::default();
        let mut refine_then: HashMap<usize, Vec<usize>> = HashMap::default();
        let mut valid_then: Vec<(usize, Vec<Var>)> = Vec::new();
        for (bi, b) in f.blocks.iter().enumerate() {
            // `ToIndex` results of this block -> their sources.
            let mut index_of: HashMap<Var, Var> = HashMap::default();
            // Elements read in this block, which may be `undefined`, and
            // comparisons that only hold when they are not -> those sources.
            let mut read_at: HashMap<Var, Vec<Var>> = HashMap::default();
            for (ii, inst) in b.insts.iter().enumerate() {
                let def = inst.def();
                if let Some(d) = def {
                    if f.vars[d.0 as usize] == MTy::F64 {
                        at.insert((bi, ii), var.len());
                        of_var.entry(d).or_default().push(var.len());
                        var.push(d);
                    }
                }
                let index = inst.valid_index().map(|(_, index)| index);
                if let Some(&x) = index.and_then(|t| index_of.get(&t)) {
                    if def != Some(x) {
                        refine.insert((bi, ii), var.len());
                        of_var.entry(x).or_default().push(var.len());
                        var.push(x);
                    }
                }
                let read = match *inst {
                    Inst::ArrayGet { index, .. } => index_of.get(&index).map(|&x| vec![x]),
                    Inst::Compare {
                        op,
                        ty: MTy::F64,
                        lhs,
                        rhs,
                        ..
                    } if !matches!(op, CmpOp::Eq | CmpOp::Ne) => {
                        let of = |v| read_at.get(&v).into_iter().flatten().copied();
                        Some(of(lhs).chain(of(rhs)).collect())
                    }
                    _ => None,
                };
                if let Some(d) = def {
                    index_of.remove(&d);
                    index_of.retain(|_, x| *x != d);
                    read_at.remove(&d);
                    read_at.values_mut().for_each(|xs| xs.retain(|x| *x != d));
                    if let Some(mut xs) = read {
                        xs.retain(|x| *x != d);
                        read_at.insert(d, xs);
                    }
                }
                if let Inst::ToIndex { dst, src } = *inst {
                    if f.vars[src.0 as usize] == MTy::F64 {
                        index_of.insert(dst, src);
                    }
                }
            }
            if let crate::Terminator::Branch { cond, .. } = b.term {
                valid_then.extend(read_at.remove(&cond).map(|xs| (bi, xs)));
            }
        }
        for (bi, xs) in valid_then {
            for x in xs {
                refine_then.entry(bi).or_default().push(var.len());
                of_var.entry(x).or_default().push(var.len());
                var.push(x);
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
                refine,
                refine_then,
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
                for d in self.defs_at(b, ii) {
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
                    let mut holds = s.clone();
                    for &d in self.refine_then.get(&b).into_iter().flatten() {
                        self.assign(&mut holds, d);
                    }
                    flow(then.0 as usize, &holds, &mut work);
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

    /// The definitions at instruction `ii` of block `b`, in order.
    fn defs_at(&self, b: usize, ii: usize) -> impl Iterator<Item = usize> + '_ {
        self.at
            .get(&(b, ii))
            .into_iter()
            .chain(self.refine.get(&(b, ii)))
            .copied()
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

fn function(f: &mut Function, versions: &HashMap<FuncId, IntVersion>) -> bool {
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
            // Joins `range` into that of definition `d`.
            let mut join = |ranges: &mut [Range], d: usize, range: Range| {
                let new = ranges[d].join(range);
                if new != ranges[d] {
                    changes[d] = changes[d].saturating_add(1);
                    ranges[d] = if changes[d] > 4 { Range::Top } else { new };
                    changed = true;
                }
            };
            // The value of `v` in `s`, now known to be a valid index.
            let valid = |s: &Set, v: Var, ranges: &[Range]| match defs.range(s, v, ranges) {
                Range::Int(a, b) if a.max(0.0) <= b.min(MAX_INDEX) => {
                    Range::Int(a.max(0.0), b.min(MAX_INDEX))
                }
                Range::Int(..) | Range::Bottom => Range::Bottom,
                Range::Top => Range::Top,
            };
            for (bi, b) in f.blocks.iter().enumerate() {
                let mut s = ins[bi].clone();
                for (ii, inst) in b.insts.iter().enumerate() {
                    for d in defs.defs_at(bi, ii) {
                        if ranges[d] != Range::Top {
                            let range = if defs.at.get(&(bi, ii)) == Some(&d) {
                                let r = |v: Var| defs.range(&s, v, &ranges);
                                transfer(inst, &r, &f.vars)
                            } else {
                                valid(&s, defs.var[d], &ranges)
                            };
                            join(&mut ranges, d, range);
                        }
                        defs.assign(&mut s, d);
                    }
                }
                for &d in defs.refine_then.get(&bi).into_iter().flatten() {
                    let range = valid(&s, defs.var[d], &ranges);
                    join(&mut ranges, d, range);
                }
            }
            if !changed {
                break;
            }
        }
    }

    // Rewrite, walking the blocks with the reaching definitions again.
    let range_of = |s: &Set, v: Var| defs.range(s, v, &ranges);
    let is_int = |s: &Set, v: Var| matches!(range_of(s, v), Range::Int(..));
    let mut shadow: HashMap<Var, Var> = HashMap::default();
    for (d, r) in ranges.iter().enumerate() {
        if matches!(r, Range::Int(..)) && !shadow.contains_key(&defs.var[d]) {
            let s = f.new_var(MTy::I64);
            shadow.insert(defs.var[d], s);
        }
    }
    if shadow.is_empty() {
        return false;
    }
    let in_i32 = |s: &Set, v: Var| {
        matches!(range_of(s, v),
            Range::Int(a, b) if a >= f64::from(i32::MIN) && b <= f64::from(i32::MAX))
    };
    // `inst` as an integer use reading shadows (after instructions it
    // needs, writing new `I32` variables from `alloc`), if it is one.
    let int_use =
        |s: &Set, inst: &Inst, alloc: &mut dyn FnMut() -> Var| -> Option<(Vec<Inst>, Inst)> {
            if let Inst::Call { dst, func, args } = inst {
                let v = versions.get(func)?;
                if !v.params.iter().all(|&k| in_i32(s, args[k])) {
                    return None;
                }
                let mut pre = Vec::new();
                let mut args = args.clone();
                for &k in &v.params {
                    let q = alloc();
                    pre.push(Inst::Convert {
                        dst: q,
                        op: ConvOp::I64ToI32,
                        src: shadow[&args[k]],
                    });
                    args[k] = q;
                }
                return Some((
                    pre,
                    Inst::Call {
                        dst: *dst,
                        func: v.func,
                        args,
                    },
                ));
            }
            let inst = match *inst {
                Inst::Convert {
                    dst,
                    op: ConvOp::F64ToI32,
                    src,
                } if is_int(s, src) => Some(Inst::Convert {
                    dst,
                    op: ConvOp::I64ToI32,
                    src: shadow[&src],
                }),
                Inst::Convert {
                    dst,
                    op: ConvOp::F64ToI64,
                    src,
                } if is_int(s, src) => Some(Inst::Copy {
                    dst,
                    src: shadow[&src],
                }),
                Inst::ToIndex { dst, src } if in_i32(s, src) => Some(Inst::Convert {
                    dst,
                    op: ConvOp::I64ToI32,
                    src: shadow[&src],
                }),
                Inst::Compare {
                    dst,
                    op,
                    ty: MTy::F64,
                    lhs,
                    rhs,
                } if is_int(s, lhs) && is_int(s, rhs) => Some(Inst::Compare {
                    dst,
                    op,
                    ty: MTy::I64,
                    lhs: shadow[&lhs],
                    rhs: shadow[&rhs],
                }),
                _ => None,
            };
            inst.map(|i| (Vec::new(), i))
        };

    // Variables of the integer computation (read by integer uses, or by
    // tracked definitions of such variables), and variables read somewhere
    // without a tracked value.
    let mut needed: HashSet<Var> = HashSet::default();
    let mut untracked_read: HashSet<Var> = HashSet::default();
    for (bi, b) in f.blocks.iter().enumerate() {
        let mut s = ins[bi].clone();
        for (ii, inst) in b.insts.iter().enumerate() {
            if int_use(&s, inst, &mut || Var(0)).is_some() {
                // (Of a call, only the integer arguments.)
                let int_args: Option<Vec<Var>> = match inst {
                    Inst::Call { func, args, .. } => {
                        Some(versions[func].params.iter().map(|&k| args[k]).collect())
                    }
                    _ => None,
                };
                inst.uses(|v| {
                    if shadow.contains_key(&v) && int_args.as_ref().is_none_or(|a| a.contains(&v)) {
                        needed.insert(v);
                    }
                });
            }
            inst.uses(|v| {
                if shadow.contains_key(&v) && !is_int(&s, v) {
                    untracked_read.insert(v);
                }
            });
            for d in defs.defs_at(bi, ii) {
                defs.assign(&mut s, d);
            }
        }
        b.term.uses(|v| {
            if shadow.contains_key(&v) && !is_int(&s, v) {
                untracked_read.insert(v);
            }
        });
    }
    loop {
        let before = needed.len();
        for (&(bi, ii), &d) in &defs.at {
            if matches!(ranges[d], Range::Int(..)) && needed.contains(&defs.var[d]) {
                f.blocks[bi].insts[ii].uses(|v| {
                    if shadow.contains_key(&v) {
                        needed.insert(v);
                    }
                });
            }
        }
        if needed.len() == before {
            break;
        }
    }
    // Read from the shadow everywhere.
    let all_int: HashSet<Var> = needed
        .iter()
        .filter(|v| !untracked_read.contains(v))
        .copied()
        .collect();

    let mut wanted = false;
    let mut blocks = std::mem::take(&mut f.blocks);
    let vars = &mut f.vars;
    // Replaces reads of all-integer variables with conversions of their
    // shadows, returned as `(variable, number)` pairs.
    let convert = |v: &mut Var, conv: &mut Vec<(Var, Var)>, vars: &mut Vec<MTy>| {
        if !all_int.contains(v) {
            return;
        }
        let xf = match conv.iter().find(|(x, _)| x == v) {
            Some(&(_, xf)) => xf,
            None => {
                let xf = Var(vars.len() as u32);
                vars.push(MTy::F64);
                conv.push((*v, xf));
                xf
            }
        };
        *v = xf;
    };
    let conversions = |conv: Vec<(Var, Var)>| {
        conv.into_iter().map(|(x, xf)| Inst::Convert {
            dst: xf,
            op: ConvOp::I64ToF64,
            src: shadow[&x],
        })
    };
    for (bi, b) in blocks.iter_mut().enumerate() {
        let mut s = ins[bi].clone();
        let old = std::mem::take(&mut b.insts);
        let old_locs = std::mem::take(&mut b.locs);
        let keep_locs = !old_locs.is_empty();
        let mut insts = Vec::with_capacity(old.len());
        let mut locs = Vec::with_capacity(old_locs.len());
        for (ii, inst) in old.into_iter().enumerate() {
            let loc = old_locs.get(ii).copied().unwrap_or(crate::SourceLoc::NONE);
            let own = defs.at.get(&(bi, ii)).copied();
            let twin = own
                .filter(|&d| matches!(ranges[d], Range::Int(..)))
                .map(|d| twin_of(&inst, shadow[&defs.var[d]], &shadow));
            let mut inst = match int_use(&s, &inst, &mut || {
                vars.push(MTy::I32);
                Var(vars.len() as u32 - 1)
            }) {
                Some((pre, i)) => {
                    wanted = true;
                    for p in pre {
                        insts.push(p);
                        if keep_locs {
                            locs.push(loc);
                        }
                    }
                    i
                }
                None => inst,
            };
            let mut conv = Vec::new();
            inst.uses_mut(|v| convert(v, &mut conv, vars));
            for c in conversions(conv) {
                insts.push(c);
                if keep_locs {
                    locs.push(loc);
                }
            }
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
            for d in defs.defs_at(bi, ii) {
                defs.assign(&mut s, d);
            }
        }
        let mut conv = Vec::new();
        b.term.uses_mut(|v| convert(v, &mut conv, vars));
        for c in conversions(conv) {
            insts.push(c);
            if keep_locs {
                locs.push(b.term_loc);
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
        let mut uses = crate::cfg::use_counts(f);
        for b in &f.blocks {
            if let Some((_, c)) = b.handler {
                uses[c.0 as usize] += 1;
            }
        }
        for &p in &f.params {
            uses[p.0 as usize] += 1;
        }
        let mut removed = false;
        for b in &mut f.blocks {
            removed |= b.retain(|_, inst| match inst.def() {
                Some(d) if is_pure(inst) => uses[d.0 as usize] > 0,
                _ => true,
            });
        }
        if !removed {
            break;
        }
    }
}
