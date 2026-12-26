//! Types as run-time checks and reflection name them.

use std::rc::Rc;

use tsl_diagnostics::map::HashMap;
use tsl_hir as hir;
use tsl_hir::Ty;

use super::layout::{elem_kind, mty, prim_kind, ClassIndex};
use crate::*;

/// The runtime form of a type description.
pub(super) fn type_desc(t: &hir::TypeDesc) -> TypeDesc {
    match t {
        hir::TypeDesc::Unknown => TypeDesc::Unknown,
        hir::TypeDesc::Value(t) if t.repr() == Ty::Str => TypeDesc::Str,
        hir::TypeDesc::Value(t) => TypeDesc::Prim(prim_kind(*t)),
        hir::TypeDesc::StrIn(values) => TypeDesc::StrIn(values.clone()),
        &hir::TypeDesc::OrNullish {
            inner,
            null,
            undefined,
        } => TypeDesc::OrNullish {
            inner,
            null,
            undefined,
        },
        &hir::TypeDesc::Array { elem, elem_ty } => TypeDesc::Array {
            elem,
            kind: elem_kind(elem_ty),
        },
        &hir::TypeDesc::Dict { value, value_ty } => TypeDesc::Dict {
            value,
            kind: elem_kind(value_ty),
        },
        hir::TypeDesc::Union(members) => TypeDesc::Union(members.clone()),
        hir::TypeDesc::Object { class, fields } => TypeDesc::Object {
            class: class.0,
            fields: fields.clone(),
        },
        hir::TypeDesc::Other { name, why } => TypeDesc::Other {
            name: name.clone(),
            why: why.clone(),
        },
    }
}

/// The checked conversion from `any` to `t`, if supported (`casts` the
/// program's, where a recursive type's array target goes).
pub(super) fn cast_target_of(prog: &hir::Program, t: Ty, casts: &mut Casts) -> Option<CastTarget> {
    cast_target_in(prog, t, &mut Vec::new(), casts)
}

/// [`cast_target_of`]; `seen` the array and dictionary types being
/// converted, each with the slot of `casts` its target takes once one of
/// its elements is of it (a recursive type, `type R = (T | R)[]`: the
/// element's target refers to it, [`CastTarget::Rec`]).
fn cast_target_in(
    prog: &hir::Program,
    t: Ty,
    seen: &mut Vec<(Ty, Option<u32>)>,
    casts: &mut Casts,
) -> Option<CastTarget> {
    // (An array or dictionary type: its target built with its element's,
    // `wrap` making it of that one.)
    fn nested(
        prog: &hir::Program,
        t: Ty,
        elem: Ty,
        seen: &mut Vec<(Ty, Option<u32>)>,
        casts: &mut Casts,
        wrap: fn(Option<Box<CastTarget>>) -> CastTarget,
    ) -> Option<CastTarget> {
        if elem.is_dynamic() {
            return Some(wrap(None));
        }
        if let Some(i) = seen.iter().position(|s| s.0 == t) {
            let slot = match seen[i].1 {
                Some(slot) => slot,
                None => {
                    let slot = casts.placeholder();
                    seen[i].1 = Some(slot);
                    slot
                }
            };
            return Some(CastTarget::Rec(slot));
        }
        seen.push((t, None));
        let inner = cast_target_in(prog, elem, seen, casts);
        let (_, slot) = seen.pop().expect("pushed");
        let target = wrap(Some(Box::new(inner?)));
        if let Some(slot) = slot {
            casts.set(slot, target.clone());
        }
        Some(target)
    }
    // (`C & { p?: T }` is a `C`: its extra properties are checked when
    // read.)
    let t = t.without_ext();
    // String literal types are checked by value (other literals by type).
    if let hir::TyKind::Literal(Ty::Str, values) = t.kind() {
        return Some(CastTarget::StrIn(
            values
                .into_iter()
                .filter_map(|v| match v {
                    hir::Lit::Str(s) => Some(s),
                    _ => None,
                })
                .collect(),
        ));
    }
    let t = t.flat();
    // (`null | undefined`, of `x === null || x === undefined`: either.)
    if t.is_union() && (t.non_null().is_union() || t.non_null() == Ty::Never) {
        let members = t
            .members()
            .into_iter()
            .map(|m| cast_target_in(prog, m, seen, casts))
            .collect::<Option<Vec<_>>>()?;
        return Some(CastTarget::Union(members));
    }
    let exact = t;
    let t = t.widened();
    Some(match t {
        Ty::Str => CastTarget::Str,
        Ty::Null => CastTarget::Null,
        Ty::Undefined => CastTarget::Undefined,
        t if t.is_dynamic() => return None,
        t if t.is_numeric() || t == Ty::Bool => CastTarget::Prim(prim_kind(t)),
        t if !t.is_reference() => return None,
        t if t.is_nullable() => {
            let inner = exact.non_null();
            if inner.is_union() {
                return None;
            }
            CastTarget::OrNullish {
                inner: Box::new(cast_target_in(prog, inner, seen, casts)?),
                null: t.members().contains(&Ty::Null),
                undefined: t.members().contains(&Ty::Undefined),
            }
        }
        t if t.tuple_array().is_some() => {
            return cast_target_in(prog, t.tuple_array().expect("tuple"), seen, casts);
        }
        // A tuple stored as an object: an array converts into one.
        t if t.tuple_fields().is_some() => {
            let class = prog.classes.iter().position(|c| {
                c.kind == hir::ClassKind::Tuple
                    && Ty::object(c.fields.iter().map(|f| (f.name.clone(), f.ty)).collect()) == t
            })? as u32;
            let elems = t
                .tuple_fields()
                .expect("tuple")
                .into_iter()
                .map(|e| {
                    if e.is_dynamic() {
                        Some(None)
                    } else {
                        cast_target_in(prog, e, seen, casts).map(Some)
                    }
                })
                .collect::<Option<Vec<_>>>()?;
            CastTarget::Tuple { class, elems }
        }
        // A function: a closure of the same calling convention.
        t if t.signature().is_some() => {
            let (ps, r) = t.signature().expect("function");
            CastTarget::Func {
                params: ps.iter().map(|&p| mty(p)).collect::<Option<Vec<_>>>()?,
                ret: mty(r),
                name: t.to_string(),
            }
        }
        t if t.is_structural() => CastTarget::Iface(
            prog.ifaces.iter().position(|i| i.ty == t)? as u32,
            t.to_string(),
        ),
        t if t.elem().is_some() => {
            let e = t.elem().expect("element");
            return nested(prog, t, e, seen, casts, CastTarget::Array);
        }
        t if t.dict_value().is_some() => {
            let v = t.dict_value().expect("dictionary");
            return nested(prog, t, v, seen, casts, CastTarget::Dict);
        }
        t => CastTarget::Class(casts.classes.of_type(t)?),
    })
}

