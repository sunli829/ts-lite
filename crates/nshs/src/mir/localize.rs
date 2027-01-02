//! Dynamic value localization (unboxing multi-definition `any` / union locals).
//!
//! While `escape.rs` eliminates single-definition `BoxPrim` temporaries,
//! mutable local variables typed as `any` or a primitive union (e.g.
//! `let sum: any = 0; for (...) sum = sum + i;`) have multiple definitions and
//! carry boxed heap primitives across loop iterations.
//!
//! This pass finds local `MTy::Ref` variables whose definitions and uses are
//! closed under a single [`PrimKind`], changes their type to the unboxed
//! primitive [`MTy`], and lowers `BoxPrim`, `UnboxPrim`, `CheckedCast`,
//! `ValueEq`, `TypeTest`, `UnionToBool`, `RefToBool`, `UnionToStr`,
//! and `CheckNonNull` to direct unboxed primitive instructions.

use crate::mir::{
    live, CastTarget, CmpOp, Const, ConvOp, Function, Inst, MTy, PrimKind, Program, SourceLoc,
    StrId, TypeTest, Var,
};

/// Unboxes local `any` / union variables that provably hold a single
/// [`PrimKind`] across all definitions and never escape as heap references.
/// Returns whether any variable was localized.
pub fn localize_dynamic_values(prog: &mut Program) -> bool {
    let casts = &prog.casts;
    let strings = &mut prog.strings;
    let mut changed = false;
    for f in &mut prog.funcs {
        if localize_func(f, casts, strings) {
            changed = true;
        }
    }
    changed
}

fn intern_str(strings: &mut Vec<String>, s: &str) -> StrId {
    if let Some(i) = strings.iter().position(|existing| existing == s) {
        StrId(i as u32)
    } else {
        let id = StrId(strings.len() as u32);
        strings.push(s.to_owned());
        id
    }
}

fn prim_typeof(kind: PrimKind) -> &'static str {
    match kind {
        PrimKind::Bool => "boolean",
        PrimKind::F64 | PrimKind::F32 | PrimKind::I32 | PrimKind::I64 | PrimKind::U8 => "number",
    }
}

/// Checks if a `CheckedCast` from localized `src_kind` to `casts[target]`
/// producing `dst_mty` can be lowered without boxing.
fn cast_lowering(src_kind: PrimKind, target: &CastTarget, dst_mty: MTy) -> Option<Option<ConvOp>> {
    let CastTarget::Prim(dst_kind) = *target else {
        return None;
    };
    if dst_mty != dst_kind.mty() {
        return None;
    }
    if src_kind == dst_kind {
        return Some(None); // plain Copy
    }
    match (src_kind, dst_kind) {
        (PrimKind::I32 | PrimKind::U8, PrimKind::F64) => Some(Some(ConvOp::I32ToF64)),
        (PrimKind::F32, PrimKind::F64) => Some(Some(ConvOp::F32ToF64)),
        (PrimKind::I32 | PrimKind::U8, PrimKind::I64) => Some(Some(ConvOp::I32ToI64)),
        _ => None,
    }
}

