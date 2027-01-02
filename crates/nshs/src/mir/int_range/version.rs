//! Loops whose counter is an `i32` only if values known at run time allow
//! it: a copy of the loop, entered when they do.

use super::{
    loops::{
        const_step, latch_update, resolve_init, resolve_limit, step_var, CountedLoop, Facts,
        InitKind, LimitKind, Reading, Update,
    },
    rewrite_header_cmp, rewrite_idx_uses, rewrite_latch,
};
use crate::{
    diagnostics::map::{HashMap, HashSet},
    mir::{
        cfg, live, par, BinOp, Block, BlockId, CmpOp, Const, ConvOp, Function, Inst, MTy, MathOp,
        Program, Terminator, Var,
    },
};

/// Narrows `F64` loop induction variables that [`super::narrow_int_loops`]
/// cannot prove `i32`-safe at compile time, by versioning the loop: guards in
/// the preheader check at run time that the initial value and step are `i32`
/// integers and that the (loop-invariant) limit keeps every value in range;
/// if so the loop runs with an `I32` counter, otherwise an unchanged copy of
/// the loop runs. Handles `for (let i = 0; i < n; i++)` with a parameter `n`,
/// `for (let j = i * 2; j <= n; j += i)` and similar (design doc 1.3).
///
/// Loops in `last` (blocks by function), which seldom run, come after the
/// others. Returns whether anything changed and, by function, the blocks of
/// the fallback copies.
pub fn version_int_loops(
    prog: &mut Program,
    last: &[HashSet<usize>],
) -> (bool, Vec<HashSet<usize>>) {
    let none = HashSet::default();
    let versioned = par::map_mut(&mut prog.funcs, |i, f| {
        let last = last.get(i).unwrap_or(&none);
        let mut changed = false;
        // Blocks of fallback copies: their loops are not versioned again.
        let mut cold = HashSet::default();
        let size: usize = f.blocks.iter().map(|b| b.insts.len()).sum();
        if size <= MAX_VERSIONED_FUNC_INSTS {
            for _ in 0..8 {
                if !version_one_loop(f, last, &mut cold) {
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
    /// Guard blocks so far: the instructions and the condition of each.
    /// Without a condition, the instructions go to the next guard.
    steps: Vec<(Vec<Inst>, Option<Var>)>,
}

/// Versions a loop of `f` whose copy is not among the fallbacks, `cold`; one
/// of `last` if there is no other.
fn version_one_loop(f: &mut Function, last: &HashSet<usize>, cold: &mut HashSet<usize>) -> bool {
    let Some(facts) = Facts::of(f) else {
        return false;
    };
    // Inner loops first: an outer counter is then still an invariant `F64`
    // variable inside the inner loop (usable as its step or limit).
    let order = |now: bool| {
        (0..f.blocks.len())
            .rev()
            .filter(move |h| last.contains(h) != now)
    };
    let heads = order(true)
        .chain(order(false))
        .filter(|head| !cold.contains(head));
    let small = |l: &CountedLoop| {
        let insts: usize = l.blocks.iter().map(|&b| f.blocks[b].insts.len()).sum();
        insts <= MAX_VERSIONED_LOOP_INSTS
    };
    let found = heads
        .filter_map(|head| CountedLoop::at(f, &facts, head).filter(small))
        .flat_map(|l| l.readings.map(|r| versioning(f, &facts, &l, r)))
        .flatten()
        .next();
    let Some(v) = found else { return false };
    apply_versioning(f, cold, v, &facts.live);
    true
}

/// How a loop is versioned.
struct Versioning {
    l: CountedLoop,
    r: Reading,
    update: Update,
    step: VStep,
    /// The initial value and the limit, when they are known to be exact
    /// (otherwise checked by guards).
    init: Option<InitKind>,
    exact_limit: Option<LimitKind>,
}

/// How loop `l` is versioned when its test is read as `r`, if it can be.
/// (Also without index uses: the counter's `f64` uses are then integers in
/// `i32` range, see `int_arith`.)
fn versioning(f: &Function, facts: &Facts, l: &CountedLoop, r: Reading) -> Option<Versioning> {
    if !l.counts(f, facts, r) {
        return None;
    }
    let idx = r.counter;
    let update = latch_update(f, facts, l.latch, idx)?;
    let (step, exact_limit) = match const_step(f, facts, l.latch, update.bin_idx, idx) {
        Some(k) if (k > 0) != r.ascending => return None,
        Some(k) => {
            let limit = resolve_limit(f, facts, l, r.limit, k, r.inclusive);
            (VStep::Const(k), limit)
        }
        None => {
            let (s, neg) = step_var(f, l.latch, update.bin_idx, idx)?;
            if s == idx || f.vars[s.0 as usize] != MTy::F64 || l.assigns(f, s) {
                return None;
            }
            (VStep::Var(s, neg), None)
        }
    };
    if exact_limit.is_none() && l.assigns(f, r.limit) {
        return None;
    }
    Some(Versioning {
        l: l.clone(),
        r,
        update,
        step,
        init: resolve_init(f, l.pre, idx, facts),
        exact_limit,
    })
}

fn apply_versioning(
    f: &mut Function,
    cold: &mut HashSet<usize>,
    v: Versioning,
    liv: &live::Liveness,
) {
    let l = &v.l;
    let head_loc = f.blocks[l.head].term_loc;
    let pre_handler = f.blocks[l.pre].handler;
    let i_i32 = f.new_var(MTy::I32);

    // Exit edges where `idx` is live (before any block is added).
    let mut sorted_loop: Vec<usize> = l.blocks.iter().copied().collect();
    sorted_loop.sort_unstable();
    let mut live_edges = Vec::new();
    for &bi in &sorted_loop {
        let succs: Vec<usize> = match f.blocks[bi].term {
            Terminator::Jump(t) => vec![t.0 as usize],
            Terminator::Branch { then, else_, .. } => vec![then.0 as usize, else_.0 as usize],
            _ => vec![],
        };
        for s in succs {
            if !l.blocks.contains(&s) && liv.live_in.of(s).contains(v.r.counter) {
                live_edges.push((bi, s));
            }
        }
    }

    let mut g = Guards {
        f,
        steps: Vec::new(),
    };
    // Initial value.
    let init_insts = match v.init {
        Some(InitKind::Const(c)) => vec![Inst::Const {
            dst: i_i32,
            value: Const::I32(c),
        }],
        Some(InitKind::I32Var(v)) => vec![Inst::Copy { dst: i_i32, src: v }],
        None => {
            let n = g.f.blocks[l.pre].insts.len();
            let maybe_neg_zero = !not_neg_zero(g.f, l.pre, n, v.r.counter, 4);
            let t = g.exact_i32(v.r.counter, maybe_neg_zero);
            vec![Inst::Copy { dst: i_i32, src: t }]
        }
    };
    // Step: a variable step must be an `i32` integer of the loop's direction.
    let mut step_i32 = None;
    let max_step_f64 = match v.step {
        VStep::Const(k) => {
            let mut insts = Vec::new();
            let v = g.f64_const(&mut insts, f64::from(k.unsigned_abs()));
            g.steps.push((insts, None));
            v
        }
        VStep::Var(s, neg) => {
            let t = g.exact_i32(s, false);
            // Effective step `+t` (or `-t`): positive when ascending.
            let positive = v.r.ascending != neg;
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
                g.steps.push((insts, None));
                a
            }
        }
    };
    // Limit: every value stays in `i32` (the last value is at most one step
    // past the limit).
    let mut guarded_limit = None;
    if v.exact_limit.is_none() {
        let mut insts = Vec::new();
        let bound = g.var(MTy::F64);
        let ok = g.var(MTy::Bool);
        if v.r.ascending {
            // limit + |step| <= i32::MAX
            insts.push(Inst::Binary {
                dst: bound,
                op: BinOp::Add,
                ty: MTy::F64,
                lhs: v.r.limit,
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
                lhs: v.r.limit,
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
        g.steps.push((insts, Some(ok)));
        // The other side of `i32` range, so that the rounded limit converts
        // exactly; then an `I32` limit: for an integer `i`, `i < n` is
        // `i < ceil(n)`, `i <= n` is `i <= floor(n)`, `i > n` is
        // `i > floor(n)` and `i >= n` is `i >= ceil(n)`.
        let mut insts = Vec::new();
        let ok = g.var(MTy::Bool);
        let (k, op) = if v.r.ascending {
            (f64::from(i32::MIN), CmpOp::Ge)
        } else {
            (f64::from(i32::MAX), CmpOp::Le)
        };
        let k = g.f64_const(&mut insts, k);
        insts.push(Inst::Compare {
            dst: ok,
            op,
            ty: MTy::F64,
            lhs: v.r.limit,
            rhs: k,
        });
        g.steps.push((insts, Some(ok)));
        let mut insts = Vec::new();
        let rounded = g.var(MTy::F64);
        let lim = g.var(MTy::I32);
        let round = if v.r.ascending != v.r.inclusive {
            MathOp::Ceil
        } else {
            MathOp::Floor
        };
        insts.push(Inst::Math {
            dst: rounded,
            op: round,
            a: v.r.limit,
            b: v.r.limit,
        });
        insts.push(Inst::Convert {
            dst: lim,
            op: ConvOp::F64ToI32,
            src: rounded,
        });
        g.steps.push((insts, None));
        guarded_limit = Some(lim);
    }
    let steps = std::mem::take(&mut g.steps);
    let f = g.f;

    // Fallback: an unchanged copy of the loop.
    let has_guard = steps.iter().any(|(_, c)| c.is_some());
    let mut map: HashMap<usize, usize> = HashMap::default();
    if has_guard {
        let base = f.blocks.len();
        for (k, &bi) in sorted_loop.iter().enumerate() {
            map.insert(bi, base + k);
        }
        for &bi in &sorted_loop {
            let mut b = f.blocks[bi].clone();
            b.map_targets(|b| map.get(&b).copied().unwrap_or(b));
            f.blocks.push(b);
            cold.insert(map[&bi]);
        }
    }

    // Guard chain: pre -> g1 -> ... -> head, each failing to the copy.
    let mut pending: Vec<Inst> = Vec::new();
    let mut cur = l.pre;
    for (insts, ok) in steps {
        pending.extend(insts);
        let Some(ok) = ok else { continue };
        push_insts(f, cur, std::mem::take(&mut pending));
        let next = f.blocks.len();
        f.blocks.push(Block {
            handler: pre_handler,
            ..Block::empty(Terminator::Jump(BlockId(l.head as u32)), head_loc)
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
    if let Some(k) = v.exact_limit.or(guarded_limit.map(LimitKind::I32Var)) {
        rewrite_header_cmp(f, l, v.r.cmp_op(), i_i32, k);
    }
    // Latch.
    match (v.step, step_i32) {
        (VStep::Const(k), _) => rewrite_latch(f, l.latch, v.update, k, i_i32),
        (VStep::Var(_, neg), Some(t)) => {
            let insts = &mut f.blocks[l.latch].insts;
            insts[v.update.bin_idx] = Inst::Binary {
                dst: i_i32,
                op: if neg { BinOp::Sub } else { BinOp::Add },
                ty: MTy::I32,
                lhs: i_i32,
                rhs: t,
            };
            if let Some(c) = v.update.copy_idx {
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
    rewrite_idx_uses(f, &l.blocks, v.r.counter, i_i32);
    // Exits where `idx` is live: materialize it on the edge.
    for (bi, s) in live_edges {
        let land = f.blocks.len();
        f.blocks.push(Block {
            insts: vec![Inst::Convert {
                dst: v.r.counter,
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

/// Appends `insts` to block `b`.
fn push_insts(f: &mut Function, b: usize, insts: Vec<Inst>) {
    let block = &mut f.blocks[b];
    for inst in insts {
        block.push(inst, block.term_loc);
    }
}

impl Guards<'_> {
    fn var(&mut self, ty: MTy) -> Var {
        self.f.new_var(ty)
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
        self.steps.push((insts, Some(ok)));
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
            self.steps.push((insts, Some(ok)));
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
        self.steps.push((insts, Some(ok)));
    }
}
