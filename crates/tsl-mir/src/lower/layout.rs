//! Machine types, element kinds and the layouts of objects.

use tsl_diagnostics::map::{HashMap, HashSet};
use tsl_hir as hir;
use tsl_hir::Ty;

use crate::*;

/// Machine type of a HIR type; `None` for types without values.
pub(super) fn mty(ty: Ty) -> Option<MTy> {
    match ty.repr() {
        Ty::F64 => Some(MTy::F64),
        Ty::F32 => Some(MTy::F32),
        Ty::I32 | Ty::U8 => Some(MTy::I32),
        Ty::I64 => Some(MTy::I64),
        Ty::Bool => Some(MTy::Bool),
        Ty::Str => Some(MTy::Str),
        Ty::Void | Ty::Never | Ty::Error => None,
        Ty::Null | Ty::Undefined => Some(MTy::Ref),
        t if t.is_reference() => Some(MTy::Ref),
        t => panic!("no machine type for {t}"),
    }
}

/// Adds to `itables` the rows of arrays without a type (made by the runtime
/// or the host and not yet given one, see [`Inst::ArrayTag`]): for each
/// interface and element representation, the implementation of the array
/// types of that representation when they all share it.
pub(super) fn untyped_array_rows(
    mut itables: Vec<ITable>,
    n_classes: u32,
    array_types: &[crate::ArrayType],
) -> Vec<ITable> {
    let first = n_classes + crate::BUILTIN_ROWS;
    let mut rows: HashMap<(u32, u32), Option<usize>> = HashMap::default();
    for (i, t) in itables.iter().enumerate() {
        let Some(k) = t.class.checked_sub(first) else {
            continue;
        };
        let row = crate::array_row(array_types[k as usize].elem.prim_tag());
        rows.entry((t.iface, row))
            .and_modify(|e| {
                if e.is_some_and(|j| itables[j].methods != t.methods) {
                    *e = None;
                }
            })
            .or_insert(Some(i));
    }
    let mut extra: Vec<ITable> = rows
        .into_iter()
        .filter_map(|((iface, row), i)| {
            let t = &itables[i?];
            Some(ITable {
                class: n_classes + row,
                iface,
                fields: Vec::new(),
                methods: t.methods.clone(),
            })
        })
        .collect();
    extra.sort_by_key(|t| (t.iface, t.class));
    itables.extend(extra);
    itables
}

/// The classes of a program by type, and their subclasses.
pub(super) struct ClassIndex {
    /// The first class of each type.
    by_type: HashMap<Ty, u32>,
    /// The types of the classes that have subclasses.
    extended: HashSet<Ty>,
    /// By class: the classes that extend it.
    children: Vec<Vec<u32>>,
}

impl ClassIndex {
    pub(super) fn new(prog: &hir::Program) -> Self {
        let mut index = Self {
            by_type: HashMap::default(),
            extended: HashSet::default(),
            children: vec![Vec::new(); prog.classes.len()],
        };
        for (i, c) in prog.classes.iter().enumerate() {
            index.by_type.entry(c.ty).or_insert(i as u32);
            if let Some(p) = c.parent {
                index.extended.insert(prog.class(p).ty);
                index.children[p.0 as usize].push(i as u32);
            }
        }
        index
    }

    /// The class whose type is `t`.
    pub(super) fn of_type(&self, t: Ty) -> Option<u32> {
        self.by_type.get(&t).copied()
    }

    fn has_subclass(&self, t: Ty) -> bool {
        self.extended.contains(&t)
    }

    /// Whether `test` holds for all classes that extend class `c`, also
    /// through others.
    pub(super) fn all_subclasses(&self, c: u32, test: &impl Fn(u32) -> bool) -> bool {
        self.children[c as usize]
            .iter()
            .all(|&d| test(d) && self.all_subclasses(d, test))
    }
}