fn localize_func(f: &mut Function, casts: &[CastTarget], strings: &mut Vec<String>) -> bool {
    let n = f.vars.len();
    if n == 0 {
        return false;
    }

    // Quick check: skip functions with no BoxPrim at all.
    let has_box_prim = f
        .blocks
        .iter()
        .any(|b| b.insts.iter().any(|i| matches!(i, Inst::BoxPrim { .. })));
    if !has_box_prim {
        return false;
    }

    let liv = live::liveness(f);

    let mut banned = vec![false; n];
    let mut kind: Vec<Option<PrimKind>> = vec![None; n];
    let mut has_def = vec![false; n];

    // Non-Ref variables, parameters, catch-handler variables, and variables
    // live-in at function entry (potentially uninitialized/null) are banned.
    for (i, &ty) in f.vars.iter().enumerate() {
        if ty != MTy::Ref {
            banned[i] = true;
        }
    }
    for &p in &f.params {
        banned[p.0 as usize] = true;
    }
    if !f.blocks.is_empty() {
        for v in liv.live_in.of(0).iter() {
            banned[v.0 as usize] = true;
        }
    }
    for block in &f.blocks {
        if let Some((_, catch_var)) = block.handler {
            banned[catch_var.0 as usize] = true;
        }
        // Any Ref variable used by a terminator (Return / Throw) escapes.
        block.term.uses(|v| {
            banned[v.0 as usize] = true;
        });
    }

    // Pass 1: inspect definitions and seed initial kinds; ban any variable
    // with an unsupported definition or use shape.
    seed_kinds(f, casts, &mut kind, &mut banned, &mut has_def);

    for i in 0..n {
        if !has_def[i] {
            banned[i] = true;
        }
    }

    // Pass 2: propagate kinds forward across `Copy` until fixpoint.
    propagate_copy_kinds(f, &mut kind, &mut banned);

    // Any variable that still has no inferred kind cannot be localized.
    for i in 0..n {
        if kind[i].is_none() {
            banned[i] = true;
        }
    }

    // Pass 3: fixpoint consistency pruning. Every surviving variable must have
    // all its definitions and all its uses compatible with the surviving set.
    prune_inconsistent(f, casts, &kind, &mut banned);

    let loc_kind = |v: Var| -> Option<PrimKind> {
        if banned[v.0 as usize] {
            None
        } else {
            kind[v.0 as usize]
        }
    };

    let mut any = false;
    for (i, slot) in f.vars.iter_mut().enumerate().take(n) {
        if let Some(k) = loc_kind(Var(i as u32)) {
            *slot = k.mty();
            any = true;
        }
    }
    if !any {
        return false;
    }

    // Pass 4: rewrite instructions touching localized variables.
    rewrite_localized(f, casts, strings, loc_kind);

    true
}

/// Records kind `k` for `v`; bans `v` on a conflicting kind. Returns whether
/// anything changed.
fn assign_kind(v: Var, k: PrimKind, kind: &mut [Option<PrimKind>], banned: &mut [bool]) -> bool {
    let idx = v.0 as usize;
    if banned[idx] {
        return false;
    }
    match kind[idx] {
        None => {
            kind[idx] = Some(k);
            true
        }
        Some(prev) if prev == k => false,
        Some(_) => {
            banned[idx] = true;
            true
        }
    }
}

/// Pass 1 of [`localize_func`]: inspects the definitions, seeding the kinds
/// of boxed primitives and banning variables with an unsupported definition or
/// use shape; records which variables are defined.
fn seed_kinds(
    f: &Function,
    casts: &[CastTarget],
    kind: &mut [Option<PrimKind>],
    banned: &mut [bool],
    has_def: &mut [bool],
) {
    for block in &f.blocks {
        for inst in &block.insts {
            if let Some(d) = inst.def() {
                has_def[d.0 as usize] = true;
            }
            match *inst {
                Inst::BoxPrim { dst, kind: pk, src } => {
                    if f.vars[src.0 as usize] == pk.mty() {
                        assign_kind(dst, pk, kind, banned);
                    } else {
                        banned[dst.0 as usize] = true;
                    }
                }
                Inst::Copy { .. } => {
                    // Propagated iteratively below.
                }
                Inst::UnboxPrim { dst, .. } => banned[dst.0 as usize] = true,
                Inst::CheckedCast { dst, src, target } => {
                    banned[dst.0 as usize] = true;
                    if !matches!(casts.get(target as usize), Some(CastTarget::Prim(_))) {
                        banned[src.0 as usize] = true;
                    }
                }
                Inst::ValueEq { dst, .. } => {
                    banned[dst.0 as usize] = true;
                }
                Inst::TypeTest { dst, .. } => {
                    banned[dst.0 as usize] = true;
                }
                Inst::TypeOf { dst, .. } => {
                    banned[dst.0 as usize] = true;
                }
                Inst::Convert { dst, op, src } => {
                    banned[dst.0 as usize] = true;
                    let ok = match op {
                        ConvOp::RefToBool | ConvOp::UnionToBool => {
                            f.vars[dst.0 as usize] == MTy::Bool
                        }
                        ConvOp::UnionToStr => f.vars[dst.0 as usize] == MTy::Str,
                        _ => false,
                    };
                    if !ok {
                        banned[src.0 as usize] = true;
                    }
                }
                Inst::CheckNonNull { .. } => {}
                _ => {
                    if let Some(d) = inst.def() {
                        banned[d.0 as usize] = true;
                    }
                    inst.uses(|v| {
                        banned[v.0 as usize] = true;
                    });
                }
            }
        }
    }
}

