//! Devirtualization of interface and virtual calls and interface fields
//! (M5.8, plus exact-class tracking for `NewObject`).

use tsl_diagnostics::map::HashMap;

use crate::{ElemKind, FuncId, Function, ITable, Inst, MTy, Program, Var};

/// Turns calls of interface methods into direct calls and accesses of
/// interface fields into field accesses where every class implementing the
/// interface has the same method, or the field at the same place, and turns
/// `CallVirtual` / `CallIface` / `IfaceGet` / `IfaceSet` on variables with a
/// statically known exact class (from `NewObject`) into direct calls / field
/// accesses.
///
/// Returns whether any instruction was rewritten.
pub fn devirtualize_interfaces(prog: &mut Program) -> bool {
    let mut itable_map: HashMap<(u32, u32), usize> =
        HashMap::with_capacity_and_hasher(prog.itables.len(), Default::default());
    let mut shared: Vec<Option<Shared>> = vec![None; prog.n_ifaces as usize];
    for (i, t) in prog.itables.iter().enumerate() {
        itable_map.insert((t.class, t.iface), i);
        // (Not for an open interface: objects without the itable reach it
        // too.)
        let k = t.iface as usize;
        if prog.ifaces.get(k).is_some_and(|m| m.open) {
            continue;
        }
        match &mut shared[k] {
            Some(s) => s.join(t),
            s => *s = Some(Shared::new(t)),
        }
    }
    let field = |known: Option<&u32>, iface: u32, member: u32, ty: MTy| {
        let (offset, elem) = known
            .and_then(|&cls| itable_map.get(&(cls, iface)))
            .and_then(|&t| prog.itables[t].fields.get(member as usize).copied())
            .or_else(|| {
                *shared[iface as usize]
                    .as_ref()?
                    .fields
                    .get(member as usize)?
            })?;
        (offset != crate::ABSENT_FIELD && elem_matches_mty(elem, ty)).then_some((offset, elem))
    };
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
                        let known = args
                            .first()
                            .and_then(|v| known_class.get(v))
                            .and_then(|&cls| itable_map.get(&(cls, *iface)))
                            .and_then(|&t| prog.itables[t].methods.get(*method as usize).copied())
                            .or_else(|| {
                                let s = shared[*iface as usize].as_ref()?;
                                *s.methods.get(*method as usize)?
                            });
                        if let Some(func) = known {
                            *inst = Inst::Call {
                                dst: *dst,
                                func,
                                args: std::mem::take(args),
                            };
                            changed = true;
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
                        let ty = f.vars[dst.0 as usize];
                        if let Some((offset, elem)) =
                            field(known_class.get(object), *iface, *member, ty)
                        {
                            *inst = Inst::FieldGet {
                                dst: *dst,
                                object: *object,
                                offset,
                                elem,
                                class: crate::NO_CLASS,
                            };
                            changed = true;
                        }
                    }
                    Inst::IfaceSet {
                        object,
                        iface,
                        member,
                        value,
                        ..
                    } => {
                        let ty = f.vars[value.0 as usize];
                        if let Some((offset, elem)) =
                            field(known_class.get(object), *iface, *member, ty)
                        {
                            *inst = Inst::FieldSet {
                                object: *object,
                                offset,
                                value: *value,
                                elem,
                                class: crate::NO_CLASS,
                            };
                            changed = true;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    changed
}

/// What the implementations of an interface agree on.
#[derive(Clone)]
struct Shared {
    /// By field, its place and representation.
    fields: Vec<Option<(u32, ElemKind)>>,
    methods: Vec<Option<FuncId>>,
}

impl Shared {
    fn new(t: &ITable) -> Self {
        Self {
            fields: t.fields.iter().copied().map(Some).collect(),
            methods: t.methods.iter().copied().map(Some).collect(),
        }
    }

    fn join(&mut self, t: &ITable) {
        // (Strings and arrays have no fields.)
        self.fields.truncate(t.fields.len());
        for (s, f) in self.fields.iter_mut().zip(&t.fields) {
            *s = s.filter(|s| s == f);
        }
        self.methods.truncate(t.methods.len());
        for (s, m) in self.methods.iter_mut().zip(&t.methods) {
            *s = s.filter(|s| s == m);
        }
    }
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
