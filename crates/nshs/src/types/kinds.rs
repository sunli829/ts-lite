//! Tells at once that a type does not convert to another, as a string to an
//! array, or an object to a type with a property it has not. (Whether it does
//! takes a trial conversion, see [`Checker::can_coerce_to`], costing the most
//! where it fails.)

use std::rc::Rc;

use crate::{
    diagnostics::{
        map::{HashMap, HashSet},
        names::{MemberName, CALL_MEMBER},
    },
    hir::{Ty, TyKind},
    types::{class::ResolveState, iface::Members, Checker},
};

/// A set of kinds of values.
pub(crate) type Kinds = u16;

const NUMBER: Kinds = 1 << 0;
const BOOL: Kinds = 1 << 1;
const STR: Kinds = 1 << 2;
const UNDEFINED: Kinds = 1 << 3;
const NULL: Kinds = 1 << 4;
const ARRAY: Kinds = 1 << 5;
const FUNCTION: Kinds = 1 << 6;
/// An instance of a class.
const INSTANCE: Kinds = 1 << 7;
/// A type told by its members, a dictionary or `object`.
const OBJECT: Kinds = 1 << 8;

/// By kind of value, those of the types it may convert to.
const CONVERTS: [(Kinds, Kinds); 9] = [
    (NUMBER, NUMBER | OBJECT),
    (BOOL, BOOL | OBJECT),
    (STR, STR | OBJECT),
    (UNDEFINED, UNDEFINED),
    (NULL, NULL),
    (ARRAY, ARRAY | OBJECT),
    (FUNCTION, FUNCTION | OBJECT),
    // (An object may be called as a function, and a tuple be an array.)
    (INSTANCE, INSTANCE | FUNCTION | OBJECT),
    (OBJECT, OBJECT | INSTANCE | FUNCTION | ARRAY),
];

/// The kinds of the values of `ty`; `None` when it may have any, or
/// converts by other rules (`any`, `never`, `void`).
fn kinds_of(ty: Ty) -> Option<Kinds> {
    let mut all = 0;
    for m in ty.flat().members() {
        all |= match m.kind() {
            TyKind::F64 | TyKind::F32 | TyKind::I32 | TyKind::I64 | TyKind::U8 => NUMBER,
            TyKind::Bool => BOOL,
            TyKind::Str => STR,
            TyKind::Undefined => UNDEFINED,
            TyKind::Null => NULL,
            TyKind::Array(_)
            | TyKind::ReadonlyArray(_)
            | TyKind::MatchArray(_)
            | TyKind::MatchGroups
            | TyKind::MatchIndices(_)
            | TyKind::TemplateStrings => ARRAY,
            TyKind::Ext(base, _) if base.elem().is_some() => ARRAY,
            TyKind::Func(..) => FUNCTION,
            TyKind::Class(_) => INSTANCE,
            TyKind::Interface(_)
            | TyKind::Object(..)
            | TyKind::Dict(_)
            | TyKind::Ext(..)
            | TyKind::AnyObject
            | TyKind::AnyFunction => OBJECT,
            TyKind::Literal(base, _) => kinds_of(*base)?,
            TyKind::Union(_) => return None,
            TyKind::Void | TyKind::Never | TyKind::Error | TyKind::Unknown | TyKind::Any => {
                return None;
            }
        };
    }
    Some(all)
}

/// The members of an object type, by name.
pub(crate) struct Shape {
    /// Their types: those of the fields that only are read.
    all: HashMap<String, Option<Ty>>,
    /// Those a value must have to convert to it.
    required: Vec<String>,
}

/// Types by the members they have (see [`Checker::by_members`]).
#[derive(Default)]
pub(crate) struct ByMembers {
    /// By name, the indices of the types with such a member.
    with: HashMap<String, Vec<usize>>,
    /// Of the types whose members do not tell.
    others: Vec<usize>,
}

/// How deep types are compared.
const DEPTH: u32 = 3;

