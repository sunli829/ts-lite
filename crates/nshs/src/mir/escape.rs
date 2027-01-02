//! Intra-procedural escape analysis and scalar replacement of aggregates (SRA).
//!
//! Eliminates heap allocations that never escape the current function:
//! - [`Inst::NewObject`] (class instances, object literals, tuples, iterator
//!   results) → one scalar [`Var`] per read field.
//! - [`Inst::ArrayNew`] (fixed-length arrays such as tuples, read and written
//!   only at constant indices in bounds) → one scalar [`Var`] per element read.
//! - [`Inst::NewClosure`] (after closure specialization / inlining leaves only
//!   [`Inst::CaptureGet`] uses) → one scalar [`Var`] per read capture.
//! - [`Inst::BoxNew`] (mutable capture cells whose closures were inlined and
//!   scalar-replaced) → one scalar [`Var`] for the cell value.
//! - [`Inst::BoxPrim`] (short-lived union-boxed primitives) → scalar value +
//!   folded `TypeTest` / `UnionToBool`.
//!
//! Iterated to a fixpoint so eliminating an outer aggregate (e.g. a closure or
//! wrapper object) exposes inner allocations (e.g. a captured `BoxNew` or
//! nested `NewObject`) in the next round.

use crate::{
    diagnostics::map::{HashMap, HashSet},
    mir::{
        devirt::elem_matches_mty,
        live::{self, VarSet},
        par, ClassLayout, Const, ConvOp, ElemKind, Function, Inst, MTy, PrimKind, Program,
        SourceLoc, TypeTest, Var,
    },
};

/// Maximum fixpoint rounds per function (each round can peel one layer of
/// nested aggregates, e.g. `NewClosure` → `BoxNew`, or outer → inner object).
const MAX_ROUNDS: usize = 6;

/// Scalar-replaces non-escaping allocations across all functions in `prog`.
/// Returns whether any allocation was eliminated.
pub fn scalar_replace_aggregates(prog: &mut Program) -> bool {
    let classes = &prog.classes;
    par::any_mut(&mut prog.funcs, |f| scalar_replace_function(f, classes))
}

/// [`scalar_replace_aggregates`] for one function.
pub(crate) fn scalar_replace_function(f: &mut Function, classes: &[ClassLayout]) -> bool {
    let mut changed = false;
    for _ in 0..MAX_ROUNDS {
        if !sra_round(f, classes) {
            break;
        }
        changed = true;
    }
    changed
}

#[derive(Clone)]
enum AllocKind {
    Object {
        class: u32,
    },
    Closure {
        captures: Vec<Var>,
    },
    /// An array (`items` its elements) used only at constant indices.
    Array {
        items: Vec<Var>,
        elem: ElemKind,
    },
    Box {
        is_ref: bool,
    },
    BoxPrim {
        kind: PrimKind,
        src: Var,
    },
}

struct Candidate {
    block: usize,
    inst_idx: usize,
    kind: AllocKind,
    aliases: Vec<Var>,
    escaped: bool,
    /// For `Object`: offsets read by `FieldGet` -> `(ElemKind, MTy)`.
    read_fields: HashMap<u32, (ElemKind, MTy)>,
    /// For `Object`: offsets of `number` / `boolean` fields read (must be
    /// definitely initialized: their initial value, `undefined`, has no
    /// constant of their machine type; see [`zero_const`]).
    read_prim_offsets: HashSet<u32>,
    /// For `Object`: offsets definitely written in `block` after `inst_idx`
    /// before any read (need no zero-init `Const`, preserving single-def!).
    def_init_offsets: HashSet<u32>,
    /// For `Box`: whether `BoxSet` occurs in `block` after `inst_idx` before
    /// any `BoxGet`.
    box_def_init: bool,
    /// For `Closure`: capture indices read by `CaptureGet`; for `Array`:
    /// element indices read by `ArrayGet`.
    read_captures: HashSet<u32>,
    /// For `Box`: whether `BoxGet` reads the cell, and its unified `MTy`.
    box_read: bool,
    box_ty: Option<MTy>,
    /// For `BoxPrim`: whether `UnboxPrim` or `UnionToBool` reads the value.
    prim_read: bool,
}

enum Replacement {
    Object {
        /// `offset -> (scalar_var, elem)`
        fields: HashMap<u32, (Var, ElemKind)>,
        /// Stable sorted list for deterministic initialization order.
        init_order: Vec<(Var, MTy)>,
        class: u32,
    },
    Closure {
        /// `capture_index -> scalar_var`
        caps: HashMap<u32, Var>,
        /// `(scalar_var, original_capture_src)` in ascending index order.
        init_order: Vec<(Var, Var)>,
    },
    Array {
        /// `element_index -> scalar_var` (of the elements read).
        elems: HashMap<u32, Var>,
        init_order: Vec<(Var, Var)>,
        len: i32,
        elem: ElemKind,
    },
    Box {
        var: Option<(Var, MTy, bool)>,
    },
    BoxPrim {
        kind: PrimKind,
        var: Option<(Var, Var)>,
    },
}

