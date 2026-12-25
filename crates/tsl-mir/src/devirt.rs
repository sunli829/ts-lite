//! Devirtualization of interface and virtual calls (M5.8, plus exact-class
//! tracking for `NewObject`).

use tsl_diagnostics::map::HashMap;

use crate::{ElemKind, Function, Inst, MTy, Program, Var};

/// Turns calls of interface methods into direct calls when a single class
/// implements the interface, and turns `CallVirtual` / `CallIface` /
/// `IfaceGet` / `IfaceSet` on variables with a statically known exact class
/// (from `NewObject`) into direct calls / field accesses.
///
/// Returns whether any instruction was rewritten.
pub fn devirtualize_interfaces(prog: &mut Program) -> bool {
    let mut only: Vec<Option<usize>> = vec![None; prog.n_ifaces as usize];
    let mut count = vec![0u32; prog.n_ifaces as usize];
    let mut itable_map: HashMap<(u32, u32), usize> =
        HashMap::with_capacity_and_hasher(prog.itables.len(), Default::default());
    for (i, t) in prog.itables.iter().enumerate() {
        count[t.iface as usize] += 1;
        only[t.iface as usize] = Some(i);
        itable_map.insert((t.class, t.iface), i);
    }
    let mut changed = false;
    for f in &mut prog.funcs {
        let known_class = exact_classes(f);
        for block in &mut f.blocks {
            for inst in &mut block.insts {
                match inst {
                    Inst::CallIface {
                        dst,
                        iface,
                        method,
                        args,
                    } => {
                        let target_itable = args
                            .first()
                            .and_then(|v| known_class.get(v).copied())
                            .and_then(|cls| itable_map.get(&(cls, *iface)).copied())
                            .or_else(|| {
                                // (Not for an open interface: objects without
                                // the itable reach it too.)
                                let i = *iface as usize;
                                let open = prog.ifaces.get(i).is_some_and(|m| m.open);
                                (count[i] == 1 && !open).then(|| only[i].expect("itable"))
                            });
                        if let Some(ti) = target_itable {
                            let t = &prog.itables[ti];
                            if let Some(&func) = t.methods.get(*method as usize) {
                                *inst = Inst::Call {
                                    dst: *dst,
                                    func,
                                    args: std::mem::take(args),
                                };
                                changed = true;
                            }
                        }
                    }
                    Inst::CallVirtual { dst, slot, args } => {
                        if let Some(cls) = args.first().and_then(|v| known_class.get(v).copied()) {
                            if let Some(&func) =
                                prog.classes[cls as usize].vtable.get(*slot as usize)
                            {
                                *inst = Inst::Call {
                                    dst: *dst,
                                    func,
                                    args: std::mem::take(args),
                                };
                                changed = true;
                            }
                        }
                    }
                    Inst::IfaceGet {
                        dst,
                        object,
                        iface,
                        member,
                        ..
                    } => {
                        if let Some(cls) = known_class.get(object).copied() {
                            if let Some(&ti) = itable_map.get(&(cls, *iface)) {
                                if let Some(&(offset, elem)) =
                                    prog.itables[ti].fields.get(*member as usize)
                                {
                                    if offset != crate::ABSENT_FIELD
                                        && elem_matches_mty(elem, f.vars[dst.0 as usize])
                                    {
                                        *inst = Inst::FieldGet {
                                            dst: *dst,
                                            object: *object,
                                            offset,
                                            elem,
                                        };
                                        changed = true;
                                    }
                                }
                            }
                        }
                    }
                    Inst::IfaceSet {
                        object,
                        iface,
                        member,
                        value,
                        ..
                    } => {
                        if let Some(cls) = known_class.get(object).copied() {
                            if let Some(&ti) = itable_map.get(&(cls, *iface)) {
                                if let Some(&(offset, elem)) =
                                    prog.itables[ti].fields.get(*member as usize)
                                {
                                    if offset != crate::ABSENT_FIELD
                                        && elem_matches_mty(elem, f.vars[value.0 as usize])
                                    {
                                        *inst = Inst::FieldSet {
                                            object: *object,
                                            offset,
                                            value: *value,
                                            elem,
                                        };
                                        changed = true;
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    changed
}

/// Variables assigned exactly once whose value is guaranteed to be an instance
/// of an exact class (created by `NewObject` and propagated through single-def
/// `Copy` chains).
fn exact_classes(f: &Function) -> HashMap<Var, u32> {
    let mut defs = vec![0u32; f.vars.len()];
    for &p in &f.params {
        defs[p.0 as usize] += 1;
    }
    for block in &f.blocks {
        if let Some((_, catch)) = block.handler {
            defs[catch.0 as usize] += 1;
        }
        for inst in &block.insts {
            if let Some(d) = inst.def() {
                defs[d.0 as usize] += 1;
            }
        }
    }
    let mut known: HashMap<Var, u32> = HashMap::default();
    let mut copies: Vec<(Var, Var)> = Vec::new();
    for block in &f.blocks {
        for inst in &block.insts {
            match *inst {
                Inst::NewObject { dst, class } if defs[dst.0 as usize] == 1 => {
                    known.insert(dst, class);
                }
                Inst::Copy { dst, src } if defs[dst.0 as usize] == 1 => {
                    copies.push((dst, src));
                }
                _ => {}
            }
        }
    }
    loop {
        let mut progress = false;
        for &(dst, src) in &copies {
            if !known.contains_key(&dst) {
                if let Some(&cls) = known.get(&src) {
                    known.insert(dst, cls);
                    progress = true;
                }
            }
        }
        if !progress {
            break;
        }
    }
    known
}

pub(crate) fn elem_matches_mty(elem: ElemKind, ty: MTy) -> bool {
    match elem {
        ElemKind::Bool => ty == MTy::Bool,
        ElemKind::U8 | ElemKind::I32 => ty == MTy::I32,
        ElemKind::I64 => ty == MTy::I64,
        ElemKind::F32 => ty == MTy::F32,
        ElemKind::F64 => ty == MTy::F64,
        ElemKind::Ref | ElemKind::NullableRef => ty.is_ref(),
    }
}