/// Pass 2 of [`localize_func`]: propagates kinds forward across `Copy` until a
/// fixpoint.
fn propagate_copy_kinds(f: &Function, kind: &mut [Option<PrimKind>], banned: &mut [bool]) {
    loop {
        let mut progress = false;
        for block in &f.blocks {
            for inst in &block.insts {
                if let Inst::Copy { dst, src } = *inst {
                    if banned[src.0 as usize] {
                        if !banned[dst.0 as usize] {
                            banned[dst.0 as usize] = true;
                            progress = true;
                        }
                    } else if let Some(k) = kind[src.0 as usize] {
                        if assign_kind(dst, k, kind, banned) {
                            progress = true;
                        }
                    }
                }
            }
        }
        if !progress {
            break;
        }
    }
}

/// Pass 3 of [`localize_func`]: bans, to a fixpoint, the variables with a
/// definition or use incompatible with the surviving set.
fn prune_inconsistent(
    f: &Function,
    casts: &[CastTarget],
    kind: &[Option<PrimKind>],
    banned: &mut [bool],
) {
    loop {
        let mut progress = false;
        for block in &f.blocks {
            for inst in &block.insts {
                match *inst {
                    Inst::Copy { dst, src } => {
                        let d_ok = !banned[dst.0 as usize];
                        let s_ok = !banned[src.0 as usize];
                        if d_ok && (!s_ok || kind[dst.0 as usize] != kind[src.0 as usize]) {
                            banned[dst.0 as usize] = true;
                            progress = true;
                        }
                        if s_ok && (!d_ok || kind[dst.0 as usize] != kind[src.0 as usize]) {
                            banned[src.0 as usize] = true;
                            progress = true;
                        }
                    }
                    Inst::UnboxPrim { dst, src } => {
                        if !banned[src.0 as usize] {
                            let Some(sk) = kind[src.0 as usize] else {
                                banned[src.0 as usize] = true;
                                progress = true;
                                continue;
                            };
                            if f.vars[dst.0 as usize] != sk.mty() {
                                banned[src.0 as usize] = true;
                                progress = true;
                            }
                        }
                    }
                    Inst::CheckedCast { dst, src, target } => {
                        if !banned[src.0 as usize] {
                            let ok = kind[src.0 as usize]
                                .zip(casts.get(target as usize))
                                .and_then(|(sk, t)| cast_lowering(sk, t, f.vars[dst.0 as usize]))
                                .is_some();
                            if !ok {
                                banned[src.0 as usize] = true;
                                progress = true;
                            }
                        }
                    }
                    Inst::ValueEq { lhs, rhs, .. } => {
                        let both_ok = !banned[lhs.0 as usize]
                            && !banned[rhs.0 as usize]
                            && kind[lhs.0 as usize].is_some()
                            && kind[lhs.0 as usize] == kind[rhs.0 as usize];
                        if !both_ok {
                            for v in [lhs, rhs] {
                                if !banned[v.0 as usize] {
                                    banned[v.0 as usize] = true;
                                    progress = true;
                                }
                            }
                        }
                    }
                    Inst::BoxPrim { .. }
                    | Inst::TypeTest { .. }
                    | Inst::TypeOf { .. }
                    | Inst::Convert { .. }
                    | Inst::CheckNonNull { .. } => {}
                    _ => {}
                }
            }
        }
        if !progress {
            break;
        }
    }
}