fn sra_round(f: &mut Function, classes: &[ClassLayout]) -> bool {
    let n_vars = f.vars.len();
    let defs = crate::mir::cfg::def_counts(f);

    // 1. Collect single-definition allocation candidates.
    let mut cands: Vec<Candidate> = Vec::new();
    let mut owner: Vec<Option<usize>> = vec![None; n_vars];
    let mut alloc_at: HashMap<(usize, usize), usize> = HashMap::default();
    let mut copies: Vec<(Var, Var)> = Vec::new();

    collect_candidates(f, &defs, &mut cands, &mut owner, &mut alloc_at, &mut copies);
    // Constant `i32` variables (array indices).
    let mut consts: HashMap<u32, i32> = HashMap::default();
    for block in &f.blocks {
        for inst in &block.insts {
            if let Inst::Const {
                dst,
                value: Const::I32(k),
            } = inst
            {
                if defs[dst.0 as usize] == 1 {
                    consts.insert(dst.0, *k);
                }
            }
        }
    }

    if cands.is_empty() {
        return false;
    }

    // 2. Propagate single-def `Copy` aliases; any multi-def copy target escapes
    //    the source allocation.
    propagate_aliases(&defs, &copies, &mut owner, &mut cands);

    // 3. Reject any allocation that has an alias live immediately BEFORE the
    //    allocation executes (prevents conflating two dynamic instances from
    //    different loop iterations, or catch-handler references).
    reject_live_before_alloc(f, &alloc_at, &mut cands);

    // 4. Inspect every use of every variable across the function.
    classify_uses(f, classes, &owner, &consts, &mut cands);

    // 5. Definite-initialization analysis in `b_alloc` after `i_alloc`:
    //    - Tracks which fields/boxes are written before any read (allowing us
    //      to omit redundant zero-init `Const`s and preserve single-def chains
    //      for nested allocations in subsequent rounds).
    //    - Rejects `NewObject` if any `number` / `boolean` field can be read
    //      before being written (it would be `undefined`).
    definite_init(f, &owner, &mut cands);

    if cands.iter().all(|c| c.escaped) {
        return false;
    }

    // 6. Allocate scalar variables for each surviving candidate.
    let repls = allocate_replacements(f, &cands);

    // 7. Rewrite every block in a single pass.
    rewrite(f, classes, &owner, &consts, &alloc_at, &repls);

    true
}

/// Step 1 of [`sra_round`]: collects the single-definition allocations of `f`
/// as candidates (with their owner variable and position), and the `Copy`
/// instructions.
fn collect_candidates(
    f: &Function,
    defs: &[u32],
    cands: &mut Vec<Candidate>,
    owner: &mut [Option<usize>],
    alloc_at: &mut HashMap<(usize, usize), usize>,
    copies: &mut Vec<(Var, Var)>,
) {
    for (bi, block) in f.blocks.iter().enumerate() {
        for (ii, inst) in block.insts.iter().enumerate() {
            let kind = match inst {
                Inst::NewObject { dst, class, .. } if defs[dst.0 as usize] == 1 => {
                    Some((*dst, AllocKind::Object { class: *class }))
                }
                Inst::NewClosure { dst, captures, .. } if defs[dst.0 as usize] == 1 => Some((
                    *dst,
                    AllocKind::Closure {
                        captures: captures.clone(),
                    },
                )),
                Inst::ArrayNew {
                    dst, items, elem, ..
                } if defs[dst.0 as usize] == 1 => Some((
                    *dst,
                    AllocKind::Array {
                        items: items.clone(),
                        elem: *elem,
                    },
                )),
                Inst::BoxNew { dst, is_ref } if defs[dst.0 as usize] == 1 => {
                    Some((*dst, AllocKind::Box { is_ref: *is_ref }))
                }
                Inst::BoxPrim { dst, kind, src } if defs[dst.0 as usize] == 1 => Some((
                    *dst,
                    AllocKind::BoxPrim {
                        kind: *kind,
                        src: *src,
                    },
                )),
                Inst::Copy { dst, src } => {
                    copies.push((*dst, *src));
                    None
                }
                _ => None,
            };
            if let Some((dst, kind)) = kind {
                let cid = cands.len();
                owner[dst.0 as usize] = Some(cid);
                alloc_at.insert((bi, ii), cid);
                cands.push(Candidate {
                    block: bi,
                    inst_idx: ii,
                    kind,
                    aliases: vec![dst],
                    escaped: false,
                    read_fields: HashMap::default(),
                    read_prim_offsets: HashSet::default(),
                    def_init_offsets: HashSet::default(),
                    box_def_init: false,
                    read_captures: HashSet::default(),
                    box_read: false,
                    box_ty: None,
                    prim_read: false,
                });
            }
        }
    }
}

/// Step 2 of [`sra_round`]: propagates single-def `Copy` aliases to a fixpoint;
/// any multi-def copy target escapes the source allocation.
fn propagate_aliases(
    defs: &[u32],
    copies: &[(Var, Var)],
    owner: &mut [Option<usize>],
    cands: &mut [Candidate],
) {
    loop {
        let mut progress = false;
        for &(dst, src) in copies {
            let Some(cid) = owner[src.0 as usize] else {
                continue;
            };
            if cands[cid].escaped {
                continue;
            }
            if defs[dst.0 as usize] == 1 && owner[dst.0 as usize].is_none() {
                owner[dst.0 as usize] = Some(cid);
                cands[cid].aliases.push(dst);
                progress = true;
            } else if owner[dst.0 as usize] != Some(cid) {
                cands[cid].escaped = true;
            }
        }
        if !progress {
            break;
        }
    }
}

/// Step 3 of [`sra_round`]: rejects any allocation that has an alias live
/// immediately before the allocation executes.
fn reject_live_before_alloc(
    f: &Function,
    alloc_at: &HashMap<(usize, usize), usize>,
    cands: &mut [Candidate],
) {
    let liv = live::liveness(f);
    let mut blocks_with_cands: HashSet<usize> = HashSet::default();
    for c in cands.iter() {
        if !c.escaped {
            blocks_with_cands.insert(c.block);
        }
    }
    for bi in blocks_with_cands {
        let block = &f.blocks[bi];
        let mut live_set: VarSet = liv.live_out.of(bi).to_set();
        block.term.uses(|v| live_set.insert(v));
        let handler = liv.handler_live[bi].as_ref();
        for (ii, inst) in block.insts.iter().enumerate().rev() {
            if let Some(d) = inst.def() {
                live_set.remove(d);
            }
            inst.uses(|v| live_set.insert(v));
            if let Some(h) = handler {
                live_set.union(h.view());
            }
            if let Some(&cid) = alloc_at.get(&(bi, ii)) {
                if !cands[cid].escaped {
                    for &alias in &cands[cid].aliases {
                        if live_set.contains(alias) {
                            cands[cid].escaped = true;
                            break;
                        }
                    }
                }
            }
        }
    }
}

/// Step 4 of [`sra_round`]: inspects every use of every candidate alias,
/// recording the fields / captures / cells read and marking the candidates
/// used in any other way as escaped.
fn classify_uses(
    f: &Function,
    classes: &[ClassLayout],
    owner: &[Option<usize>],
    consts: &HashMap<u32, i32>,
    cands: &mut [Candidate],
) {
    for block in &f.blocks {
        block.term.uses(|v| {
            if let Some(cid) = owner[v.0 as usize] {
                cands[cid].escaped = true;
            }
        });
        for inst in &block.insts {
            classify_inst(f, classes, owner, consts, cands, inst);
        }
    }
}