/// The names under which values of a type with members `m` have
/// properties: fields (an object literal's getter `get#n#fn` as `n`),
/// methods, and accessors (as their properties).
fn member_names(m: &Members) -> HashSet<String> {
    let mut out = HashSet::default();
    for (n, _, _) in &m.fields {
        if let Some(p) = n.getter_of().and_then(MemberName::method_of) {
            out.insert(p.to_string());
        }
        out.insert(n.clone());
    }
    for (n, _, _) in &m.methods {
        if let Some(p) = n.accessor_of() {
            out.insert(p.to_string());
        }
        out.insert(n.clone());
    }
    out
}

/// The properties a value must have to convert to a type with members
/// `m` (see [`member_names`]): those that cannot be `undefined`, and the
/// methods.
fn required_names(m: &Members) -> Vec<String> {
    let optional = |t: Ty| t.has_member(Ty::Undefined) || matches!(t, Ty::Unknown | Ty::Any);
    let mut out: Vec<String> = m
        .fields
        .iter()
        .filter(|f| !optional(f.1))
        .map(|f| f.0.clone())
        .collect();
    for (n, ps, r) in &m.methods {
        let required = match (n.getter_of(), n.setter_of()) {
            (Some(p), _) => (!optional(*r)).then_some(p),
            (_, Some(p)) => ps.first().is_none_or(|&t| !optional(t)).then_some(p),
            _ => Some(n.as_str()),
        };
        out.extend(required.map(str::to_string));
    }
    out
}