/// Pass 4 of [`localize_func`]: rewrites the instructions touching localized
/// variables (`loc_kind` gives the kind of a localized variable).
fn rewrite_localized(
    f: &mut Function,
    casts: &[CastTarget],
    strings: &mut Vec<String>,
    loc_kind: impl Fn(Var) -> Option<PrimKind>,
) {
    for block in &mut f.blocks {
        let old_locs = std::mem::take(&mut block.locs);
        let mut new_insts = Vec::with_capacity(block.insts.len());
        let mut new_locs = Vec::with_capacity(old_locs.len());
        for (ii, inst) in block.insts.drain(..).enumerate() {
            let loc = old_locs.get(ii).copied().unwrap_or(SourceLoc::NONE);
            match inst {
                Inst::BoxPrim { dst, src, .. } if loc_kind(dst).is_some() => {
                    new_insts.push(Inst::Copy { dst, src });
                }
                Inst::UnboxPrim { dst, src } if loc_kind(src).is_some() => {
                    new_insts.push(Inst::Copy { dst, src });
                }
                Inst::CheckedCast { dst, src, target } if loc_kind(src).is_some() => {
                    let sk = loc_kind(src).unwrap();
                    match cast_lowering(sk, &casts[target as usize], f.vars[dst.0 as usize])
                        .unwrap()
                    {
                        None => new_insts.push(Inst::Copy { dst, src }),
                        Some(op) => new_insts.push(Inst::Convert { dst, op, src }),
                    }
                }
                Inst::ValueEq {
                    dst,
                    lhs,
                    rhs,
                    equal,
                } if loc_kind(lhs).is_some() => {
                    let k = loc_kind(lhs).unwrap();
                    new_insts.push(Inst::Compare {
                        dst,
                        op: if equal { CmpOp::Eq } else { CmpOp::Ne },
                        ty: k.mty(),
                        lhs,
                        rhs,
                    });
                }
                // (A `number` or `boolean` may be `undefined` / `null` in
                // its representation: tested on the primitive.)
                Inst::TypeTest { dst, src, test }
                    if loc_kind(src).is_some_and(PrimKind::holds_missing) =>
                {
                    new_insts.push(Inst::TypeTest { dst, src, test });
                }
                Inst::TypeTest { dst, src, test } if loc_kind(src).is_some() => {
                    let k = loc_kind(src).unwrap();
                    new_insts.push(Inst::Const {
                        dst,
                        value: Const::Bool(test.on_prim(k)),
                    });
                }
                Inst::TypeOf { dst, src } if loc_kind(src).is_some_and(PrimKind::holds_missing) => {
                    new_insts.push(Inst::TypeOf { dst, src });
                }
                Inst::TypeOf { dst, src } if loc_kind(src).is_some() => {
                    let k = loc_kind(src).unwrap();
                    let sid = intern_str(strings, prim_typeof(k));
                    new_insts.push(Inst::Const {
                        dst,
                        value: Const::Str(sid),
                    });
                }
                Inst::Convert { dst, op, src } if loc_kind(src).is_some() => {
                    let k = loc_kind(src).unwrap();
                    match op {
                        ConvOp::RefToBool if k.holds_missing() => new_insts.push(Inst::TypeTest {
                            dst,
                            src,
                            test: TypeTest::Prim(k),
                        }),
                        ConvOp::RefToBool => new_insts.push(Inst::Const {
                            dst,
                            value: Const::Bool(true),
                        }),
                        ConvOp::UnionToBool => match k {
                            PrimKind::Bool => new_insts.push(Inst::Copy { dst, src }),
                            PrimKind::I32 | PrimKind::U8 => new_insts.push(Inst::Convert {
                                dst,
                                op: ConvOp::I32ToBool,
                                src,
                            }),
                            PrimKind::I64 => new_insts.push(Inst::Convert {
                                dst,
                                op: ConvOp::I64ToBool,
                                src,
                            }),
                            PrimKind::F32 => new_insts.push(Inst::Convert {
                                dst,
                                op: ConvOp::F32ToBool,
                                src,
                            }),
                            PrimKind::F64 => new_insts.push(Inst::Convert {
                                dst,
                                op: ConvOp::F64ToBool,
                                src,
                            }),
                        },
                        ConvOp::UnionToStr => {
                            let conv = match k {
                                PrimKind::Bool => ConvOp::BoolToStr,
                                PrimKind::I32 | PrimKind::U8 => ConvOp::I32ToStr,
                                PrimKind::I64 => ConvOp::I64ToStr,
                                PrimKind::F32 => ConvOp::F32ToStr,
                                PrimKind::F64 => ConvOp::F64ToStr,
                            };
                            new_insts.push(Inst::Convert { dst, op: conv, src });
                        }
                        _ => unreachable!("non-union convert banned above"),
                    }
                }
                Inst::CheckNonNull { src, .. } if loc_kind(src).is_some() => {
                    // Boxed primitives are guaranteed non-null; drop the check.
                }
                other => new_insts.push(other),
            }
            new_locs.resize(new_insts.len(), loc);
        }
        block.insts = new_insts;
        block.locs = new_locs;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mir::{BinOp, Block, BlockId, DynRet, DynSig, FuncId, Terminator};

    fn empty_prog(f: Function, casts: Vec<CastTarget>) -> Program {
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
            casts,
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
    fn unboxes_multi_def_any_loop_accumulator() {
        // let sum: any = 0.0;
        // for (i = 0; i < n; i++) sum = box(unbox(sum) + 1.0);
        // return sum as number;
        let f = Function {
            non_null: Vec::new(),
            predicate: false,
            name: "sum_any".into(),
            params: vec![Var(0)],
            ret: Some(MTy::F64),
            vars: vec![
                MTy::I32,  // v0: n
                MTy::F64,  // v1: 0.0
                MTy::Ref,  // v2: boxed 0.0
                MTy::Ref,  // v3: sum (multi-def!)
                MTy::I32,  // v4: i
                MTy::Bool, // v5: cond
                MTy::F64,  // v6: 1.0
                MTy::F64,  // v7: unboxed sum
                MTy::Ref,  // v8: boxed sum + 1.0
                MTy::I32,  // v9: 1
                MTy::F64,  // v10: unboxed result
                MTy::F64,  // v11: sum + 1.0
            ],
            blocks: vec![
                Block {
                    insts: vec![
                        Inst::Const {
                            dst: Var(1),
                            value: Const::F64(0.0),
                        },
                        Inst::BoxPrim {
                            dst: Var(2),
                            kind: PrimKind::F64,
                            src: Var(1),
                        },
                        Inst::Copy {
                            dst: Var(3),
                            src: Var(2),
                        },
                        Inst::Const {
                            dst: Var(4),
                            value: Const::I32(0),
                        },
                    ],
                    term: Terminator::Jump(BlockId(1)),
                    handler: None,
                    locs: vec![],
                    term_loc: SourceLoc::NONE,
                },
                Block {
                    insts: vec![Inst::Compare {
                        dst: Var(5),
                        op: CmpOp::Lt,
                        ty: MTy::I32,
                        lhs: Var(4),
                        rhs: Var(0),
                    }],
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
                        Inst::Const {
                            dst: Var(6),
                            value: Const::F64(1.0),
                        },
                        Inst::UnboxPrim {
                            dst: Var(7),
                            src: Var(3),
                        },
                        Inst::Binary {
                            dst: Var(11),
                            op: BinOp::Add,
                            ty: MTy::F64,
                            lhs: Var(7),
                            rhs: Var(6),
                        },
                        Inst::BoxPrim {
                            dst: Var(8),
                            kind: PrimKind::F64,
                            src: Var(11),
                        },
                        Inst::Copy {
                            dst: Var(3),
                            src: Var(8),
                        },
                        Inst::Const {
                            dst: Var(9),
                            value: Const::I32(1),
                        },
                        Inst::Binary {
                            dst: Var(4),
                            op: BinOp::Add,
                            ty: MTy::I32,
                            lhs: Var(4),
                            rhs: Var(9),
                        },
                    ],
                    term: Terminator::Jump(BlockId(1)),
                    handler: None,
                    locs: vec![],
                    term_loc: SourceLoc::NONE,
                },
                Block {
                    insts: vec![Inst::CheckedCast {
                        dst: Var(10),
                        src: Var(3),
                        target: 0,
                    }],
                    term: Terminator::Return(Some(Var(10))),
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
        let mut prog = empty_prog(f, vec![CastTarget::Prim(PrimKind::F64)]);
        assert!(localize_dynamic_values(&mut prog));
        let f = &prog.funcs[0];
        assert_eq!(f.vars[3], MTy::F64);
        assert_eq!(f.vars[8], MTy::F64);
        let has_dyn = f.blocks.iter().flat_map(|b| &b.insts).any(|i| {
            matches!(
                i,
                Inst::BoxPrim { .. } | Inst::UnboxPrim { .. } | Inst::CheckedCast { .. }
            )
        });
        assert!(
            !has_dyn,
            "all boxing / unboxing / CheckedCast should be eliminated"
        );
    }

    #[test]
    fn preserves_mixed_kind_union() {
        // v1 receives both BoxPrim(F64) and BoxPrim(Bool) -> must NOT localize.
        let f = Function {
            non_null: Vec::new(),
            predicate: false,
            name: "mixed".into(),
            params: vec![Var(0)],
            ret: Some(MTy::Bool),
            vars: vec![MTy::Bool, MTy::F64, MTy::Ref, MTy::Bool],
            blocks: vec![
                Block {
                    insts: vec![Inst::Const {
                        dst: Var(1),
                        value: Const::F64(1.0),
                    }],
                    term: Terminator::Branch {
                        cond: Var(0),
                        then: BlockId(1),
                        else_: BlockId(2),
                    },
                    handler: None,
                    locs: vec![],
                    term_loc: SourceLoc::NONE,
                },
                Block {
                    insts: vec![Inst::BoxPrim {
                        dst: Var(2),
                        kind: PrimKind::F64,
                        src: Var(1),
                    }],
                    term: Terminator::Jump(BlockId(3)),
                    handler: None,
                    locs: vec![],
                    term_loc: SourceLoc::NONE,
                },
                Block {
                    insts: vec![Inst::BoxPrim {
                        dst: Var(2),
                        kind: PrimKind::Bool,
                        src: Var(0),
                    }],
                    term: Terminator::Jump(BlockId(3)),
                    handler: None,
                    locs: vec![],
                    term_loc: SourceLoc::NONE,
                },
                Block {
                    insts: vec![Inst::Convert {
                        dst: Var(3),
                        op: ConvOp::UnionToBool,
                        src: Var(2),
                    }],
                    term: Terminator::Return(Some(Var(3))),
                    handler: None,
                    locs: vec![],
                    term_loc: SourceLoc::NONE,
                },
            ],
            captures: None,
            dyn_sig: DynSig {
                params: vec![],
                ret: DynRet::Prim(PrimKind::Bool),
                rest: false,
                entry: None,
                types: Vec::new(),
                closure: Default::default(),
            },
            source: SourceLoc::NONE,
        };
        let mut prog = empty_prog(f, vec![]);
        assert!(!localize_dynamic_values(&mut prog));
        assert_eq!(prog.funcs[0].vars[2], MTy::Ref);
    }
}