/// Step 5 of [`sra_round`]: definite-initialization analysis in the block of
/// each allocation, after it.
fn definite_init(f: &Function, owner: &[Option<usize>], cands: &mut [Candidate]) {
    for (cid, cand) in cands.iter_mut().enumerate() {
        if cand.escaped {
            continue;
        }
        let b_alloc = cand.block;
        let i_alloc = cand.inst_idx;
        match cand.kind {
            AllocKind::Object { .. } if !cand.read_fields.is_empty() => {
                let mut written: HashSet<u32> = HashSet::default();
                let mut read_before_write: HashSet<u32> = HashSet::default();
                for inst in &f.blocks[b_alloc].insts[i_alloc + 1..] {
                    match inst {
                        Inst::FieldSet { object, offset, .. }
                            if owner[object.0 as usize] == Some(cid) =>
                        {
                            written.insert(*offset);
                        }
                        Inst::FieldGet { object, offset, .. }
                            if owner[object.0 as usize] == Some(cid)
                                && !written.contains(offset) =>
                        {
                            read_before_write.insert(*offset);
                        }
                        _ => {}
                    }
                }
                for &off in &written {
                    if !read_before_write.contains(&off) {
                        cand.def_init_offsets.insert(off);
                    }
                }
                if !cand.read_prim_offsets.is_empty() {
                    let mut ok = true;
                    for &off in &cand.read_prim_offsets {
                        if read_before_write.contains(&off) {
                            ok = false;
                            break;
                        }
                    }
                    if ok {
                        for (bi, block) in f.blocks.iter().enumerate() {
                            if bi == b_alloc {
                                continue;
                            }
                            for inst in &block.insts {
                                if let Inst::FieldGet {
                                    object,
                                    offset,
                                    elem: ElemKind::F64 | ElemKind::Bool,
                                    ..
                                } = inst
                                {
                                    if owner[object.0 as usize] == Some(cid)
                                        && !written.contains(offset)
                                    {
                                        ok = false;
                                        break;
                                    }
                                }
                            }
                            if !ok {
                                break;
                            }
                        }
                    }
                    if !ok {
                        cand.escaped = true;
                    }
                }
            }
            AllocKind::Box { .. } if cand.box_read => {
                let mut written = false;
                let mut read_before_write = false;
                for inst in &f.blocks[b_alloc].insts[i_alloc + 1..] {
                    match inst {
                        Inst::BoxSet { boxed, .. } if owner[boxed.0 as usize] == Some(cid) => {
                            written = true;
                        }
                        Inst::BoxGet { boxed, .. }
                            if owner[boxed.0 as usize] == Some(cid) && !written =>
                        {
                            read_before_write = true;
                        }
                        _ => {}
                    }
                }
                cand.box_def_init = written && !read_before_write;
            }
            _ => {}
        }
    }
}

/// Step 6 of [`sra_round`]: allocates the scalar variables of each surviving
/// candidate.
fn allocate_replacements(f: &mut Function, cands: &[Candidate]) -> Vec<Option<Replacement>> {
    let mut repls: Vec<Option<Replacement>> = (0..cands.len()).map(|_| None).collect();
    for (cid, c) in cands.iter().enumerate() {
        if c.escaped {
            continue;
        }
        let repl = match &c.kind {
            AllocKind::Object { class } => {
                let mut offsets: Vec<u32> = c.read_fields.keys().copied().collect();
                offsets.sort_unstable();
                let mut fields =
                    HashMap::with_capacity_and_hasher(offsets.len(), Default::default());
                let mut init_order = Vec::with_capacity(offsets.len());
                for off in offsets {
                    let (elem, mty) = c.read_fields[&off];
                    let var = f.new_var(mty);
                    fields.insert(off, (var, elem));
                    if !c.def_init_offsets.contains(&off) {
                        init_order.push((var, mty));
                    }
                }
                Replacement::Object {
                    fields,
                    init_order,
                    class: *class,
                }
            }
            AllocKind::Array { items, elem } => {
                let mut idxs: Vec<u32> = c.read_captures.iter().copied().collect();
                idxs.sort_unstable();
                let mut elems = HashMap::with_capacity_and_hasher(idxs.len(), Default::default());
                let mut init_order = Vec::with_capacity(idxs.len());
                for idx in idxs {
                    let src = items[idx as usize];
                    let var = f.new_var(f.vars[src.0 as usize]);
                    elems.insert(idx, var);
                    init_order.push((var, src));
                }
                Replacement::Array {
                    elems,
                    init_order,
                    len: items.len() as i32,
                    elem: *elem,
                }
            }
            AllocKind::Closure { captures } => {
                let mut idxs: Vec<u32> = c.read_captures.iter().copied().collect();
                idxs.sort_unstable();
                let mut caps = HashMap::with_capacity_and_hasher(idxs.len(), Default::default());
                let mut init_order = Vec::with_capacity(idxs.len());
                for idx in idxs {
                    let src = captures[idx as usize];
                    let var = f.new_var(f.vars[src.0 as usize]);
                    caps.insert(idx, var);
                    init_order.push((var, src));
                }
                Replacement::Closure { caps, init_order }
            }
            AllocKind::Box { .. } => {
                let var = if c.box_read {
                    let mty = c.box_ty.expect("box type");
                    Some((f.new_var(mty), mty, !c.box_def_init))
                } else {
                    None
                };
                Replacement::Box { var }
            }
            AllocKind::BoxPrim { kind, src } => {
                let var = if c.prim_read {
                    Some((f.new_var(f.vars[src.0 as usize]), *src))
                } else {
                    None
                };
                Replacement::BoxPrim { kind: *kind, var }
            }
        };
        repls[cid] = Some(repl);
    }
    repls
}