/// How an `any` value reaches a parameter or field of type `t`.
pub(super) fn dyn_param(prog: &hir::Program, t: Ty, casts: &mut Casts) -> DynParam {
    if t.is_dynamic() {
        return DynParam::Any;
    }
    match cast_slot(prog, t, casts) {
        Some(c) => DynParam::Cast(c),
        None => DynParam::Unsupported,
    }
}

/// How a value of type `t` becomes `any`.
fn dyn_ret(t: Ty) -> DynRet {
    match t {
        t if t.is_numeric() || t.repr() == Ty::Bool => DynRet::Prim(prim_kind(t)),
        t if !t.is_reference() => DynRet::Void,
        _ => DynRet::Ref,
    }
}

/// Interface `i`'s members by name (see [`crate::IfaceMeta`]).
pub(super) fn iface_meta(
    prog: &hir::Program,
    i: &hir::Iface,
    casts: &mut Casts,
) -> crate::IfaceMeta {
    crate::IfaceMeta {
        fields: i
            .fields
            .iter()
            .enumerate()
            .map(|(k, f)| crate::IfaceFieldMeta {
                name: f.name.clone(),
                cast: dyn_param(prog, f.ty, casts),
                boxed: dyn_ret(f.ty),
                classes: i.field_classes.get(k).cloned().flatten(),
                adapter: i.field_adapters.get(k).copied().flatten().map(|f| f.0),
            })
            .collect(),
        methods: i
            .methods
            .iter()
            .zip(&i.method_sigs)
            .enumerate()
            .map(|(k, (n, (ps, r, rest)))| crate::IfaceMethodMeta {
                classes: i.getter_classes.get(k).cloned().flatten(),
                adapter: i.getter_adapters.get(k).copied().flatten().map(|f| f.0),
                name: n.clone(),
                params: ps.iter().map(|&p| dyn_ret(p)).collect(),
                rest: *rest,
                ret: (*r != Ty::Void).then(|| dyn_param(prog, *r, casts)),
            })
            .collect(),
        open: i.open,
    }
}

/// The slot of the cast target of type `t`, if it has one.
pub(super) fn cast_slot(prog: &hir::Program, t: Ty, casts: &mut Casts) -> Option<u32> {
    if let Some(&slot) = casts.of_type.get(&t) {
        return slot;
    }
    let slot = cast_target_of(prog, t, casts).map(|c| intern_cast(casts, c));
    casts.of_type.insert(t, slot);
    slot
}

pub(super) fn intern_cast(casts: &mut Casts, c: CastTarget) -> u32 {
    match casts.first.get(&c) {
        Some(&i) => i,
        None => {
            let i = casts.list.len() as u32;
            casts.first.insert(c.clone(), i);
            casts.list.push(c);
            i
        }
    }
}

/// The program's cast targets, with the first place of each.
pub(super) struct Casts {
    pub(super) list: Vec<CastTarget>,
    first: HashMap<CastTarget, u32>,
    /// By type, what [`cast_slot`] found.
    of_type: HashMap<Ty, Option<u32>>,
    classes: Rc<ClassIndex>,
}

impl Casts {
    pub(super) fn new(classes: Rc<ClassIndex>) -> Self {
        Self {
            list: Vec::new(),
            first: HashMap::default(),
            of_type: HashMap::default(),
            classes,
        }
    }

    /// A slot for a target made later (see [`Casts::set`]).
    fn placeholder(&mut self) -> u32 {
        let i = self.list.len() as u32;
        self.first.entry(CastTarget::Undefined).or_insert(i);
        self.list.push(CastTarget::Undefined);
        i
    }

    fn set(&mut self, slot: u32, target: CastTarget) {
        let old = std::mem::replace(&mut self.list[slot as usize], target.clone());
        if self.first.get(&old) == Some(&slot) {
            match self.list.iter().position(|x| *x == old) {
                Some(i) => self.first.insert(old, i as u32),
                None => self.first.remove(&old),
            };
        }
        let e = self.first.entry(target).or_insert(slot);
        *e = (*e).min(slot);
    }
}