impl Checker<'_> {
    /// Whether no value of type `from` converts to `to`, as far as the kinds
    /// of the values, their literals and the names of their members tell.
    pub(crate) fn never_converts(&mut self, from: Ty, to: Ty) -> bool {
        // (Except as a promise. What functions return is checked where it is
        // called.)
        if from == Ty::Unknown {
            return self.kinds(to).is_some_and(|k| k & INSTANCE == 0);
        }
        self.never_converts_(from, to, DEPTH)
    }

    fn never_converts_(&mut self, from: Ty, to: Ty, depth: u32) -> bool {
        if from == to || depth == 0 {
            return false;
        }
        let (Some(of), Some(into)) = (self.kinds(from), self.kinds(to)) else {
            return false;
        };
        let mut kinds = CONVERTS.iter().filter(|(kind, _)| of & kind != 0);
        if kinds.any(|(_, converts)| into & converts == 0) {
            return true;
        }
        let to = to.flat().members();
        let mut from = from.flat().members().into_iter();
        from.any(|f| to.iter().all(|&t| self.member_never_converts(f, t, depth)))
    }

    /// [`Checker::never_converts`], for types that are no unions.
    fn member_never_converts(&mut self, from: Ty, to: Ty, depth: u32) -> bool {
        if from == to {
            return false;
        }
        let (Some(of), Some(into)) = (self.kinds(from), self.kinds(to)) else {
            return false;
        };
        let converts = CONVERTS.iter().find(|(kind, _)| *kind == of);
        if converts.is_some_and(|(_, converts)| into & converts == 0) {
            return true;
        }
        let depth = depth - 1;
        match (of, into) {
            (NUMBER | BOOL | STR, _) if of == into => match (from.kind(), to.kind()) {
                (TyKind::Literal(_, has), TyKind::Literal(_, takes)) => {
                    has.iter().any(|v| !takes.contains(v))
                }
                (_, TyKind::Literal(..)) => true,
                _ => false,
            },
            (ARRAY, ARRAY) => (from.elem().zip(to.elem()))
                .is_some_and(|(from, to)| self.never_converts_(from, to, depth)),
            (FUNCTION, FUNCTION) => (from.signature().zip(to.signature()))
                .is_some_and(|((_, from), (_, to))| self.never_converts_(from, to, depth)),
            (OBJECT, OBJECT) => self.lacks_members(from, to, depth),
            (OBJECT, FUNCTION) => {
                let shape = self.shape(from);
                shape.is_some_and(|s| !s.all.contains_key(CALL_MEMBER))
            }
            _ => false,
        }
    }

    /// Whether objects of type `from` lack a member that `to` requires, or
    /// have it of a type that does not convert.
    fn lacks_members(&mut self, from: Ty, to: Ty, depth: u32) -> bool {
        // (A tuple has the members of arrays too, and what extends a class is
        // an instance.)
        let class_base = |i: usize| self.ifaces[i].class_base.is_some();
        if from.is_tuple() && !to.is_tuple() || self.iface_index(from).is_some_and(class_base) {
            return false;
        }
        let (Some(has), Some(wanted)) = (self.shape(from), self.shape(to)) else {
            return false;
        };
        wanted.required.iter().any(|name| match has.all.get(name) {
            None => true,
            Some(None) => false,
            Some(Some(from)) => (wanted.all.get(name).copied().flatten())
                .is_some_and(|to| self.never_converts_(*from, to, depth)),
        })
    }

    /// For finding those of `types` that may convert to others.
    pub(crate) fn by_members(&mut self, types: &[Ty]) -> ByMembers {
        let mut out = ByMembers::default();
        for (i, &ty) in types.iter().enumerate() {
            match self.told_by_members(ty) {
                Some(shape) => {
                    for name in shape.all.keys() {
                        let with = out.with.entry(name.clone()).or_default();
                        with.push(i);
                    }
                }
                None => out.others.push(i),
            }
        }
        out
    }

    /// The indices of those of the types `of` was made from that may convert
    /// to `to`, in order; `None` when its members do not tell (any may).
    pub(crate) fn may_convert_to(&mut self, of: &ByMembers, to: Ty) -> Option<Vec<usize>> {
        let shape = self.told_by_members(to)?;
        let with = shape.required.iter().map(|name| of.with.get(name));
        // (Those with the required member the fewest have.)
        let with = with.min_by_key(|with| with.map_or(0, Vec::len))?;
        let mut out: Vec<usize> = with.into_iter().flatten().copied().collect();
        out.extend(&of.others);
        out.sort_unstable();
        Some(out)
    }

    /// The members of `ty` if its values are objects which, without a member
    /// that another such type requires, never convert to it (see
    /// [`Checker::lacks_members`]).
    fn told_by_members(&mut self, ty: Ty) -> Option<Rc<Shape>> {
        let class_base = |i: usize| self.ifaces[i].class_base.is_some();
        if self.verify_kinds || ty.is_tuple() || self.iface_index(ty).is_some_and(class_base) {
            return None;
        }
        if self.kinds(ty) != Some(OBJECT) {
            return None;
        }
        self.shape(ty)
    }

    /// The members of `ty`, if it is told by them.
    fn shape(&mut self, ty: Ty) -> Option<Rc<Shape>> {
        if let Some(shape) = self.shapes.get(&ty) {
            return Some(shape.clone());
        }
        let resolved = match self.iface_index(ty) {
            Some(i) => self.ifaces[i].state == ResolveState::Done,
            None => matches!(ty.kind(), TyKind::Object(..)),
        };
        let members = resolved.then(|| self.members_of(ty)).flatten()?;
        let mut all: HashMap<String, Option<Ty>> = (member_names(&members).into_iter())
            .chain(members.generic.iter().map(|g| g.0.clone()))
            .map(|name| (name, None))
            .collect();
        all.extend(members.fields.iter().map(|f| (f.0.clone(), Some(f.1))));
        let required = required_names(&members);
        let shape = Rc::new(Shape { all, required });
        self.shapes.insert(ty, shape.clone());
        Some(shape)
    }

    fn kinds(&mut self, ty: Ty) -> Option<Kinds> {
        if let Some(&kinds) = self.kinds.get(&ty) {
            return kinds;
        }
        let kinds = kinds_of(ty);
        // (A recursive alias may not be complete yet.)
        if ty.flat() == ty {
            self.kinds.insert(ty, kinds);
        }
        kinds
    }
}