/// Step 7 of [`sra_round`]: rewrites every block in a single pass, replacing
/// the allocations and their uses by the scalar variables.
fn rewrite(
    f: &mut Function,
    classes: &[ClassLayout],
    owner: &[Option<usize>],
    consts: &HashMap<u32, i32>,
    alloc_at: &HashMap<(usize, usize), usize>,
    repls: &[Option<Replacement>],
) {
    for (bi, block) in f.blocks.iter_mut().enumerate() {
        let old = std::mem::take(&mut block.insts);
        let old_locs = std::mem::take(&mut block.locs);
        let mut out = Vec::with_capacity(old.len());
        let mut out_locs = Vec::with_capacity(old_locs.len());
        for (ii, inst) in old.into_iter().enumerate() {
            let loc = old_locs.get(ii).copied().unwrap_or(SourceLoc::NONE);
            if let Some(&cid) = alloc_at.get(&(bi, ii)) {
                if let Some(repl) = &repls[cid] {
                    emit_alloc_init(repl, &mut out);
                    out_locs.resize(out.len(), loc);
                    continue;
                }
            }

            rewrite_inst(classes, owner, consts, repls, inst, &mut out);
            out_locs.resize(out.len(), loc);
        }
        block.insts = out;
        block.locs = out_locs;
    }
}

/// The part of [`classify_uses`] for one instruction.
fn classify_inst(
    f: &Function,
    classes: &[ClassLayout],
    owner: &[Option<usize>],
    consts: &HashMap<u32, i32>,
    cands: &mut [Candidate],
    inst: &Inst,
) {
    // The constant index of an element of array candidate `cid`, in bounds.
    let const_index = |cands: &[Candidate], cid: usize, index: Var| -> Option<u32> {
        let AllocKind::Array { items, .. } = &cands[cid].kind else {
            return None;
        };
        let k = *consts.get(&index.0)?;
        (k >= 0 && (k as usize) < items.len()).then_some(k as u32)
    };
    match inst {
        Inst::ArrayGet {
            dst, array, index, ..
        } if owner[array.0 as usize].is_some() => {
            let cid = owner[array.0 as usize].expect("owner");
            if owner[index.0 as usize].is_some() {
                cands[cid].escaped = true;
            }
            if !cands[cid].escaped {
                let ok = match (const_index(cands, cid, *index), &cands[cid].kind) {
                    (Some(k), AllocKind::Array { items, .. }) => {
                        mty_compatible(f.vars[items[k as usize].0 as usize], f.vars[dst.0 as usize])
                    }
                    _ => false,
                };
                if ok {
                    let k = const_index(cands, cid, *index).expect("index");
                    cands[cid].read_captures.insert(k);
                } else {
                    cands[cid].escaped = true;
                }
            }
        }
        Inst::ArraySet {
            array,
            index,
            value,
            elem: set_elem,
            ..
        } if owner[array.0 as usize].is_some() => {
            let cid = owner[array.0 as usize].expect("owner");
            if let Some(vcid) = owner[value.0 as usize] {
                cands[vcid].escaped = true;
            }
            if owner[index.0 as usize].is_some() {
                cands[cid].escaped = true;
            }
            if !cands[cid].escaped {
                let ok = match (const_index(cands, cid, *index), &cands[cid].kind) {
                    (Some(k), AllocKind::Array { items, elem }) => {
                        *elem == *set_elem
                            && mty_compatible(
                                f.vars[items[k as usize].0 as usize],
                                f.vars[value.0 as usize],
                            )
                    }
                    _ => false,
                };
                if !ok {
                    cands[cid].escaped = true;
                }
            }
        }
        Inst::ArrayLen { array, .. } if owner[array.0 as usize].is_some() => {
            let cid = owner[array.0 as usize].expect("owner");
            if !matches!(cands[cid].kind, AllocKind::Array { .. }) {
                cands[cid].escaped = true;
            }
        }
        Inst::Copy { dst, src } => {
            if let Some(cid) = owner[src.0 as usize] {
                if owner[dst.0 as usize] != Some(cid) {
                    cands[cid].escaped = true;
                }
            }
        }
        Inst::CheckNonNull { .. } => {
            // All 4 allocation kinds are guaranteed non-null.
        }
        Inst::FieldGet {
            dst,
            object,
            offset,
            elem,
            ..
        } => {
            if let Some(cid) = owner[object.0 as usize] {
                if !cands[cid].escaped {
                    let ok = match cands[cid].kind {
                        AllocKind::Object { class } => read_object_field(
                            f,
                            classes,
                            &mut cands[cid],
                            class,
                            *dst,
                            *offset,
                            *elem,
                        ),
                        _ => false,
                    };
                    if !ok {
                        cands[cid].escaped = true;
                    }
                }
            }
        }
        Inst::FieldSet {
            object,
            offset,
            value,
            elem,
            ..
        } => {
            // A value stored into a heap object escapes in this round
            // (it may become non-escaping in the next round once the
            // outer object is scalar-replaced).
            if let Some(vcid) = owner[value.0 as usize] {
                cands[vcid].escaped = true;
            }
            if let Some(cid) = owner[object.0 as usize] {
                if !cands[cid].escaped {
                    let ok = match cands[cid].kind {
                        AllocKind::Object { class } => {
                            let val_ty = f.vars[value.0 as usize];
                            owner[value.0 as usize] != Some(cid)
                                && classes[class as usize]
                                    .fields
                                    .iter()
                                    .any(|&(o, e)| o == *offset && e == *elem)
                                && elem_matches_mty(*elem, val_ty)
                        }
                        _ => false,
                    };
                    if !ok {
                        cands[cid].escaped = true;
                    }
                }
            }
        }
        Inst::InstanceOf { object, .. } => {
            if let Some(cid) = owner[object.0 as usize] {
                if !matches!(cands[cid].kind, AllocKind::Object { .. }) {
                    cands[cid].escaped = true;
                }
            }
        }
        Inst::TypeTest { src, test, .. } => {
            if let Some(cid) = owner[src.0 as usize] {
                let ok = match cands[cid].kind {
                    AllocKind::Object { class } => {
                        fold_object_typetest(classes, class, *test).is_some()
                    }
                    AllocKind::BoxPrim { kind, .. } => {
                        // (Tested on the primitive, which may be `undefined`
                        // / `null`.)
                        if kind.holds_missing() {
                            cands[cid].prim_read = true;
                        }
                        true
                    }
                    _ => false,
                };
                if !ok {
                    cands[cid].escaped = true;
                }
            }
        }
        Inst::Convert { op, src, .. } => {
            if let Some(cid) = owner[src.0 as usize] {
                match (&cands[cid].kind, op) {
                    (AllocKind::Object { .. }, ConvOp::RefToBool) => {}
                    // (`0n` is false.)
                    (AllocKind::Object { class }, ConvOp::UnionToBool)
                        if classes[*class as usize].kind != crate::mir::ClassKind::BigInt => {}
                    (AllocKind::BoxPrim { kind, .. }, ConvOp::RefToBool) => {
                        if kind.holds_missing() {
                            cands[cid].prim_read = true;
                        }
                    }
                    (AllocKind::BoxPrim { .. }, ConvOp::UnionToBool) => {
                        cands[cid].prim_read = true;
                    }
                    _ => cands[cid].escaped = true,
                }
            }
        }
        Inst::CaptureGet { dst, env, index } => {
            if let Some(cid) = owner[env.0 as usize] {
                if !cands[cid].escaped {
                    let ok = match &cands[cid].kind {
                        AllocKind::Closure { captures } => {
                            let idx = *index as usize;
                            if idx < captures.len()
                                && mty_compatible(
                                    f.vars[captures[idx].0 as usize],
                                    f.vars[dst.0 as usize],
                                )
                            {
                                cands[cid].read_captures.insert(*index);
                                true
                            } else {
                                false
                            }
                        }
                        _ => false,
                    };
                    if !ok {
                        cands[cid].escaped = true;
                    }
                }
            }
        }
        Inst::BoxGet { dst, boxed } => {
            if let Some(cid) = owner[boxed.0 as usize] {
                if !cands[cid].escaped {
                    let dst_ty = f.vars[dst.0 as usize];
                    let ok = match cands[cid].kind {
                        AllocKind::Box { is_ref } if dst_ty.is_ref() == is_ref => {
                            cands[cid].box_read = true;
                            unify_box_ty(&mut cands[cid].box_ty, dst_ty)
                        }
                        _ => false,
                    };
                    if !ok {
                        cands[cid].escaped = true;
                    }
                }
            }
        }
        Inst::BoxSet { boxed, value } => {
            if let Some(vcid) = owner[value.0 as usize] {
                cands[vcid].escaped = true;
            }
            if let Some(cid) = owner[boxed.0 as usize] {
                if !cands[cid].escaped {
                    let val_ty = f.vars[value.0 as usize];
                    let ok = match cands[cid].kind {
                        AllocKind::Box { is_ref }
                            if val_ty.is_ref() == is_ref
                                && owner[value.0 as usize] != Some(cid) =>
                        {
                            unify_box_ty(&mut cands[cid].box_ty, val_ty)
                        }
                        _ => false,
                    };
                    if !ok {
                        cands[cid].escaped = true;
                    }
                }
            }
        }
        Inst::UnboxPrim { dst, src } => {
            if let Some(cid) = owner[src.0 as usize] {
                if !cands[cid].escaped {
                    let ok = match cands[cid].kind {
                        AllocKind::BoxPrim { src: orig, .. }
                            if f.vars[dst.0 as usize] == f.vars[orig.0 as usize] =>
                        {
                            cands[cid].prim_read = true;
                            true
                        }
                        _ => false,
                    };
                    if !ok {
                        cands[cid].escaped = true;
                    }
                }
            }
        }
        other => {
            other.uses(|v| {
                if let Some(cid) = owner[v.0 as usize] {
                    cands[cid].escaped = true;
                }
            });
        }
    }
}

