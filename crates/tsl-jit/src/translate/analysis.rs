//! What instructions may do that matters to native code.

use cranelift_codegen::ir::MemFlagsData;
use tsl_mir as mir;
use tsl_mir::{Inst, Terminator};
use tsl_runtime::native::Helper;

use super::ctx::Ctx;
use crate::Callable;

/// Of loads from memory that never changes, at addresses valid anywhere in
/// a function.
pub(super) fn fixed() -> MemFlagsData {
    MemFlagsData::trusted()
        .with_readonly(true)
        .with_can_move(true)
}

/// Computes which 8-byte words (`bit k` = `[8 + 8*k .. 16 + 8*k)`) of a freshly
/// allocated object are completely overwritten by `FieldSet` instructions in
/// the same block before any read, safepoint, or potentially failing
/// instruction.
pub(super) fn new_object_skip_zero(
    c: &Ctx<'_, '_>,
    block: &mir::Block,
    inst_idx: usize,
    dst: mir::Var,
    class: u32,
) -> u32 {
    if block.handler.is_some() {
        return 0;
    }
    let (size, _) = c.h.classes[class as usize];
    if size <= 8 || size > 256 {
        return 0;
    }
    let mut aliases = vec![dst];
    let mut written_bytes = [0u8; 32];
    for inst in &block.insts[inst_idx + 1..] {
        if may_collect_inst(c.f, inst, c.ids, &c.h.no_gc) {
            break;
        }
        match inst {
            Inst::Copy { dst: d, src } => {
                if aliases.contains(src) {
                    if !aliases.contains(d) {
                        aliases.push(*d);
                    }
                } else {
                    aliases.retain(|a| a != d);
                }
            }
            Inst::FieldSet {
                object,
                offset,
                value,
                elem,
                ..
            } if aliases.contains(object) && !aliases.contains(value) => {
                let start = *offset as usize;
                let end = start + elem.size() as usize;
                for b in start..end {
                    if b >= 8 {
                        let rel = b - 8;
                        let w = rel >> 3;
                        if w < 32 {
                            written_bytes[w] |= 1u8 << (rel & 7);
                        }
                    }
                }
            }
            other => {
                if !is_no_fail_inst(c.f, other) {
                    break;
                }
                let mut uses_alias = false;
                other.uses(|v| uses_alias |= aliases.contains(&v));
                if uses_alias {
                    break;
                }
                if let Some(d) = other.def() {
                    aliases.retain(|a| a != &d);
                }
            }
        }
    }
    let mut mask = 0u32;
    for (k, &bm) in written_bytes.iter().enumerate() {
        if bm == 0xFF {
            mask |= 1u32 << k;
        }
    }
    mask
}

/// The variables live across an instruction during which the collector
/// may run, or into an exception handler (whose error object is allocated).
pub(super) fn rooted_vars(
    f: &mir::Function,
    live: &tsl_mir::live::Liveness,
    ids: &Callable,
    no_gc: &[bool],
) -> Vec<bool> {
    let mut rooted = vec![false; f.vars.len()];
    for (bi, block) in f.blocks.iter().enumerate() {
        let after =
            tsl_mir::live::live_after(block, &live.live_out[bi], live.handler_live[bi].as_ref());
        for (i, inst) in block.insts.iter().enumerate() {
            if may_collect_inst(f, inst, ids, no_gc) {
                let def = inst.def();
                for v in after[i].iter() {
                    if Some(v) != def {
                        rooted[v.0 as usize] = true;
                    }
                }
            }
        }
        if let Some(h) = &live.handler_live[bi] {
            for v in h.iter() {
                rooted[v.0 as usize] = true;
            }
        }
        if matches!(block.term, Terminator::Throw(_)) {
            for v in live.live_out[bi].iter() {
                rooted[v.0 as usize] = true;
            }
        }
    }
    rooted
}

/// Which functions of `batch` (and everything they directly call) can never
/// allocate or trigger garbage collection: sets them in `no_gc`, where
/// those compiled before are. (A call of a function that is not `callable`
/// goes through the runtime, which may.)
pub(crate) fn compute_no_gc(batch: &[(u32, mir::Function)], callable: &[bool], no_gc: &mut [bool]) {
    for (i, _) in batch {
        no_gc[*i as usize] = true;
    }
    loop {
        let mut changed = false;
        for (fi, f) in batch {
            let fi = *fi as usize;
            if !no_gc[fi] {
                continue;
            }
            let ok = f.blocks.iter().all(|b| {
                b.handler.is_none()
                    && !matches!(b.term, Terminator::Throw(_))
                    && b.insts.iter().all(|inst| match inst {
                        Inst::Call { func, .. } => {
                            callable[func.0 as usize] && no_gc[func.0 as usize]
                        }
                        _ => !may_collect(f, inst),
                    })
            });
            if !ok {
                no_gc[fi] = false;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
}

pub(super) fn may_collect_inst(
    f: &mir::Function,
    inst: &Inst,
    ids: &Callable,
    no_gc: &[bool],
) -> bool {
    match inst {
        Inst::Call { func, .. } if ids.contains(func.0) && no_gc[func.0 as usize] => false,
        _ => may_collect(f, inst),
    }
}

fn is_no_fail_inst(f: &mir::Function, inst: &Inst) -> bool {
    !inst.effects(f).may_fail
}

/// Whether the collector may run during a call of helper `h` (it may
/// allocate or call TypeScript code).
pub(super) fn helper_may_collect(h: Helper) -> bool {
    h.takes_ctx()
        && !matches!(
            h,
            Helper::StrCodeUnit
                | Helper::NullFail
                | Helper::ArrayIndexFail
                | Helper::Tick
                | Helper::Shade
        )
}

/// Whether `f` is a leaf function that can never set `VmCtx::pending`.
pub(crate) fn is_no_fail(f: &mir::Function) -> bool {
    is_leaf(f)
        && f.blocks.iter().all(|b| {
            !matches!(b.term, Terminator::Throw(_) | Terminator::Unreachable)
                && b.insts.iter().all(|i| is_no_fail_inst(f, i))
        })
}

/// Whether `f` neither calls nor allocates, so the collector cannot run
/// while it is active: its references need no GC roots and it needs no
/// stack check. Errors it raises (bounds, `null`) may allocate, so it must
/// not catch them.
pub(super) fn is_leaf(f: &mir::Function) -> bool {
    f.blocks.iter().all(|b| {
        b.handler.is_none()
            && !matches!(b.term, Terminator::Throw(_))
            && b.insts.iter().all(|i| !may_collect(f, i))
    })
}

/// Whether `op` is a byte memory read or write (translated inline).
pub(super) fn is_bytes_op(op: mir::Intrinsic) -> bool {
    use mir::Intrinsic as I;
    matches!(
        op,
        I::BytesGetI8
            | I::BytesGetU8
            | I::BytesGetI16
            | I::BytesGetU16
            | I::BytesGetI32
            | I::BytesGetU32
            | I::BytesGetF32
            | I::BytesGetF64
            | I::BytesGetI64
            | I::BytesSet8
            | I::BytesSet16
            | I::BytesSet32
            | I::BytesSetF32
            | I::BytesSetF64
            | I::BytesSetI64
    )
}

/// Whether the collector may run during `inst` (it calls or allocates).
fn may_collect(f: &mir::Function, inst: &Inst) -> bool {
    let e = inst.effects(f);
    e.calls || e.allocates
}