/// Whether an array of elements of type `t` may be an array of a narrower
/// element type (a `Dog[]` used as an `Animal[]`), so that writes to it
/// must be checked ([`Inst::ArrayStoreCheck`]): `t` is a union, an object
/// type or interface, a class with subclasses, or `unknown` / `object`.
pub(super) fn needs_store_check(classes: &ClassIndex, t: Ty) -> bool {
    // (Strings too: an array of string literals, `"a"[]`, may be used as
    // one of `string`.)
    if !t.is_reference() || t.is_nullish() {
        return false;
    }
    match t.kind() {
        hir::TyKind::Array(_)
        | hir::TyKind::ReadonlyArray(_)
        | hir::TyKind::MatchArray(_)
        | hir::TyKind::MatchIndices(_)
        | hir::TyKind::Dict(_)
        | hir::TyKind::Func(..) => false,
        hir::TyKind::Class(_) | hir::TyKind::Ext(..) => classes.has_subclass(t.without_ext()),
        _ => true,
    }
}

pub(super) fn elem_kind(ty: Ty) -> ElemKind {
    match ty.repr() {
        Ty::U8 => ElemKind::U8,
        Ty::Bool => ElemKind::Bool,
        Ty::I32 => ElemKind::I32,
        Ty::F32 => ElemKind::F32,
        Ty::I64 => ElemKind::I64,
        Ty::F64 => ElemKind::F64,
        Ty::Never => ElemKind::U8,
        t if t.is_nullable() || t.is_union() => ElemKind::NullableRef,
        t if t.is_reference() => ElemKind::Ref,
        // (A layout made from a type resolved before all of its parts
        // were known, and then resolved again: never instantiated.)
        Ty::Error => ElemKind::Ref,
        t => panic!("arrays cannot hold {t}"),
    }
}

/// Computes the layout of every class: parent fields first (unchanged),
/// then the class's own fields from the largest to the smallest so that
/// alignment padding is minimal.
pub(super) fn layouts(prog: &hir::Program) -> Vec<ClassLayout> {
    fn layout(prog: &hir::Program, id: usize, memo: &mut Vec<Option<ClassLayout>>) -> ClassLayout {
        if let Some(l) = &memo[id] {
            return l.clone();
        }
        let class = &prog.classes[id];
        let (mut fields, mut size) = match class.parent {
            Some(p) => {
                let pl = layout(prog, p.0 as usize, memo);
                (pl.fields, pl.size)
            }
            None => (Vec::new(), 8),
        };
        let own: Vec<(usize, ElemKind)> = class.fields[fields.len()..]
            .iter()
            .enumerate()
            .map(|(i, f)| (fields.len() + i, elem_kind(f.ty)))
            .collect();
        let mut sorted = own.clone();
        sorted.sort_by_key(|(i, k)| (std::cmp::Reverse(k.size()), *i));
        let mut offsets = vec![0u32; own.len()];
        for (i, k) in &sorted {
            let align = k.size() as u32;
            size = size.div_ceil(align) * align;
            offsets[i - fields.len()] = size;
            size += k.size() as u32;
        }
        for (j, (_, k)) in own.iter().enumerate() {
            fields.push((offsets[j], *k));
        }
        let size = size.div_ceil(8) * 8;
        let ptr_offsets = fields
            .iter()
            .filter(|(_, k)| k.is_ref())
            .map(|(o, _)| *o)
            .collect();
        let l = ClassLayout {
            field_casts: Vec::new(),
            assigned: vec![false; class.fields.len()],
            methods: class
                .vtable
                .iter()
                .enumerate()
                .map(|(slot, f)| {
                    let name = &prog.funcs[f.0 as usize].name;
                    let short = name.rsplit('.').next().unwrap_or(name);
                    (short.to_string(), slot as u32)
                })
                .collect(),
            field_names: class.fields.iter().map(|f| f.name.clone()).collect(),
            name: class.name.clone(),
            kind: class.kind,
            parent: class.parent.map(|p| p.0),
            size,
            fields,
            ptr_offsets,
            vtable: class.vtable.iter().map(|f| FuncId(f.0)).collect(),
        };
        memo[id] = Some(l.clone());
        l
    }
    let mut memo = vec![None; prog.classes.len()];
    (0..prog.classes.len())
        .map(|i| layout(prog, i, &mut memo))
        .collect()
}

pub(super) fn prim_kind(ty: Ty) -> PrimKind {
    match ty.repr() {
        Ty::F64 => PrimKind::F64,
        Ty::F32 => PrimKind::F32,
        Ty::I32 => PrimKind::I32,
        Ty::I64 => PrimKind::I64,
        Ty::U8 => PrimKind::U8,
        Ty::Bool => PrimKind::Bool,
        t => panic!("{t} is not boxed in unions"),
    }
}