/// Records a `FieldGet` of field `offset` from candidate object `cand` of class
/// `class` into `dst`; false when the read does not match the field.
fn read_object_field(
    f: &Function,
    classes: &[ClassLayout],
    cand: &mut Candidate,
    class: u32,
    dst: Var,
    offset: u32,
    elem: ElemKind,
) -> bool {
    let dst_ty = f.vars[dst.0 as usize];
    let valid_field = classes[class as usize]
        .fields
        .iter()
        .any(|&(o, e)| o == offset && e == elem)
        && elem_matches_mty(elem, dst_ty);
    if valid_field {
        if matches!(elem, ElemKind::F64 | ElemKind::Bool) {
            cand.read_prim_offsets.insert(offset);
        }
        let entry = cand
            .read_fields
            .entry(offset)
            .or_insert((elem, field_mty(elem, dst_ty)));
        if entry.0 != elem {
            false
        } else {
            if entry.1 == MTy::Str && dst_ty == MTy::Ref {
                entry.1 = MTy::Ref;
            }
            true
        }
    } else {
        false
    }
}

/// Emits the initialization of the scalar variables replacing an allocation.
fn emit_alloc_init(repl: &Replacement, out: &mut Vec<Inst>) {
    match repl {
        Replacement::Object { init_order, .. } => {
            for &(var, mty) in init_order {
                out.push(Inst::Const {
                    dst: var,
                    value: zero_const(mty),
                });
            }
        }
        Replacement::Closure { init_order, .. } | Replacement::Array { init_order, .. } => {
            for &(var, src) in init_order {
                out.push(Inst::Copy { dst: var, src });
            }
        }
        Replacement::Box { var } => {
            if let Some((v, mty, needs_zero)) = *var {
                if needs_zero {
                    out.push(Inst::Const {
                        dst: v,
                        value: zero_const(mty),
                    });
                }
            }
        }
        Replacement::BoxPrim { var, .. } => {
            if let Some((v, src)) = *var {
                out.push(Inst::Copy { dst: v, src });
            }
        }
    }
}

