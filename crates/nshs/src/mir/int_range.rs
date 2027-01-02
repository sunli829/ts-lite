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

mod loops;
mod version;

use loops::{
    const_step, count_idx_uses, latch_update, loop_live_exits, resolve_init, resolve_limit,
    CountedLoop, Facts, InitKind, LimitKind, Reading, Update,
};
pub use version::version_int_loops;

use crate::{
    diagnostics::map::HashSet,
    mir::{
        par, BinOp, CmpOp, Const, ConvOp, Function, Inst, MTy, Program, SourceLoc, Terminator, Var,
    },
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

fn narrow_one_loop(f: &mut Function) -> bool {
    let Some(facts) = Facts::of(f) else {
        return false;
    };
    let loops = (0..f.blocks.len()).filter_map(|head| CountedLoop::at(f, &facts, head));
    let found = loops
        .flat_map(|l| l.readings.map(|r| narrowing(f, &facts, &l, r)))
        .flatten()
        .next();
    let Some(n) = found else { return false };
    narrow(f, n);
    true
}

/// How a loop is narrowed.
struct Narrowing {
    l: CountedLoop,
    r: Reading,
    update: Update,
    step: i32,
    init: InitKind,
    limit: LimitKind,
    /// The exits where the counter is live.
    live_exits: HashSet<usize>,
}

/// How loop `l` is narrowed when its test is read as `r`; `None` when it
/// cannot be, or would not gain.
fn narrowing(f: &Function, facts: &Facts, l: &CountedLoop, r: Reading) -> Option<Narrowing> {
    if !l.counts(f, facts, r) {
        return None;
    }
    let idx = r.counter;
    let update = latch_update(f, facts, l.latch, idx)?;
    let step = const_step(f, facts, l.latch, update.bin_idx, idx)?;
    if (step > 0) != r.ascending {
        return None;
    }
    let init = resolve_init(f, l.pre, idx, facts)?;
    let limit = resolve_limit(f, facts, l, r.limit, step, r.inclusive)?;
    // Where the counter is live at an exit, all ways there must come from
    // the loop, so that it can be materialized once at the top.
    let live_exits = loop_live_exits(f, &facts.preds, &facts.live, &l.blocks, idx)?;
    // Gains when at least one `ToIndex` / `F64ToI32` goes away, or the loop
    // needs the counter as `f64` nowhere.
    let (int_uses, f64_uses) = count_idx_uses(
        f,
        &l.blocks,
        idx,
        (l.head, l.cmp_idx),
        (l.latch, update.bin_idx),
    );
    if int_uses == 0 && f64_uses > 0 {
        return None;
    }
    Some(Narrowing {
        l: l.clone(),
        r,
        update,
        step,
        init,
        limit,
        live_exits,
    })
}

fn narrow(f: &mut Function, n: Narrowing) {
    let Narrowing { l, r, update, .. } = n;
    let i_i32 = f.new_var(MTy::I32);
    init_narrowed(f, l.pre, i_i32, n.init);
    rewrite_header_cmp(f, &l, r.cmp_op(), i_i32, n.limit);
    rewrite_latch(f, l.latch, update, n.step, i_i32);
    rewrite_idx_uses(f, &l.blocks, r.counter, i_i32);
    materialize_at_exits(f, n.live_exits, r.counter, i_i32);
}

/// Step 1 of the narrowing: initializes `i_i32` at the end of `pre`.
fn init_narrowed(f: &mut Function, pre: usize, i_i32: Var, init_kind: InitKind) {
    let init = match init_kind {
        InitKind::Const(c) => Inst::Const {
            dst: i_i32,
            value: Const::I32(c),
        },
        InitKind::I32Var(v) => Inst::Copy { dst: i_i32, src: v },
    };
    let pre = &mut f.blocks[pre];
    pre.push(init, pre.term_loc);
}

/// Step 2 of the narrowing: rewrites the header compare to compare `i_i32` with
/// the `I32` limit.
fn rewrite_header_cmp(f: &mut Function, l: &CountedLoop, op: CmpOp, i_i32: Var, limit: LimitKind) {
    let rhs = match limit {
        LimitKind::I32Var(v) => v,
        LimitKind::Const(_) => f.new_var(MTy::I32),
    };
    let head = &mut f.blocks[l.head];
    head.insts[l.cmp_idx] = Inst::Compare {
        dst: l.cond,
        op,
        ty: MTy::I32,
        lhs: i_i32,
        rhs,
    };
    if let LimitKind::Const(c) = limit {
        let limit = Inst::Const {
            dst: rhs,
            value: Const::I32(c),
        };
        head.insert(l.cmp_idx, limit, head.loc_at(l.cmp_idx));
    }
}

/// Step 3 of the narrowing: rewrites the latch increment to an `I32` add of
/// the step to `i_i32`, dropping the dead copy into the old `f64` variable.
fn rewrite_latch(f: &mut Function, latch: usize, update: Update, step: i32, i_i32: Var) {
    let step_v = f.new_var(MTy::I32);
    let old_latch_locs = std::mem::take(&mut f.blocks[latch].locs);
    let mut new_latch = Vec::with_capacity(f.blocks[latch].insts.len() + 1);
    let mut new_latch_locs = Vec::with_capacity(old_latch_locs.len() + 1);
    for (ii, inst) in f.blocks[latch].insts.drain(..).enumerate() {
        let loc = old_latch_locs.get(ii).copied().unwrap_or(SourceLoc::NONE);
        if ii == update.bin_idx {
            new_latch.push(Inst::Const {
                dst: step_v,
                value: Const::I32(step),
            });
            new_latch.push(Inst::Binary {
                dst: i_i32,
                op: BinOp::Add,
                ty: MTy::I32,
                lhs: i_i32,
                rhs: step_v,
            });
        } else if update.copy_idx == Some(ii) {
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
fn rewrite_idx_uses(f: &mut Function, loop_blocks: &HashSet<usize>, idx: Var, i_i32: Var) {
    let mut sorted_loop: Vec<usize> = loop_blocks.iter().copied().collect();
    sorted_loop.sort_unstable();
    for bi in sorted_loop {
        let old_locs = std::mem::take(&mut f.blocks[bi].locs);
        let mut new_insts = Vec::with_capacity(f.blocks[bi].insts.len());
        let mut new_locs = Vec::with_capacity(old_locs.len());
        for (ii, inst) in std::mem::take(&mut f.blocks[bi].insts)
            .into_iter()
            .enumerate()
        {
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
                        let tmp = f.new_var(MTy::F64);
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
            let tmp = f.new_var(MTy::F64);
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
        let widen = Inst::Convert {
            dst: idx,
            op: ConvOp::I32ToF64,
            src: i_i32,
        };
        f.blocks[s].insert(0, widen, first_loc);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mir::{Block, BlockId, DynRet, DynSig, ElemKind, FuncId, PrimKind};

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
            constants: Vec::new(),
            global_keys: vec![],
            strings: vec![],
            init: FuncId(0),
            hosts: vec![],
            casts: vec![],
            types: vec![],
            n_ics: 0,
            key_lists: vec![],
            own_lists: Vec::new(),
            source_files: vec![],
            positions: vec![],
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
            predicate: false,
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
                entry: None,
                types: Vec::new(),
                closure: Default::default(),
            },
            source: SourceLoc::NONE,
        };
        let mut prog = make_prog(f);
        assert!(narrow_int_loops(&mut prog));
        crate::mir::fold_constants(&mut prog);
        crate::mir::eliminate_bounds_checks(&mut prog);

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
            predicate: false,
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
                entry: None,
                types: Vec::new(),
                closure: Default::default(),
            },
            source: SourceLoc::NONE,
        };
        let mut prog = make_prog(f);
        assert!(!narrow_int_loops(&mut prog));
    }
}