/// Rewrites one instruction that is not an allocation: a use of a replaced
/// allocation becomes a use of its scalar variables (or is dropped).
fn rewrite_inst(
    classes: &[ClassLayout],
    owner: &[Option<usize>],
    consts: &HashMap<u32, i32>,
    repls: &[Option<Replacement>],
    inst: Inst,
    out: &mut Vec<Inst>,
) {
    let replaced = |v: Var| owner[v.0 as usize].and_then(|cid| repls[cid].as_ref());
    match inst {
        Inst::ArrayGet {
            dst, array, index, ..
        } if replaced(array).is_some() => {
            if let Some(Replacement::Array { elems, .. }) = replaced(array) {
                let k = consts[&index.0] as u32;
                out.push(Inst::Copy {
                    dst,
                    src: elems[&k],
                });
            }
        }
        Inst::ArraySet {
            array,
            index,
            value,
            ..
        } if replaced(array).is_some() => {
            if let Some(Replacement::Array { elems, elem, .. }) = replaced(array) {
                let k = consts[&index.0] as u32;
                if let Some(&dst) = elems.get(&k) {
                    if *elem == ElemKind::U8 {
                        out.push(Inst::Convert {
                            dst,
                            op: ConvOp::WrapU8,
                            src: value,
                        });
                    } else {
                        out.push(Inst::Copy { dst, src: value });
                    }
                }
                // Otherwise an element never read: the store is dropped.
            }
        }
        Inst::ArrayLen { dst, array } if replaced(array).is_some() => {
            if let Some(Replacement::Array { len, .. }) = replaced(array) {
                out.push(Inst::Const {
                    dst,
                    value: Const::I32(*len),
                });
            }
        }
        Inst::Copy { src, .. } if owner[src.0 as usize].is_some_and(|cid| repls[cid].is_some()) => {
            // Drop internal alias copy.
        }
        Inst::CheckNonNull { src, .. }
            if owner[src.0 as usize].is_some_and(|cid| repls[cid].is_some()) =>
        {
            // Non-escaping allocation is never null.
        }
        Inst::FieldGet {
            dst,
            object,
            offset,
            ..
        } if owner[object.0 as usize].is_some_and(|cid| repls[cid].is_some()) => {
            let cid = owner[object.0 as usize].unwrap();
            if let Some(Replacement::Object { fields, .. }) = &repls[cid] {
                let &(src, _) = &fields[&offset];
                out.push(Inst::Copy { dst, src });
            }
        }
        Inst::FieldSet {
            object,
            offset,
            value,
            ..
        } if owner[object.0 as usize].is_some_and(|cid| repls[cid].is_some()) => {
            let cid = owner[object.0 as usize].unwrap();
            if let Some(Replacement::Object { fields, .. }) = &repls[cid] {
                if let Some(&(dst, elem)) = fields.get(&offset) {
                    if elem == ElemKind::U8 {
                        out.push(Inst::Convert {
                            dst,
                            op: ConvOp::WrapU8,
                            src: value,
                        });
                    } else {
                        out.push(Inst::Copy { dst, src: value });
                    }
                }
                // Otherwise write-only field: drop store.
            }
        }
        Inst::InstanceOf {
            dst,
            object,
            class: target,
        } if owner[object.0 as usize].is_some_and(|cid| repls[cid].is_some()) => {
            let cid = owner[object.0 as usize].unwrap();
            if let Some(Replacement::Object { class, .. }) = &repls[cid] {
                out.push(Inst::Const {
                    dst,
                    value: Const::Bool(is_subclass(classes, *class, target)),
                });
            }
        }
        Inst::TypeTest { dst, src, test }
            if owner[src.0 as usize].is_some_and(|cid| repls[cid].is_some()) =>
        {
            let cid = owner[src.0 as usize].unwrap();
            let val = match repls[cid].as_ref().unwrap() {
                Replacement::Object { class, .. } => {
                    fold_object_typetest(classes, *class, test).unwrap()
                }
                Replacement::BoxPrim {
                    kind,
                    var: Some((v, _)),
                } if kind.holds_missing() => {
                    out.push(Inst::TypeTest { dst, src: *v, test });
                    return;
                }
                Replacement::BoxPrim { kind, .. } => test.on_prim(*kind),
                _ => unreachable!(),
            };
            out.push(Inst::Const {
                dst,
                value: Const::Bool(val),
            });
        }
        Inst::Convert { dst, op, src }
            if owner[src.0 as usize].is_some_and(|cid| repls[cid].is_some()) =>
        {
            let cid = owner[src.0 as usize].unwrap();
            match (repls[cid].as_ref().unwrap(), op) {
                (
                    Replacement::BoxPrim {
                        kind,
                        var: Some((v, _)),
                    },
                    ConvOp::RefToBool,
                ) if kind.holds_missing() => out.push(Inst::TypeTest {
                    dst,
                    src: *v,
                    test: TypeTest::Prim(*kind),
                }),
                (Replacement::Object { .. }, ConvOp::RefToBool | ConvOp::UnionToBool)
                | (Replacement::BoxPrim { .. }, ConvOp::RefToBool) => {
                    out.push(Inst::Const {
                        dst,
                        value: Const::Bool(true),
                    });
                }
                (Replacement::BoxPrim { kind, var }, ConvOp::UnionToBool) => {
                    let (v, _) = var.unwrap();
                    match kind {
                        PrimKind::Bool => out.push(Inst::Copy { dst, src: v }),
                        PrimKind::I32 | PrimKind::U8 => out.push(Inst::Convert {
                            dst,
                            op: ConvOp::I32ToBool,
                            src: v,
                        }),
                        PrimKind::I64 => out.push(Inst::Convert {
                            dst,
                            op: ConvOp::I64ToBool,
                            src: v,
                        }),
                        PrimKind::F32 => out.push(Inst::Convert {
                            dst,
                            op: ConvOp::F32ToBool,
                            src: v,
                        }),
                        PrimKind::F64 => out.push(Inst::Convert {
                            dst,
                            op: ConvOp::F64ToBool,
                            src: v,
                        }),
                    }
                }
                _ => unreachable!(),
            }
        }
        Inst::CaptureGet { dst, env, index }
            if owner[env.0 as usize].is_some_and(|cid| repls[cid].is_some()) =>
        {
            let cid = owner[env.0 as usize].unwrap();
            if let Some(Replacement::Closure { caps, .. }) = &repls[cid] {
                let src = caps[&index];
                out.push(Inst::Copy { dst, src });
            }
        }
        Inst::BoxGet { dst, boxed }
            if owner[boxed.0 as usize].is_some_and(|cid| repls[cid].is_some()) =>
        {
            let cid = owner[boxed.0 as usize].unwrap();
            if let Some(Replacement::Box {
                var: Some((src, _, _)),
            }) = &repls[cid]
            {
                out.push(Inst::Copy { dst, src: *src });
            }
        }
        Inst::BoxSet { boxed, value }
            if owner[boxed.0 as usize].is_some_and(|cid| repls[cid].is_some()) =>
        {
            let cid = owner[boxed.0 as usize].unwrap();
            if let Some(Replacement::Box {
                var: Some((dst, _, _)),
            }) = &repls[cid]
            {
                out.push(Inst::Copy {
                    dst: *dst,
                    src: value,
                });
            }
            // Otherwise write-only box: drop store.
        }
        Inst::UnboxPrim { dst, src }
            if owner[src.0 as usize].is_some_and(|cid| repls[cid].is_some()) =>
        {
            let cid = owner[src.0 as usize].unwrap();
            if let Some(Replacement::BoxPrim {
                var: Some((v, _)), ..
            }) = &repls[cid]
            {
                out.push(Inst::Copy { dst, src: *v });
            }
        }
        other => out.push(other),
    }
}

/// The initial value of a field of type `ty` read before it is written
/// (references: `undefined`; `number` and `boolean` fields read before
/// written are not replaced).
fn zero_const(ty: MTy) -> Const {
    match ty {
        MTy::Bool => Const::Bool(false),
        MTy::I32 => Const::I32(0),
        MTy::I64 => Const::I64(0),
        MTy::F32 => Const::F32(0.0),
        MTy::F64 => Const::F64(0.0),
        MTy::Str | MTy::Ref => Const::Undefined,
    }
}

fn field_mty(elem: ElemKind, hint: MTy) -> MTy {
    match elem {
        ElemKind::Bool => MTy::Bool,
        ElemKind::U8 | ElemKind::I32 => MTy::I32,
        ElemKind::I64 => MTy::I64,
        ElemKind::F32 => MTy::F32,
        ElemKind::F64 => MTy::F64,
        ElemKind::Ref | ElemKind::NullableRef => {
            if hint == MTy::Str {
                MTy::Str
            } else {
                MTy::Ref
            }
        }
    }
}

fn mty_compatible(a: MTy, b: MTy) -> bool {
    a == b || (a.is_ref() && b.is_ref())
}

fn unify_box_ty(slot: &mut Option<MTy>, ty: MTy) -> bool {
    match *slot {
        None => {
            *slot = Some(ty);
            true
        }
        Some(prev) => {
            if prev == ty {
                true
            } else if prev.is_ref() && ty.is_ref() {
                *slot = Some(MTy::Ref);
                true
            } else {
                false
            }
        }
    }
}

/// Whether objects of `class` are instances of `target` (as
/// [`crate::mir::instances`] lists them).
fn is_subclass(classes: &[ClassLayout], mut class: u32, target: u32) -> bool {
    let generic = &classes[target as usize].name;
    loop {
        let name = &classes[class as usize].name;
        if class == target
            || name
                .split_once('<')
                .is_some_and(|(base, _)| base == generic)
        {
            return true;
        }
        match classes[class as usize].parent {
            Some(p) => class = p,
            None => return false,
        }
    }
}

fn fold_object_typetest(classes: &[ClassLayout], class: u32, test: TypeTest) -> Option<bool> {
    let is_class_val = classes[class as usize].kind == crate::mir::ClassKind::ClassValue;
    match test {
        TypeTest::Null
        | TypeTest::Undefined
        | TypeTest::Nullish
        | TypeTest::Prim(_)
        | TypeTest::Number
        | TypeTest::Str
        | TypeTest::Array
        | TypeTest::RefArray
        | TypeTest::RefElems
        | TypeTest::PrimArray(_)
        | TypeTest::Dict
        | TypeTest::DictOf { .. } => Some(false),
        TypeTest::Class(c) => Some(is_subclass(classes, class, c)),
        TypeTest::Object => (!is_class_val).then_some(true),
        TypeTest::Function | TypeTest::FnType(_) => (!is_class_val).then_some(false),
        TypeTest::Iface(_) | TypeTest::TypeOf(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mir::{BinOp, Block, BlockId, DynRet, DynSig, FuncId, Terminator};

    fn empty_class(name: &str, fields: Vec<(u32, ElemKind)>) -> ClassLayout {
        ClassLayout {
            name: name.into(),
            kind: crate::mir::ClassKind::Plain,
            parent: None,
            size: 24,
            fields,
            ptr_offsets: Vec::new(),
            field_names: Vec::new(),
            internal: Vec::new(),
            error: None,
            field_casts: Vec::new(),
            tags: Vec::new(),
            assigned: Vec::new(),
            methods: Vec::new(),
            vtable: Vec::new(),
            own_methods: Vec::new(),
            shown: None,
            key: 0,
        }
    }

    fn make_prog(f: Function, classes: Vec<ClassLayout>) -> Program {
        Program {
            funcs: vec![f],
            errors: None,
            classes,
            n_ifaces: 0,
            ifaces: Vec::new(),
            itables: Vec::new(),
            array_types: Vec::new(),
            globals: Vec::new(),
            constants: Vec::new(),
            global_keys: Vec::new(),
            strings: Vec::new(),
            init: FuncId(0),
            hosts: Vec::new(),
            casts: Vec::new(),
            types: Vec::new(),
            n_ics: 0,
            key_lists: Vec::new(),
            own_lists: Vec::new(),
            source_files: Vec::new(),
            positions: Vec::new(),
            inline_locs: Vec::new(),
        }
    }

    #[test]
    fn eliminates_non_escaping_object_in_loop() {
        // Loop allocating a Point { x: f64, y: f64 } every iteration and adding
        // x + y.
        let f = Function {
            non_null: Vec::new(),
            predicate: false,
            name: "f".into(),
            params: vec![Var(0)],
            ret: Some(MTy::F64),
            vars: vec![
                MTy::F64, // 0: n
                MTy::Ref, // 1: p = NewObject
                MTy::F64, // 2: x
                MTy::F64, // 3: y
                MTy::F64, // 4: sum
            ],
            blocks: vec![Block {
                insts: vec![
                    Inst::NewObject {
                        dst: Var(1),
                        class: 0,
                        own: 0,
                    },
                    Inst::FieldSet {
                        object: Var(1),
                        offset: 8,
                        value: Var(0),
                        elem: ElemKind::F64,
                        class: 0,
                    },
                    Inst::FieldSet {
                        object: Var(1),
                        offset: 16,
                        value: Var(0),
                        elem: ElemKind::F64,
                        class: 0,
                    },
                    Inst::FieldGet {
                        dst: Var(2),
                        object: Var(1),
                        offset: 8,
                        elem: ElemKind::F64,
                        class: 0,
                    },
                    Inst::FieldGet {
                        dst: Var(3),
                        object: Var(1),
                        offset: 16,
                        elem: ElemKind::F64,
                        class: 0,
                    },
                    Inst::Binary {
                        dst: Var(4),
                        op: BinOp::Add,
                        ty: MTy::F64,
                        lhs: Var(2),
                        rhs: Var(3),
                    },
                ],
                term: Terminator::Return(Some(Var(4))),
                handler: None,
                locs: Vec::new(),
                term_loc: SourceLoc::NONE,
            }],
            captures: None,
            dyn_sig: DynSig {
                params: Vec::new(),
                ret: DynRet::Void,
                rest: false,
                entry: None,
                types: Vec::new(),
                closure: Default::default(),
            },
            source: SourceLoc::NONE,
        };
        let mut prog = make_prog(
            f,
            vec![empty_class(
                "Pt",
                vec![(8, ElemKind::F64), (16, ElemKind::F64)],
            )],
        );
        assert!(scalar_replace_aggregates(&mut prog));
        assert!(!prog.funcs[0].blocks[0].insts.iter().any(|i| matches!(
            i,
            Inst::NewObject { .. } | Inst::FieldGet { .. } | Inst::FieldSet { .. }
        )));
    }

    #[test]
    fn preserves_loop_carried_previous_instance() {
        // bb0: prev = NewObject(0); jump bb1
        // bb1: cur = NewObject(0); x = prev.x; y = cur.x; prev = cur; branch
        // bb1/bb2 `cur` is copied into multi-def `prev`, so `cur` must NOT be
        // scalar-replaced.
        let f = Function {
            non_null: Vec::new(),
            predicate: false,
            name: "f".into(),
            params: vec![Var(0)],
            ret: Some(MTy::F64),
            vars: vec![MTy::Bool, MTy::Ref, MTy::Ref, MTy::F64, MTy::F64],
            blocks: vec![
                Block {
                    insts: vec![Inst::NewObject {
                        dst: Var(1),
                        class: 0,
                        own: 0,
                    }],
                    term: Terminator::Jump(BlockId(1)),
                    locs: Vec::new(),
                    term_loc: SourceLoc::NONE,
                    handler: None,
                },
                Block {
                    insts: vec![
                        Inst::NewObject {
                            dst: Var(2),
                            class: 0,
                            own: 0,
                        },
                        Inst::FieldGet {
                            dst: Var(3),
                            object: Var(1),
                            offset: 8,
                            elem: ElemKind::F64,
                            class: 0,
                        },
                        Inst::FieldGet {
                            dst: Var(4),
                            object: Var(2),
                            offset: 8,
                            elem: ElemKind::F64,
                            class: 0,
                        },
                        Inst::Copy {
                            dst: Var(1),
                            src: Var(2),
                        },
                    ],
                    term: Terminator::Branch {
                        cond: Var(0),
                        then: BlockId(1),
                        else_: BlockId(2),
                    },
                    locs: Vec::new(),
                    term_loc: SourceLoc::NONE,
                    handler: None,
                },
                Block {
                    insts: Vec::new(),
                    term: Terminator::Return(Some(Var(3))),
                    locs: Vec::new(),
                    term_loc: SourceLoc::NONE,
                    handler: None,
                },
            ],
            captures: None,
            dyn_sig: DynSig {
                params: Vec::new(),
                ret: DynRet::Void,
                rest: false,
                entry: None,
                types: Vec::new(),
                closure: Default::default(),
            },
            source: SourceLoc::NONE,
        };
        let mut prog = make_prog(f, vec![empty_class("Pt", vec![(8, ElemKind::F64)])]);
        assert!(!scalar_replace_aggregates(&mut prog));
    }

    #[test]
    fn eliminates_closure_then_captured_box_in_fixpoint() {
        let f = Function {
            non_null: Vec::new(),
            predicate: false,
            name: "f".into(),
            params: vec![Var(0)],
            ret: Some(MTy::F64),
            vars: vec![
                MTy::F64, // 0: x
                MTy::Ref, // 1: box
                MTy::Ref, // 2: closure
                MTy::Ref, // 3: captured box
                MTy::F64, // 4: loaded
            ],
            blocks: vec![Block {
                insts: vec![
                    Inst::BoxNew {
                        dst: Var(1),
                        is_ref: false,
                    },
                    Inst::BoxSet {
                        boxed: Var(1),
                        value: Var(0),
                    },
                    Inst::NewClosure {
                        dst: Var(2),
                        func: FuncId(0),
                        captures: vec![Var(1)],
                    },
                    Inst::CaptureGet {
                        dst: Var(3),
                        env: Var(2),
                        index: 0,
                    },
                    Inst::BoxGet {
                        dst: Var(4),
                        boxed: Var(3),
                    },
                ],
                term: Terminator::Return(Some(Var(4))),
                handler: None,
                locs: Vec::new(),
                term_loc: SourceLoc::NONE,
            }],
            captures: None,
            dyn_sig: DynSig {
                params: Vec::new(),
                ret: DynRet::Void,
                rest: false,
                entry: None,
                types: Vec::new(),
                closure: Default::default(),
            },
            source: SourceLoc::NONE,
        };
        let mut prog = make_prog(f, Vec::new());
        assert!(scalar_replace_aggregates(&mut prog));
        assert!(!prog.funcs[0].blocks[0].insts.iter().any(|i| matches!(
            i,
            Inst::NewClosure { .. }
                | Inst::CaptureGet { .. }
                | Inst::BoxNew { .. }
                | Inst::BoxGet { .. }
                | Inst::BoxSet { .. }
        )));
    }
}
