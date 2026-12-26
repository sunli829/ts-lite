//! Lowering from typed HIR to MIR.

use tsl_diagnostics::map::{HashMap, HashSet};

use tsl_diagnostics::{FileId, SourceMap, Span};
use tsl_hir::{self as hir, ExprKind, LabelId, Place, Ty};

use crate::*;

/// Machine type of a HIR type; `None` for types without values.
fn mty(ty: Ty) -> Option<MTy> {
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
fn untyped_array_rows(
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

/// Whether an array of elements of type `t` may be an array of a narrower
/// element type (a `Dog[]` used as an `Animal[]`), so that writes to it
/// must be checked ([`Inst::ArrayStoreCheck`]): `t` is a union, an object
/// type or interface, a class with subclasses, or `unknown` / `object`.
fn needs_store_check(prog: &hir::Program, t: Ty) -> bool {
    tsl_diagnostics::timing::part("lower: needs_store_check", || needs_store_check_(prog, t))
}

fn needs_store_check_(prog: &hir::Program, t: Ty) -> bool {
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
        hir::TyKind::Class(_) | hir::TyKind::Ext(..) => {
            let base = t.without_ext();
            prog.classes.iter().any(|c| {
                c.parent
                    .is_some_and(|p| prog.classes[p.0 as usize].ty == base)
            })
        }
        _ => true,
    }
}

fn elem_kind(ty: Ty) -> ElemKind {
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
fn layouts(prog: &hir::Program) -> Vec<ClassLayout> {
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

fn prim_kind(ty: Ty) -> PrimKind {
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

/// A place whose sub-expressions have been evaluated.
enum PlaceRef {
    Local(Var),
    Global(u32, MTy),
    /// (`key` names the place in the `TypeError` when `object` is `null`
    /// or `undefined`; the same for the others.)
    Field {
        object: Var,
        /// Class and field index.
        field: (u32, u32),
        key: NullKey,
        offset: u32,
        elem: ElemKind,
        ty: MTy,
    },
    /// A variable stored in a box.
    Boxed {
        boxed: Var,
        ty: MTy,
    },
    /// A mutable inline capture slot of the current closure (`Var(0)`).
    CaptureSlot {
        index: u32,
        ty: MTy,
    },
    IfaceField {
        object: Var,
        key: NullKey,
        iface: u32,
        member: u32,
        ty: MTy,
    },
    Elem {
        array: Var,
        key: NullKey,
        index: Var,
        elem: ElemKind,
        ty: MTy,
        /// The array type of the site, when writes must be checked (see
        /// [`Inst::ArrayStoreCheck`]).
        check: Option<u32>,
        /// The array type of the site.
        site: u32,
    },
}

impl PlaceRef {
    /// The object a read or write of the place dereferences, and how its
    /// message names the place.
    fn deref(&self) -> Option<(Var, NullKey)> {
        match *self {
            PlaceRef::Field { object, key, .. } | PlaceRef::IfaceField { object, key, .. } => {
                Some((object, key))
            }
            PlaceRef::Elem { array, key, .. } => Some((array, key)),
            PlaceRef::Local(_)
            | PlaceRef::Global(..)
            | PlaceRef::Boxed { .. }
            | PlaceRef::CaptureSlot { .. } => None,
        }
    }
}

fn span_to_loc(sources: Option<&SourceMap>, span: Span) -> SourceLoc {
    let Some(sm) = sources else {
        return SourceLoc::NONE;
    };
    if span.start == 0 && span.end == 0 {
        return SourceLoc::NONE;
    }
    let idx = span.file.0 as usize;
    // (Larger file numbers cannot be packed, or mean inlined locations.)
    if idx >= sm.len() || span.file.0 >= SourceLoc::INLINED {
        return SourceLoc::NONE;
    }
    let (line0, _) = sm.file(span.file).line_col(span.start);
    SourceLoc {
        file: span.file.0,
        line: (line0 + 1) as u32,
    }
}

/// Lowers a type-checked program. The program must not contain errors.
pub fn lower_program(prog: &hir::Program) -> Program {
    lower_program_with_sources(prog, None)
}

/// Lowers a type-checked program, resolving spans against `sources` to
/// populate per-instruction source locations for runtime stack traces.
pub fn lower_program_with_sources(prog: &hir::Program, sources: Option<&SourceMap>) -> Program {
    use tsl_diagnostics::timing::part;
    let mut strings = Strings::default();
    let mut classes = part("lower: layouts", || layouts(prog));
    part("lower: field casts", || {
        for (c, l) in classes.iter_mut().enumerate() {
            l.field_casts = prog.classes[c]
                .fields
                .iter()
                .map(|f| dyn_param(prog, f.ty, &mut strings.casts))
                .collect();
        }
    });
    let mut funcs: Vec<Function> = part("lower: functions", || {
        prog.funcs
            .iter()
            .map(|f| FnBuilder::new(prog, &classes, &mut strings, sources, f).build(f))
            .collect()
    });
    for c in 0..classes.len() {
        let mut of = Some(c as u32);
        while let Some(k) = of {
            for i in 0..classes[c].assigned.len() {
                classes[c].assigned[i] |= strings.assigned.contains(&(k, i as u32));
            }
            of = classes[k as usize].parent;
        }
    }
    // (Closures of functions with a rest parameter: reflective calls pass
    // the arguments from its position on as its array.)
    strings
        .rest_funcs
        .extend(prog.rest_methods.iter().map(|f| f.0));
    for f in std::mem::take(&mut strings.rest_funcs) {
        if let Some(func) = funcs.get_mut(f as usize) {
            func.dyn_sig.rest = true;
        }
    }
    for (f, t) in std::mem::take(&mut strings.closure_types) {
        if let Some(func) = funcs.get_mut(f as usize) {
            if !func.dyn_sig.types.contains(&t) {
                func.dyn_sig.types.push(t);
            }
        }
    }
    let source_files = match sources {
        Some(sm) => (0..sm.len())
            .map(|i| sm.file(FileId(i as u32)).name.clone())
            .collect(),
        None => Vec::new(),
    };
    let itables = prog
        .itables
        .iter()
        .map(|t| match t.class {
            hir::Implementor::Class(class) => ITable {
                class: class.0,
                iface: t.iface.0,
                fields: t
                    .fields
                    .iter()
                    .map(|&f| match f {
                        hir::ABSENT_FIELD => (crate::ABSENT_FIELD, ElemKind::F64),
                        f => classes[class.0 as usize].fields[f as usize],
                    })
                    .collect(),
                methods: t.methods.iter().map(|f| FuncId(f.0)).collect(),
            },
            hir::Implementor::Builtin(ty) => ITable {
                class: classes.len() as u32
                    + match ty.elem() {
                        Some(_) => crate::BUILTIN_ROWS + strings.array_type(ty),
                        None => crate::STR_ROW,
                    },
                iface: t.iface.0,
                fields: Vec::new(),
                methods: t.methods.iter().map(|f| FuncId(f.0)).collect(),
            },
        })
        .collect();
    let itables = part("lower: untyped array rows", || {
        untyped_array_rows(itables, classes.len() as u32, &strings.array_types)
    });
    part("lower: array checks", || strings.array_checks(prog));
    let ifaces = part("lower: interfaces", || {
        prog.ifaces
            .iter()
            .map(|i| iface_meta(prog, i, &mut strings.casts))
            .collect()
    });
    let errors = prog.errors.and_then(|e| {
        let base = &prog.classes[e.error.0 as usize];
        let offset = |name: &str| {
            let i = base.fields.iter().position(|f| f.name == name)?;
            Some(classes[e.error.0 as usize].fields[i].0)
        };
        Some(ErrorInfo {
            error: e.error.0,
            type_error: e.type_error.0,
            range_error: e.range_error.0,
            syntax_error: e.syntax_error.0,
            name_offset: offset("name")?,
            message_offset: offset("message")?,
            stack_offset: offset("stack")?,
        })
    });
    Program {
        funcs,
        errors,
        classes,
        n_ifaces: prog.ifaces.len() as u32,
        itables,
        ifaces,
        array_types: std::mem::take(&mut strings.array_types),
        globals: prog
            .globals
            .iter()
            .map(|g| mty(g.ty).unwrap_or(MTy::I32))
            .collect(),
        casts: std::mem::take(&mut strings.casts).list,
        types: prog.types.iter().map(type_desc).collect(),
        n_ics: strings.n_ics,
        key_lists: std::mem::take(&mut strings.key_lists),
        source_files,
        inline_locs: Vec::new(),
        strings: strings.list,
        init: FuncId(prog.init.0),
        hosts: prog
            .hosts
            .iter()
            .map(|h| {
                let mut params: Vec<MTy> = h.params.iter().filter_map(|&t| mty(t)).collect();
                let mut ret = mty(h.ret);
                // An async host function is called with the callbacks that
                // settle its promise, and returns nothing.
                if h.kind == hir::HostKind::AsyncFunction {
                    params.extend([MTy::Ref, MTy::Ref]);
                    ret = None;
                }
                HostSig {
                    name: h.name.clone(),
                    params,
                    ret,
                }
            })
            .collect(),
    }
}

/// The runtime form of a type description.
fn type_desc(t: &hir::TypeDesc) -> TypeDesc {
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
fn cast_target_of(prog: &hir::Program, t: Ty, casts: &mut Casts) -> Option<CastTarget> {
    tsl_diagnostics::timing::part("lower: cast_target_of", || {
        cast_target_in(prog, t, &mut Vec::new(), casts)
    })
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
        t => CastTarget::Class(casts.class(prog, t)?),
    })
}

/// How an `any` value reaches a parameter or field of type `t`.
fn dyn_param(prog: &hir::Program, t: Ty, casts: &mut Casts) -> DynParam {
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
fn iface_meta(prog: &hir::Program, i: &hir::Iface, casts: &mut Casts) -> crate::IfaceMeta {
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
fn cast_slot(prog: &hir::Program, t: Ty, casts: &mut Casts) -> Option<u32> {
    if let Some(&slot) = casts.of_type.get(&t) {
        return slot;
    }
    let slot = cast_target_of(prog, t, casts).map(|c| intern_cast(casts, c));
    casts.of_type.insert(t, slot);
    slot
}

fn intern_cast(casts: &mut Casts, c: CastTarget) -> u32 {
    tsl_diagnostics::timing::part("lower: intern_cast", || intern_cast_(casts, c))
}

fn intern_cast_(casts: &mut Casts, c: CastTarget) -> u32 {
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
#[derive(Default)]
struct Casts {
    list: Vec<CastTarget>,
    first: HashMap<CastTarget, u32>,
    /// By type, what [`cast_slot`] found.
    of_type: HashMap<Ty, Option<u32>>,
    /// The classes by their types (the first of each), once asked for.
    classes: HashMap<Ty, u32>,
}

impl Casts {
    /// The class whose type is `t`.
    fn class(&mut self, prog: &hir::Program, t: Ty) -> Option<u32> {
        if self.classes.is_empty() {
            for (i, c) in prog.classes.iter().enumerate() {
                self.classes.entry(c.ty).or_insert(i as u32);
            }
        }
        self.classes.get(&t).copied()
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

#[derive(Default)]
struct Strings {
    /// Functions of closures whose type has a rest parameter.
    rest_funcs: Vec<u32>,
    /// Functions of closures, and the closures' types ([`Self::fn_types`]).
    closure_types: Vec<(u32, u32)>,
    /// The index of each function type of a closure or a type test.
    fn_types: HashMap<Ty, u32>,
    list: Vec<String>,
    index: HashMap<String, u32>,
    /// Targets of checked casts (shared by all functions too).
    casts: Casts,
    /// Inline cache sites allocated so far.
    n_ics: u32,
    /// See [`ClassLayout::assigned`], by class and field.
    assigned: HashSet<(u32, u32)>,
    /// Property names of dynamic object literals.
    key_lists: Vec<Vec<StrId>>,
    /// See [`Program::array_types`], by element type (or tuple type, for
    /// tuples stored as arrays whose elements have different types).
    array_types: Vec<crate::ArrayType>,
    array_index: HashMap<Ty, u32>,
    tuple_index: HashMap<Ty, u32>,
    /// By array type: its element type, or its tuple type.
    array_tys: Vec<Ty>,
}

impl Strings {
    /// The index of function type `t` (see [`TypeTest::FnType`]).
    fn fn_type(&mut self, t: Ty) -> u32 {
        let next = self.fn_types.len() as u32;
        *self.fn_types.entry(t).or_insert(next)
    }

    /// The index of array type `arr` in [`Program::array_types`] (a
    /// `readonly` array has the type of the array it views).
    fn array_type(&mut self, arr: Ty) -> u32 {
        let elem = arr.elem().expect("array type");
        if let Some(&i) = self.array_index.get(&elem) {
            return i;
        }
        let i = self.array_types.len() as u32;
        // (Also a literal type of several values, `"a" | "b"`.)
        let name = if elem.is_union() || elem.literals().is_some_and(|(_, v)| v.len() > 1) {
            format!("({elem})[]")
        } else {
            format!("{elem}[]")
        };
        self.array_types.push(crate::ArrayType {
            name,
            elem: elem_kind(elem),
            check: None,
            index_checks: Vec::new(),
        });
        self.array_tys.push(elem);
        self.array_index.insert(elem, i);
        i
    }

    /// The array type of the values of `t`: an array type, or a tuple type
    /// stored as an array (see [`Ty::tuple_array`]), which has a type of
    /// its own when its elements have different types (to check writes
    /// to each through an array of their union, see
    /// [`Inst::ArrayStoreCheck`]).
    fn array_type_of(&mut self, t: Ty) -> u32 {
        let Some(arr) = t.tuple_array() else {
            return self.array_type(t);
        };
        let elems = t.tuple_fields().expect("tuple");
        if elems.iter().all(|&e| e == elems[0]) {
            return self.array_type(Ty::array(elems[0]));
        }
        if let Some(&i) = self.tuple_index.get(&t) {
            return i;
        }
        let i = self.array_types.len() as u32;
        self.array_types.push(crate::ArrayType {
            name: format!(
                "[{}]",
                elems
                    .iter()
                    .map(|e| e.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            elem: elem_kind(arr.elem().expect("array type")),
            check: None,
            index_checks: Vec::new(),
        });
        self.array_tys.push(t);
        self.tuple_index.insert(t, i);
        i
    }

    /// Sets the checks of writes to arrays of each type through sites of
    /// another type (see [`crate::ArrayType::check`]).
    fn array_checks(&mut self, prog: &hir::Program) {
        let check = |casts: &mut Casts, t: Ty| {
            if !t.is_reference() || t.is_dynamic() {
                return None;
            }
            cast_slot(prog, t, casts)
        };
        for i in 0..self.array_types.len() {
            let t = self.array_tys[i];
            // (An array of tuples has the tuple as `t` too: its elements'.)
            let tuple = self.tuple_index.get(&t) == Some(&(i as u32));
            let (elem, index) = match t.tuple_fields().filter(|_| tuple) {
                Some(elems) => (
                    Ty::union(elems.iter().copied()),
                    elems.iter().map(|&e| check(&mut self.casts, e)).collect(),
                ),
                None => (t, Vec::new()),
            };
            self.array_types[i].check = check(&mut self.casts, elem);
            self.array_types[i].index_checks = index;
        }
    }

    fn intern(&mut self, s: &str) -> StrId {
        if let Some(&i) = self.index.get(s) {
            return StrId(i);
        }
        let i = self.list.len() as u32;
        self.list.push(s.to_string());
        self.index.insert(s.to_string(), i);
        StrId(i)
    }
}

struct PartialBlock {
    insts: Vec<Inst>,
    locs: Vec<SourceLoc>,
    term: Option<Terminator>,
    term_loc: SourceLoc,
    handler: Option<(BlockId, Var)>,
}

/// An enclosing `finally` block: its statements and the depth of the
/// handler stack outside its `try`.
#[derive(Clone)]
struct Finally {
    stmts: Vec<hir::Stmt>,
    handler_depth: usize,
}

struct FnBuilder<'a> {
    classes: &'a [ClassLayout],
    strings: &'a mut Strings,
    vars: Vec<MTy>,
    blocks: Vec<PartialBlock>,
    cur: BlockId,
    locals: Vec<Var>,
    /// See [`Function::non_null`].
    non_null: Vec<bool>,
    /// Whether the function is a class's constructor.
    ctor: bool,
    /// Which locals live in a box (`locals[i]` is then the box).
    boxed: Vec<bool>,
    /// Boxed parameters: (value variable, box variable).
    boxed_params: Vec<(Var, Var, bool)>,
    /// `label -> (break target, continue target, finally depth)`.
    jumps: HashMap<LabelId, (BlockId, Option<BlockId>, usize)>,
    /// Active exception handlers, innermost last.
    handlers: Vec<(BlockId, Var)>,
    /// Active `finally` blocks, innermost last.
    finallies: Vec<Finally>,
    sources: Option<&'a SourceMap>,
    func_loc: SourceLoc,
    cur_loc: SourceLoc,
    _prog: &'a hir::Program,
}

impl<'a> FnBuilder<'a> {
    /// The method called through vtable slot `slot` on every receiver of
    /// static type `recv`, if no subclass overrides it (the call is then
    /// direct, and the method may be inlined).
    fn devirtualize(&self, recv: Ty, slot: u32) -> Option<FuncId> {
        tsl_diagnostics::timing::part("lower: devirtualize", || self.devirtualize_(recv, slot))
    }

    fn devirtualize_(&self, recv: Ty, slot: u32) -> Option<FuncId> {
        let recv = recv.non_null().without_ext();
        let c = self._prog.classes.iter().position(|k| k.ty == recv)? as u32;
        let f = *self.classes[c as usize].vtable.get(slot as usize)?;
        let descends = |mut d: u32| loop {
            if d == c {
                return true;
            }
            match self.classes[d as usize].parent {
                Some(p) => d = p,
                None => return false,
            }
        };
        (0..self.classes.len() as u32)
            .filter(|&d| descends(d))
            .all(|d| self.classes[d as usize].vtable.get(slot as usize) == Some(&f))
            .then_some(f)
    }

    /// The name of the method in vtable slot `slot` of the class of `recv`.
    fn method_name(&self, recv: Ty, slot: u32) -> String {
        let name = self
            ._prog
            .class_of(recv.non_null())
            .and_then(|c| self._prog.class(c).vtable.get(slot as usize))
            .map(|f| self._prog.func(*f).name.as_str())
            .unwrap_or("");
        name.rsplit('.').next().unwrap_or(name).to_string()
    }

    /// Checks the arguments of a runtime or host function whose static
    /// types are references that are not `null` or `undefined`: the
    /// function reads them (a string's units, an array's elements).
    fn check_runtime_args(&mut self, exprs: &[&hir::Expr], args: &[Var]) {
        for (e, &v) in exprs.iter().zip(args) {
            if e.ty.is_reference() && !e.ty.is_nullable() && !e.ty.is_dynamic() {
                self.emit(Inst::CheckNonNull {
                    src: v,
                    op: NullOp::Use,
                    key: NullKey::None,
                });
            }
        }
    }

    /// Fails with JavaScript's `TypeError` when `v` is `null` or
    /// `undefined`, naming property `name`.
    fn deref_named(&mut self, v: Var, op: NullOp, name: &str) {
        // (An accessor's property.)
        let name = name.strip_prefix("get#").unwrap_or(name);
        let key = NullKey::Name(self.strings.intern(name));
        self.emit(Inst::CheckNonNull { src: v, op, key });
    }

    /// Branches on condition `cond`: `&&`, `||` and `!` become control flow
    /// instead of computing a boolean.
    fn branch_on(&mut self, cond: &hir::Expr, then: BlockId, else_: BlockId) {
        match &cond.kind {
            ExprKind::Logical { and, lhs, rhs } => {
                let mid = self.new_block();
                if *and {
                    self.branch_on(lhs, mid, else_);
                } else {
                    self.branch_on(lhs, then, mid);
                }
                self.switch_to(mid);
                self.branch_on(rhs, then, else_);
            }
            ExprKind::Unary {
                op: hir::UnOp::Not,
                expr,
            } if expr.ty.repr() == Ty::Bool => self.branch_on(expr, else_, then),
            _ => {
                let c = self.expr(cond).expect("condition value");
                self.terminate(Terminator::Branch {
                    cond: c,
                    then,
                    else_,
                });
            }
        }
    }

    fn cast_target(&mut self, t: Ty) -> CastTarget {
        cast_target_of(self._prog, t, &mut self.strings.casts)
            .unwrap_or_else(|| panic!("a castable type: {t}"))
    }

    fn new(
        prog: &'a hir::Program,
        classes: &'a [ClassLayout],
        strings: &'a mut Strings,
        sources: Option<&'a SourceMap>,
        f: &hir::Function,
    ) -> Self {
        let func_loc = span_to_loc(sources, f.span);
        let mut b = Self {
            classes,
            strings,
            vars: Vec::new(),
            ctor: f.name.ends_with(".constructor"),
            blocks: Vec::new(),
            cur: BlockId(0),
            locals: Vec::new(),
            non_null: Vec::new(),
            boxed: f.locals.iter().map(|l| l.boxed).collect(),
            boxed_params: Vec::new(),
            jumps: HashMap::default(),
            handlers: Vec::new(),
            finallies: Vec::new(),
            sources,
            func_loc,
            cur_loc: func_loc,
            _prog: prog,
        };
        // Parameters come first so that they are `Var(0)..Var(n)`.
        for &p in &f.params {
            let ty = mty(f.locals[p.0 as usize].ty).unwrap_or(MTy::I32);
            let v = b.new_var(ty);
            debug_assert_eq!(v.0, p.0);
        }
        for (i, l) in f.locals.iter().enumerate() {
            let value_ty = mty(l.ty).unwrap_or(MTy::I32);
            if l.boxed {
                let boxv = b.new_var(MTy::Ref);
                if i < f.params.len() {
                    b.boxed_params
                        .push((Var(i as u32), boxv, value_ty.is_ref()));
                }
                b.locals.push(boxv);
            } else if i < f.params.len() {
                b.locals.push(Var(i as u32));
            } else {
                let v = b.new_var(value_ty);
                b.locals.push(v);
            }
        }
        // (A method's receiver: calls check it.)
        if f.captures.is_none()
            && f.params.first().is_some_and(|p| {
                let l = &f.locals[p.0 as usize];
                l.name == "this" && !l.boxed && l.ty.is_reference()
            })
        {
            b.non_null = vec![true];
        }
        b.cur = b.new_block();
        b
    }

    /// Whether block `b` may be reached: the entry, or the target of a jump
    /// or a handler (unreached blocks end in `Unreachable`).
    fn may_reach(&self, b: BlockId) -> bool {
        b == BlockId(0)
            || self.blocks.iter().any(|pb| {
                pb.handler.is_some_and(|(h, _)| h == b)
                    || match pb.term {
                        Some(Terminator::Jump(t)) => t == b,
                        Some(Terminator::Branch { then, else_, .. }) => then == b || else_ == b,
                        _ => false,
                    }
            })
    }

    fn build(mut self, f: &hir::Function) -> Function {
        for (value, boxv, is_ref) in std::mem::take(&mut self.boxed_params) {
            self.emit(Inst::BoxNew { dst: boxv, is_ref });
            self.emit(Inst::BoxSet { boxed: boxv, value });
        }
        self.stmts(&f.body);
        if self.blocks[self.cur.0 as usize].term.is_none() && self.may_reach(self.cur) {
            // Falling off the end returns `undefined` (reached by a value
            // outside its type, e.g. past an exhaustive `switch`).
            let term = match mty(f.ret) {
                None => Terminator::Return(None),
                Some(t) => Terminator::Return(Some(self.missing(t))),
            };
            self.terminate(term);
        }
        let dyn_sig = DynSig {
            params: f
                .params
                .iter()
                .map(|p| {
                    let t = f.locals[p.0 as usize].ty;
                    dyn_param(self._prog, t, &mut self.strings.casts)
                })
                .collect(),
            ret: match f.ret {
                t if t.is_numeric() || t.repr() == Ty::Bool => DynRet::Prim(prim_kind(t)),
                t if !t.is_reference() => DynRet::Void,
                _ => DynRet::Ref,
            },
            rest: false,
            types: Vec::new(),
        };
        Function {
            dyn_sig,
            name: f.name.clone(),
            params: (0..f.params.len() as u32).map(Var).collect(),
            ret: mty(f.ret),
            vars: self.vars,
            blocks: self
                .blocks
                .into_iter()
                .map(|b| Block {
                    insts: b.insts,
                    locs: b.locs,
                    term: b.term.unwrap_or(Terminator::Unreachable),
                    term_loc: b.term_loc,
                    handler: b.handler,
                })
                .collect(),
            captures: f.captures.as_ref().map(|cs| {
                cs.iter()
                    .map(|c| c.boxed || mty(c.ty).is_some_and(|m| m.is_ref()))
                    .collect()
            }),
            source: self.func_loc,
            non_null: self.non_null,
        }
    }

    fn with_span<R>(&mut self, span: Span, f: impl FnOnce(&mut Self) -> R) -> R {
        let loc = span_to_loc(self.sources, span);
        if loc.is_valid() {
            let prev = std::mem::replace(&mut self.cur_loc, loc);
            let out = f(self);
            self.cur_loc = prev;
            out
        } else {
            f(self)
        }
    }

    fn new_var(&mut self, ty: MTy) -> Var {
        self.vars.push(ty);
        Var(self.vars.len() as u32 - 1)
    }

    fn new_block(&mut self) -> BlockId {
        self.blocks.push(PartialBlock {
            insts: Vec::new(),
            locs: Vec::new(),
            term: None,
            term_loc: SourceLoc::NONE,
            handler: self.handlers.last().copied(),
        });
        BlockId(self.blocks.len() as u32 - 1)
    }

    fn emit(&mut self, inst: Inst) {
        let b = &mut self.blocks[self.cur.0 as usize];
        b.insts.push(inst);
        b.locs.push(self.cur_loc);
    }

    /// Ends the current block and continues in a fresh (unreachable) one.
    fn terminate(&mut self, term: Terminator) {
        let b = &mut self.blocks[self.cur.0 as usize];
        if b.term.is_none() {
            b.term = Some(term);
            b.term_loc = self.cur_loc;
        }
    }

    fn switch_to(&mut self, block: BlockId) {
        self.cur = block;
    }

    fn jump(&mut self, target: BlockId) {
        self.terminate(Terminator::Jump(target));
    }

    fn after_jump(&mut self) {
        let dead = self.new_block();
        self.switch_to(dead);
    }

    fn stmts(&mut self, stmts: &[hir::Stmt]) {
        for s in stmts {
            self.stmt(s);
        }
    }

    /// The variable box held by the box in capture `index` (see
    /// [`Place::CaptureCell`]).
    fn cell_box(&mut self, index: u32) -> Var {
        let cell = self.new_var(MTy::Ref);
        self.emit(Inst::CaptureGet {
            dst: cell,
            env: Var(0),
            index,
        });
        let boxed = self.new_var(MTy::Ref);
        self.emit(Inst::BoxGet {
            dst: boxed,
            boxed: cell,
        });
        boxed
    }

    fn stmt(&mut self, s: &hir::Stmt) {
        match s {
            hir::Stmt::Let { local, init } => {
                let dst = self.locals[local.0 as usize];
                if let Some(v) = self.expr(init) {
                    if self.boxed[local.0 as usize] {
                        // A fresh box per execution of the declaration (each
                        // loop iteration gets its own variable).
                        let is_ref = self.vars[v.0 as usize].is_ref();
                        self.emit(Inst::BoxNew { dst, is_ref });
                        self.emit(Inst::BoxSet {
                            boxed: dst,
                            value: v,
                        });
                    } else {
                        self.copy_to_local(dst, v);
                    }
                }
            }
            hir::Stmt::InitGlobal { global, init } => {
                if let Some(v) = self.expr(init) {
                    self.emit(Inst::GlobalSet {
                        global: global.0,
                        src: v,
                    });
                }
            }
            hir::Stmt::Expr(e) => {
                self.expr(e);
            }
            hir::Stmt::Return(value) => {
                let mut v = value.as_ref().and_then(|e| self.expr(e));
                if !self.finallies.is_empty() {
                    if let Some(x) = v {
                        // The value is computed before `finally` runs.
                        let copy = self.new_var(self.vars[x.0 as usize]);
                        self.emit(Inst::Copy { dst: copy, src: x });
                        v = Some(copy);
                    }
                    self.run_finallies(0);
                }
                self.terminate(Terminator::Return(v));
                self.after_jump();
            }
            hir::Stmt::Throw(e) => {
                let v = self.expr(e).expect("error value");
                self.with_span(e.span, |this| this.terminate(Terminator::Throw(v)));
                self.after_jump();
            }
            hir::Stmt::Try {
                body,
                catch,
                finally,
            } => self.try_stmt(body, catch.as_ref(), finally.as_ref()),
            hir::Stmt::If { cond, then, else_ } => {
                let then_bb = self.new_block();
                let else_bb = self.new_block();
                let join = self.new_block();
                self.branch_on(cond, then_bb, else_bb);
                self.switch_to(then_bb);
                self.stmts(then);
                self.jump(join);
                self.switch_to(else_bb);
                self.stmts(else_);
                self.jump(join);
                self.switch_to(join);
            }
            hir::Stmt::Loop {
                label,
                pre_cond,
                body,
                update,
                post_cond,
            } => {
                let head = self.new_block();
                let body_bb = self.new_block();
                let cont = self.new_block();
                let exit = self.new_block();
                self.jumps
                    .insert(*label, (exit, Some(cont), self.finallies.len()));
                self.jump(head);
                self.switch_to(head);
                match pre_cond {
                    Some(c) => self.branch_on(c, body_bb, exit),
                    None => self.jump(body_bb),
                }
                self.switch_to(body_bb);
                self.stmts(body);
                self.jump(cont);
                self.switch_to(cont);
                if let Some(u) = update {
                    self.expr(u);
                }
                match post_cond {
                    Some(c) => self.branch_on(c, head, exit),
                    None => self.jump(head),
                }
                self.switch_to(exit);
            }
            hir::Stmt::Labeled { label, body } => {
                let exit = self.new_block();
                self.jumps
                    .insert(*label, (exit, None, self.finallies.len()));
                self.stmts(body);
                self.jump(exit);
                self.switch_to(exit);
            }
            // (Execution continues after the `switch`.)
            hir::Stmt::Exhausted => {}
            hir::Stmt::Break(label) => {
                let (target, _, depth) = self.jumps[label];
                self.run_finallies(depth);
                self.jump(target);
                self.after_jump();
            }
            hir::Stmt::Continue(label) => {
                let (_, target, depth) = self.jumps[label];
                self.run_finallies(depth);
                self.jump(target.expect("continue target is a loop"));
                self.after_jump();
            }
            hir::Stmt::Block(b) => self.stmts(b),
        }
    }

    /// Emits the code of the active `finally` blocks above `depth`
    /// (innermost first), each outside its own `try`.
    fn run_finallies(&mut self, depth: usize) {
        for i in (depth..self.finallies.len()).rev() {
            let fin = self.finallies[i].clone();
            let saved_handlers = self.handlers.clone();
            let saved_finallies = self.finallies.split_off(i);
            self.handlers.truncate(fin.handler_depth);
            let bb = self.new_block();
            self.jump(bb);
            self.switch_to(bb);
            self.stmts(&fin.stmts);
            self.finallies.extend(saved_finallies);
            self.handlers = saved_handlers;
            // Continue in a block that has the original handler again.
            let next = self.new_block();
            self.jump(next);
            self.switch_to(next);
        }
    }

    /// Stores the caught error in the catch variable.
    fn bind_catch(&mut self, local: Option<hir::LocalId>, exc: Var) {
        let Some(l) = local else {
            return;
        };
        let dst = self.locals[l.0 as usize];
        if self.boxed[l.0 as usize] {
            self.emit(Inst::BoxNew { dst, is_ref: true });
            self.emit(Inst::BoxSet {
                boxed: dst,
                value: exc,
            });
        } else {
            self.emit(Inst::Copy { dst, src: exc });
        }
    }

    fn try_stmt(
        &mut self,
        body: &[hir::Stmt],
        catch: Option<&(Option<hir::LocalId>, Vec<hir::Stmt>)>,
        finally: Option<&Vec<hir::Stmt>>,
    ) {
        let after = self.new_block();
        // An outer region that catches everything for `finally`.
        let fin = finally.map(|stmts| {
            let handler = self.new_block();
            let exc = self.new_var(MTy::Ref);
            let depth = self.handlers.len();
            self.handlers.push((handler, exc));
            self.finallies.push(Finally {
                stmts: stmts.clone(),
                handler_depth: depth,
            });
            (handler, exc)
        });
        let join = self.new_block();
        match catch {
            Some((local, catch_body)) => {
                // Created before the catch handler is pushed: the catch body
                // is protected only by the outer handlers.
                let catch_bb = self.new_block();
                let exc = self.new_var(MTy::Ref);
                self.handlers.push((catch_bb, exc));
                let body_bb = self.new_block();
                self.jump(body_bb);
                self.switch_to(body_bb);
                self.stmts(body);
                self.jump(join);
                self.handlers.pop();
                self.switch_to(catch_bb);
                self.bind_catch(*local, exc);
                self.stmts(catch_body);
                self.jump(join);
            }
            None => {
                let body_bb = self.new_block();
                self.jump(body_bb);
                self.switch_to(body_bb);
                self.stmts(body);
                self.jump(join);
            }
        }
        match (fin, finally) {
            (Some((handler, exc)), Some(stmts)) => {
                self.handlers.pop();
                self.finallies.pop();
                // Normal completion.
                let normal = self.new_block();
                self.switch_to(join);
                self.jump(normal);
                self.switch_to(normal);
                self.stmts(stmts);
                self.jump(after);
                // Exceptional completion: run `finally`, then rethrow.
                let fin_bb = self.new_block();
                self.switch_to(handler);
                self.jump(fin_bb);
                self.switch_to(fin_bb);
                self.stmts(stmts);
                self.terminate(Terminator::Throw(exc));
            }
            _ => {
                self.switch_to(join);
                self.jump(after);
            }
        }
        self.switch_to(after);
    }

    /// The array type of a site of (array or tuple) type `site` whose
    /// writes must be checked (see [`Inst::ArrayStoreCheck`]).
    fn store_check(&mut self, site: Ty) -> Option<u32> {
        let elem = match site.kind() {
            hir::TyKind::Array(e) => e,
            _ => return None,
        };
        needs_store_check(self._prog, elem).then(|| self.strings.array_type_of(site))
    }

    /// The array type of the tuples of class `class` when they are stored
    /// as arrays (see [`Ty::tuple_array`]).
    fn tuple_class_array(&self, class: u32) -> Option<Ty> {
        let c = &self._prog.classes[class as usize];
        if c.kind != hir::ClassKind::Tuple {
            return None;
        }
        Ty::object(c.fields.iter().map(|f| (f.name.clone(), f.ty)).collect()).tuple_array()
    }

    fn konst(&mut self, value: Const, ty: MTy) -> Var {
        let dst = self.new_var(ty);
        self.emit(Inst::Const { dst, value });
        dst
    }

    /// `undefined` in the representation of `ty` (0 for the integer
    /// types, which cannot hold it).
    fn missing(&mut self, ty: MTy) -> Var {
        let undefined = self.konst(Const::Undefined, MTy::Ref);
        if ty.is_ref() {
            return undefined;
        }
        let dst = self.new_var(ty);
        self.emit(Inst::UnboxPrim {
            dst,
            src: undefined,
        });
        dst
    }

    /// Lowers operands left to right. A variable read is copied when a
    /// later operand has side effects that could change it.
    fn operands(&mut self, exprs: &[&hir::Expr]) -> Vec<Var> {
        let mut out = Vec::with_capacity(exprs.len());
        for (i, e) in exprs.iter().enumerate() {
            let v = match self.expr(e) {
                Some(v) => v,
                // A `never` operand (a call that does not return): the rest
                // is unreachable; the operand is a placeholder, as for a
                // `never` local.
                None if e.ty == Ty::Never => {
                    self.terminate(Terminator::Unreachable);
                    self.after_jump();
                    self.konst(Const::I32(0), MTy::I32)
                }
                None => panic!("operand value"),
            };
            let reads_local = matches!(e.kind, ExprKind::Load(Place::Local(_)));
            if reads_local && exprs[i + 1..].iter().any(|x| may_assign_local(x)) {
                let copy = self.new_var(self.vars[v.0 as usize]);
                self.emit(Inst::Copy { dst: copy, src: v });
                out.push(copy);
            } else {
                out.push(v);
            }
        }
        out
    }

    fn expr(&mut self, e: &hir::Expr) -> Option<Var> {
        let v = self.with_span(e.span, |this| this.expr_inner(e))?;
        // Arrays the runtime or the host made get their type where the
        // program receives them.
        if e.ty.elem().is_some()
            && !e.ty.is_union()
            && matches!(
                e.kind,
                ExprKind::Intrinsic { .. }
                    | ExprKind::CallHost { .. }
                    | ExprKind::CheckedCast(_)
                    | ExprKind::DictGet { .. }
                    | ExprKind::DictKeys(_)
                    | ExprKind::Await { .. }
            )
        {
            let ty = self.strings.array_type(e.ty);
            self.with_span(e.span, |this| this.emit(Inst::ArrayTag { array: v, ty }));
        }
        Some(v)
    }

    fn expr_inner(&mut self, e: &hir::Expr) -> Option<Var> {
        let ty = mty(e.ty);
        match &e.kind {
            ExprKind::Const(c) => Some(match c {
                hir::Const::F64(v) => self.konst(Const::F64(*v), MTy::F64),
                hir::Const::F32(v) => self.konst(Const::F32(*v), MTy::F32),
                hir::Const::I32(v) => self.konst(Const::I32(*v), MTy::I32),
                hir::Const::U8(v) => self.konst(Const::I32(*v as i32), MTy::I32),
                hir::Const::I64(v) => self.konst(Const::I64(*v), MTy::I64),
                hir::Const::Bool(v) => self.konst(Const::Bool(*v), MTy::Bool),
                hir::Const::Str(s) => {
                    let id = self.strings.intern(s);
                    self.konst(Const::Str(id), MTy::Str)
                }
                hir::Const::Null => self.konst(Const::Null, MTy::Ref),
                // (`undefined` typed as a number or boolean: the missing
                // value in that representation.)
                hir::Const::Undefined => match mty(e.ty) {
                    Some(t @ (MTy::F64 | MTy::Bool)) => self.missing(t),
                    _ => self.konst(Const::Undefined, MTy::Ref),
                },
            }),
            ExprKind::Load(Place::Local(l)) if !self.boxed[l.0 as usize] => {
                Some(self.locals[l.0 as usize])
            }
            // A `never` place (an element of `never[]`, the empty tuple):
            // the code is unreachable.
            ExprKind::Load(_) | ExprKind::Assign { .. } if mty(e.ty).is_none() => {
                if let ExprKind::Assign { value, .. } = &e.kind {
                    self.expr(value);
                }
                self.terminate(Terminator::Unreachable);
                self.after_jump();
                None
            }
            ExprKind::Load(place) => {
                let p = self.place_ref(place, e.ty);
                Some(self.load(&p))
            }
            ExprKind::Binary { .. }
            | ExprKind::Unary { .. }
            | ExprKind::Intrinsic { .. }
            | ExprKind::InstPrim { .. }
            | ExprKind::Math { .. }
            | ExprKind::Compare { .. }
            | ExprKind::Logical { .. }
            | ExprKind::Convert(..)
            | ExprKind::Concat(..)
            | ExprKind::TypeTest { .. }
            | ExprKind::TypeOf(..)
            | ExprKind::ValueEq { .. }
            | ExprKind::NonNull(..)
            | ExprKind::Deref { .. } => self.operator_expr(e),
            ExprKind::Assign { .. } | ExprKind::CompoundAssign { .. } | ExprKind::Update { .. } => {
                self.assign_expr(e)
            }
            ExprKind::Call { .. }
            | ExprKind::CallHost { .. }
            | ExprKind::New { .. }
            | ExprKind::CallVirtual { .. }
            | ExprKind::CallClosure { .. }
            | ExprKind::CallIface { .. } => self.call_expr(e),
            ExprKind::Cond { cond, then, else_ } => {
                let c = self.expr(cond).expect("condition value");
                let dst = ty.map(|t| self.new_var(t));
                let then_bb = self.new_block();
                let else_bb = self.new_block();
                let join = self.new_block();
                self.terminate(Terminator::Branch {
                    cond: c,
                    then: then_bb,
                    else_: else_bb,
                });
                for (bb, branch) in [(then_bb, then), (else_bb, else_)] {
                    self.switch_to(bb);
                    let v = self.expr(branch);
                    if let (Some(dst), Some(v)) = (dst, v) {
                        self.emit(Inst::Copy { dst, src: v });
                    }
                    self.jump(join);
                }
                self.switch_to(join);
                dst
            }
            ExprKind::StrLen(..)
            | ExprKind::StrCodePointStr { .. }
            | ExprKind::StrCharLen { .. }
            | ExprKind::ArrayLit(..)
            | ExprKind::ArrayLen(..)
            | ExprKind::ArrayPush { .. }
            | ExprKind::DictNew(..)
            | ExprKind::DictGet { .. }
            | ExprKind::DictSet { .. }
            | ExprKind::DictDelete { .. }
            | ExprKind::DictHas { .. }
            | ExprKind::DictKeys(..)
            | ExprKind::ArrayPop(..)
            | ExprKind::StrIndex { .. } => self.collection_expr(e),
            ExprKind::InstanceOf { .. }
            | ExprKind::Closure { .. }
            | ExprKind::BoxOf(..)
            | ExprKind::BoxValue(..)
            | ExprKind::CheckedCast(..)
            | ExprKind::UnboxValue(..)
            | ExprKind::CaptureBoxOf(..)
            | ExprKind::CaptureCellOf(..)
            | ExprKind::CellLet { .. }
            | ExprKind::NewCell(..)
            | ExprKind::ObjectLit { .. } => self.object_expr(e),
            ExprKind::Seq { stmts, value } => {
                self.stmts(stmts);
                self.expr(value)
            }
            ExprKind::Await { .. } | ExprKind::Yield { .. } => {
                unreachable!("`await` / `yield` are rewritten by the checker")
            }
        }
    }

    /// Lowers an operator expression: arithmetic, comparison, logic, conversion
    /// or type test.
    fn operator_expr(&mut self, e: &hir::Expr) -> Option<Var> {
        let ty = mty(e.ty);
        match &e.kind {
            ExprKind::Binary { op, lhs, rhs } => {
                let vs = self.operands(&[lhs, rhs]);
                Some(self.binary(*op, e.ty, vs[0], vs[1]))
            }
            ExprKind::Unary { op, expr } => {
                let v = self.expr(expr).expect("operand value");
                Some(self.unary(*op, e.ty, v))
            }
            ExprKind::InstPrim { op, args } => Some(self.inst_prim(*op, args)),
            ExprKind::Intrinsic { op, args } => {
                let refs: Vec<&hir::Expr> = args.iter().collect();
                let args = self.operands(&refs);
                self.check_runtime_args(&refs, &args);
                let dst = ty.map(|t| self.new_var(t));
                self.emit(Inst::Intrinsic { dst, op: *op, args });
                dst
            }
            ExprKind::Math { op, args } => {
                let refs: Vec<&hir::Expr> = args.iter().collect();
                let vs = self.operands(&refs);
                let a = match vs.first() {
                    Some(v) => *v,
                    None => self.konst(Const::F64(0.0), MTy::F64),
                };
                let b = vs.get(1).copied().unwrap_or(a);
                let dst = self.new_var(MTy::F64);
                self.emit(Inst::Math { dst, op: *op, a, b });
                Some(dst)
            }
            ExprKind::Compare { op, lhs, rhs } => {
                let vs = self.operands(&[lhs, rhs]);
                let dst = self.new_var(MTy::Bool);
                let op = match op {
                    hir::CmpOp::Eq => CmpOp::Eq,
                    hir::CmpOp::Ne => CmpOp::Ne,
                    hir::CmpOp::Lt => CmpOp::Lt,
                    hir::CmpOp::Le => CmpOp::Le,
                    hir::CmpOp::Gt => CmpOp::Gt,
                    hir::CmpOp::Ge => CmpOp::Ge,
                };
                self.emit(Inst::Compare {
                    dst,
                    op,
                    ty: mty(lhs.ty).expect("comparable"),
                    lhs: vs[0],
                    rhs: vs[1],
                });
                Some(dst)
            }
            ExprKind::Logical { and, lhs, rhs } => {
                let dst = self.new_var(MTy::Bool);
                let l = self.expr(lhs).expect("operand value");
                self.emit(Inst::Copy { dst, src: l });
                let rhs_bb = self.new_block();
                let join = self.new_block();
                let (then, else_) = if *and { (rhs_bb, join) } else { (join, rhs_bb) };
                self.terminate(Terminator::Branch {
                    cond: l,
                    then,
                    else_,
                });
                self.switch_to(rhs_bb);
                let r = self.expr(rhs).expect("operand value");
                self.emit(Inst::Copy { dst, src: r });
                self.jump(join);
                self.switch_to(join);
                Some(dst)
            }
            ExprKind::Convert(inner) => {
                let v = self.expr(inner).expect("operand value");
                Some(self.convert(inner.ty, e.ty, v))
            }
            ExprKind::Concat(parts) => {
                // Numbers and booleans are formatted by the concatenation
                // itself, without a temporary string each.
                let fuse = parts.len() <= crate::MAX_MIXED_CONCAT;
                let refs: Vec<&hir::Expr> = parts
                    .iter()
                    .map(|p| if fuse { concat_operand(p) } else { p })
                    .collect();
                let parts = self.operands(&refs);
                let dst = self.new_var(MTy::Str);
                self.emit(Inst::Concat { dst, parts });
                Some(dst)
            }
            ExprKind::TypeTest { expr, test } => {
                let src = self.expr(expr).expect("tested value");
                let dst = self.new_var(MTy::Bool);
                let test = match *test {
                    hir::TypeTest::Null => TypeTest::Null,
                    hir::TypeTest::Undefined => TypeTest::Undefined,
                    hir::TypeTest::Nullish => TypeTest::Nullish,
                    hir::TypeTest::Prim(t) => TypeTest::Prim(prim_kind(t)),
                    hir::TypeTest::Number => TypeTest::Number,
                    hir::TypeTest::Str => TypeTest::Str,
                    hir::TypeTest::Array => TypeTest::Array,
                    hir::TypeTest::RefArray => TypeTest::RefArray,
                    hir::TypeTest::Function => TypeTest::Function,
                    hir::TypeTest::TypeOf(t) => TypeTest::TypeOf(t),
                    hir::TypeTest::FnType(t) => TypeTest::FnType(self.strings.fn_type(t)),
                    hir::TypeTest::Class(c) => TypeTest::Class(c.0),
                    hir::TypeTest::Object => TypeTest::Object,
                    hir::TypeTest::Iface(i) => TypeTest::Iface(i.0),
                };
                self.emit(Inst::TypeTest { dst, src, test });
                Some(dst)
            }
            ExprKind::TypeOf(inner) => {
                let src = self.expr(inner).expect("value");
                let dst = self.new_var(MTy::Str);
                self.emit(Inst::TypeOf { dst, src });
                Some(dst)
            }
            ExprKind::ValueEq { lhs, rhs, equal } => {
                let vs = self.operands(&[lhs, rhs]);
                let dst = self.new_var(MTy::Bool);
                let is_nullish = |e: &hir::Expr| {
                    matches!(
                        e.kind,
                        ExprKind::Const(hir::Const::Null | hir::Const::Undefined)
                    )
                };
                if is_nullish(lhs) || is_nullish(rhs) {
                    // `null` and `undefined` are each one constant: compare
                    // references.
                    self.emit(Inst::Compare {
                        dst,
                        op: if *equal { CmpOp::Eq } else { CmpOp::Ne },
                        ty: MTy::Ref,
                        lhs: vs[0],
                        rhs: vs[1],
                    });
                    return Some(dst);
                }
                self.emit(Inst::ValueEq {
                    dst,
                    lhs: vs[0],
                    rhs: vs[1],
                    equal: *equal,
                });
                Some(dst)
            }
            // As in TypeScript, `x!` only changes the static type: a later
            // use of the value as an object fails if it is `null`.
            ExprKind::NonNull(inner) => self.expr(inner),
            ExprKind::Deref { expr, access } => {
                // (No value, or not a reference: unreachable code.)
                let src = self.expr(expr)?;
                if !self.vars[src.0 as usize].is_ref() {
                    return Some(src);
                }
                let (op, name) = match access {
                    hir::Access::Read(n) => (NullOp::Read, n),
                    hir::Access::Write(n) => (NullOp::Write, n),
                    hir::Access::Call(n) => (NullOp::Call, n),
                };
                let key = NullKey::Name(self.strings.intern(name));
                self.emit(Inst::CheckNonNull { src, op, key });
                Some(src)
            }
            _ => unreachable!("not an operator expression"),
        }
    }

    /// Lowers an assignment, compound assignment or update to a place of a
    /// value type.
    fn assign_expr(&mut self, e: &hir::Expr) -> Option<Var> {
        let ty = mty(e.ty);
        match &e.kind {
            ExprKind::Assign { place, value } => {
                let p = self.place_ref(place, e.ty);
                let v = self.expr(value).expect("assigned value");
                self.store(&p, v);
                Some(v)
            }
            ExprKind::CompoundAssign { place, op, value } => {
                let p = self.place_ref(place, e.ty);
                let mut old = self.load(&p);
                if matches!(p, PlaceRef::Local(_)) && may_assign_local(value) {
                    let copy = self.new_var(self.vars[old.0 as usize]);
                    self.emit(Inst::Copy {
                        dst: copy,
                        src: old,
                    });
                    old = copy;
                }
                let value = match op {
                    hir::CompoundOp::Concat => concat_operand(value),
                    _ => value,
                };
                let v = self.expr(value).expect("operand value");
                let new = match op {
                    hir::CompoundOp::Arith(op) => self.binary(*op, e.ty, old, v),
                    hir::CompoundOp::Concat => {
                        let dst = self.new_var(MTy::Str);
                        self.emit(Inst::Concat {
                            dst,
                            parts: vec![old, v],
                        });
                        dst
                    }
                };
                self.store(&p, new);
                Some(new)
            }
            ExprKind::Update {
                place,
                increment,
                prefix,
            } => {
                let m = ty.expect("numeric");
                let p = self.place_ref(place, e.ty);
                let loaded = self.load(&p);
                let old = if matches!(p, PlaceRef::Local(_)) && !*prefix {
                    let copy = self.new_var(m);
                    self.emit(Inst::Copy {
                        dst: copy,
                        src: loaded,
                    });
                    copy
                } else {
                    loaded
                };
                let one = match e.ty.repr() {
                    Ty::F64 => self.konst(Const::F64(1.0), m),
                    Ty::F32 => self.konst(Const::F32(1.0), m),
                    Ty::I64 => self.konst(Const::I64(1), m),
                    _ => self.konst(Const::I32(1), m),
                };
                let op = if *increment {
                    hir::BinOp::Add
                } else {
                    hir::BinOp::Sub
                };
                let new = self.binary(op, e.ty, old, one);
                self.store(&p, new);
                Some(if *prefix { new } else { old })
            }
            _ => unreachable!("not an assignment"),
        }
    }

    /// Lowers a call: direct, host, virtual, closure, interface or constructor
    /// call.
    fn call_expr(&mut self, e: &hir::Expr) -> Option<Var> {
        let ty = mty(e.ty);
        match &e.kind {
            ExprKind::Call { func, args } => {
                let refs: Vec<&hir::Expr> = args.iter().collect();
                let args = self.operands(&refs);
                let dst = ty.map(|t| self.new_var(t));
                self.emit(Inst::Call {
                    dst,
                    func: FuncId(func.0),
                    args,
                });
                dst
            }
            // A host function bound to a backend primitive is that
            // primitive (`HostSig::prim`).
            ExprKind::CallHost { host, args }
                if self._prog.hosts[host.0 as usize].prim.is_some() =>
            {
                let kind = match self._prog.hosts[host.0 as usize].prim.expect("guarded") {
                    hir::Prim::Math(op) => ExprKind::Math {
                        op,
                        args: args.clone(),
                    },
                    hir::Prim::Intrinsic(op) => ExprKind::Intrinsic {
                        op,
                        args: args.clone(),
                    },
                    hir::Prim::Inst(op) => return Some(self.inst_prim(op, args)),
                    // Only bound through declared generic functions, whose
                    // bodies the checker replaces with the constant.
                    hir::Prim::TypeOf | hir::Prim::Operator => {
                        unreachable!("type reflection or operator outside a declared function")
                    }
                };
                let prim = hir::Expr {
                    kind,
                    ty: e.ty,
                    span: e.span,
                };
                self.expr(&prim)
            }
            ExprKind::CallHost { host, args } => {
                let refs: Vec<&hir::Expr> = args.iter().collect();
                let args = self.operands(&refs);
                self.check_runtime_args(&refs, &args);
                let dst = ty.map(|t| self.new_var(t));
                self.emit(Inst::CallHost {
                    dst,
                    host: host.0,
                    args,
                });
                dst
            }
            ExprKind::New { class, ctor, args } => {
                let refs: Vec<&hir::Expr> = args.iter().collect();
                let mut vs = self.operands(&refs);
                let dst = self.new_var(MTy::Ref);
                self.emit(Inst::NewObject {
                    dst,
                    class: class.0,
                });
                vs.insert(0, dst);
                self.emit(Inst::Call {
                    dst: None,
                    func: FuncId(ctor.0),
                    args: vs,
                });
                Some(dst)
            }
            ExprKind::CallVirtual { slot, args } => {
                let target = self.devirtualize(args[0].ty, *slot);
                let refs: Vec<&hir::Expr> = args.iter().collect();
                let args = self.operands(&refs);
                let name = self.method_name(refs[0].ty, *slot);
                self.deref_named(args[0], NullOp::Read, &name);
                let dst = ty.map(|t| self.new_var(t));
                match target {
                    Some(func) => self.emit(Inst::Call { dst, func, args }),
                    None => self.emit(Inst::CallVirtual {
                        dst,
                        slot: *slot,
                        args,
                    }),
                }
                dst
            }
            ExprKind::CallClosure { callee, args } => {
                let mut refs: Vec<&hir::Expr> = vec![callee];
                refs.extend(args.iter());
                let args = self.operands(&refs);
                let dst = ty.map(|t| self.new_var(t));
                self.emit(Inst::CallClosure { dst, args });
                dst
            }
            ExprKind::CallIface {
                iface,
                method,
                args,
            } => {
                let refs: Vec<&hir::Expr> = args.iter().collect();
                let args = self.operands(&refs);
                let name = self._prog.ifaces[iface.0 as usize].methods[*method as usize].clone();
                self.deref_named(args[0], NullOp::Read, &name);
                let dst = ty.map(|t| self.new_var(t));
                self.emit(Inst::CallIface {
                    dst,
                    iface: iface.0,
                    method: *method,
                    args,
                });
                dst
            }
            _ => unreachable!("not a call"),
        }
    }

    /// Lowers a string, array or dictionary operation.
    fn collection_expr(&mut self, e: &hir::Expr) -> Option<Var> {
        let ty = mty(e.ty);
        match &e.kind {
            ExprKind::StrLen(s) => Some(self.str_len(s)),
            ExprKind::StrCodePointStr { string, index } => {
                let vs = self.operands(&[string, index]);
                let dst = self.new_var(MTy::Str);
                self.emit(Inst::StrCodePointStr {
                    dst,
                    string: vs[0],
                    index: vs[1],
                });
                Some(dst)
            }
            ExprKind::StrCharLen { string, index } => {
                let vs = self.operands(&[string, index]);
                let dst = self.new_var(MTy::I32);
                self.emit(Inst::StrCharLen {
                    dst,
                    string: vs[0],
                    index: vs[1],
                });
                Some(dst)
            }
            ExprKind::ArrayLit(items) => {
                let refs: Vec<&hir::Expr> = items.iter().collect();
                let items = self.operands(&refs);
                let dst = self.new_var(MTy::Ref);
                let elem = elem_kind(e.ty.elem().expect("array type"));
                let ty = self.strings.array_type(e.ty);
                self.emit(Inst::ArrayNew {
                    dst,
                    elem,
                    items,
                    ty,
                });
                Some(dst)
            }
            ExprKind::ArrayLen(a) => {
                let array = self.expr(a).expect("array value");
                self.deref_named(array, NullOp::Read, "length");
                let dst = self.new_var(MTy::I32);
                self.emit(Inst::ArrayLen { dst, array });
                Some(dst)
            }
            ExprKind::ArrayPush { array, values } => {
                let elem = elem_kind(array.ty.elem().expect("array type"));
                let mut refs: Vec<&hir::Expr> = vec![array];
                refs.extend(values.iter());
                let vs = self.operands(&refs);
                self.deref_named(vs[0], NullOp::Read, "push");
                let len = self.new_var(MTy::I32);
                if vs.len() == 1 {
                    self.emit(Inst::ArrayLen {
                        dst: len,
                        array: vs[0],
                    });
                }
                let check = self.store_check(array.ty);
                let ty = self.strings.array_type_of(array.ty);
                for &v in &vs[1..] {
                    if let Some(ty) = check {
                        let index = self.new_var(MTy::I32);
                        self.emit(Inst::ArrayLen {
                            dst: index,
                            array: vs[0],
                        });
                        self.emit(Inst::ArrayStoreCheck {
                            array: vs[0],
                            index,
                            value: v,
                            ty,
                        });
                    }
                    self.emit(Inst::ArrayPush {
                        dst: Some(len),
                        array: vs[0],
                        value: v,
                        elem,
                        ty,
                    });
                }
                Some(len)
            }
            ExprKind::DictNew(entries) => {
                let refs: Vec<&hir::Expr> = entries.iter().map(|(_, v)| v).collect();
                let values = self.operands(&refs);
                let list: Vec<StrId> = entries
                    .iter()
                    .map(|(k, _)| self.strings.intern(k))
                    .collect();
                self.strings.key_lists.push(list);
                let keys = self.strings.key_lists.len() as u32 - 1;
                let elem = elem_kind(e.ty.dict_value().expect("dictionary"));
                let dst = self.new_var(MTy::Ref);
                self.emit(Inst::DictNew {
                    dst,
                    elem,
                    keys,
                    values,
                });
                Some(dst)
            }
            ExprKind::DictGet { dict, key } => {
                let dict = self.expr(dict).expect("dictionary");
                let key = self.expr(key).expect("key");
                let dst = self.new_var(MTy::Ref);
                self.emit(Inst::DictGet { dst, dict, key });
                Some(dst)
            }
            ExprKind::DictSet { dict, key, value } => {
                let dict = self.expr(dict).expect("dictionary");
                let key = self.expr(key).expect("key");
                let value = self.expr(value).expect("value");
                self.emit(Inst::DictSet { dict, key, value });
                Some(value)
            }
            ExprKind::DictDelete { dict, key } => {
                let dict = self.expr(dict).expect("dictionary");
                let key = self.expr(key).expect("key");
                let dst = self.new_var(MTy::Bool);
                self.emit(Inst::DictDelete { dst, dict, key });
                Some(dst)
            }
            ExprKind::DictHas { dict, key } => {
                let dict = self.expr(dict).expect("dictionary");
                let key = self.expr(key).expect("key");
                let dst = self.new_var(MTy::Bool);
                self.emit(Inst::DictHas { dst, dict, key });
                Some(dst)
            }
            ExprKind::DictKeys(dict) => {
                let dict = self.expr(dict).expect("dictionary");
                let dst = self.new_var(MTy::Ref);
                self.emit(Inst::DictKeys { dst, dict });
                Some(dst)
            }
            ExprKind::ArrayPop(a) => {
                let elem = elem_kind(a.ty.elem().expect("array type"));
                let array = self.expr(a).expect("array value");
                self.deref_named(array, NullOp::Read, "pop");
                let dst = self.new_var(ty.expect("element value"));
                self.emit(Inst::ArrayPop { dst, array, elem });
                Some(dst)
            }
            ExprKind::StrIndex { string, index } => {
                let vs = self.operands(&[string, index]);
                self.emit(Inst::CheckNonNull {
                    src: vs[0],
                    op: NullOp::Read,
                    key: NullKey::Index(vs[1]),
                });
                let dst = self.new_var(MTy::Str);
                self.emit(Inst::StrIndex {
                    dst,
                    string: vs[0],
                    index: vs[1],
                });
                Some(dst)
            }
            _ => unreachable!("not a string, array or dictionary operation"),
        }
    }

    /// Lowers an object, closure, box or capture-cell expression.
    fn object_expr(&mut self, e: &hir::Expr) -> Option<Var> {
        let ty = mty(e.ty);
        match &e.kind {
            ExprKind::InstanceOf { expr, class } => {
                let object = self.expr(expr).expect("object value");
                let dst = self.new_var(MTy::Bool);
                self.emit(Inst::InstanceOf {
                    dst,
                    object,
                    class: class.0,
                });
                Some(dst)
            }
            ExprKind::Closure { func, captures } => {
                if e.ty.non_null().has_rest() {
                    self.strings.rest_funcs.push(func.0);
                }
                let fns = e.ty.flat().members().into_iter();
                for t in fns.filter(|t| t.signature().is_some() && !t.is_structural()) {
                    let t = self.strings.fn_type(t);
                    self.strings.closure_types.push((func.0, t));
                }
                let refs: Vec<&hir::Expr> = captures.iter().collect();
                let captures = self.operands(&refs);
                let dst = self.new_var(MTy::Ref);
                self.emit(Inst::NewClosure {
                    dst,
                    func: FuncId(func.0),
                    captures,
                });
                Some(dst)
            }
            ExprKind::BoxOf(l) => Some(self.locals[l.0 as usize]),
            ExprKind::BoxValue(inner) => {
                // (A `void` value, `return nothing()` for `void | (() =>
                // void)`: `undefined`.)
                let Some(src) = self.expr(inner) else {
                    return Some(self.konst(Const::Undefined, MTy::Ref));
                };
                let dst = self.new_var(MTy::Ref);
                self.emit(Inst::BoxPrim {
                    dst,
                    kind: prim_kind(inner.ty),
                    src,
                });
                Some(dst)
            }
            ExprKind::CheckedCast(inner) => {
                let src = self.expr(inner).expect("any value");
                let t = self.cast_target(e.ty);
                let target = intern_cast(&mut self.strings.casts, t);
                let dst = self.new_var(mty(e.ty).expect("cast target"));
                self.emit(Inst::CheckedCast { dst, src, target });
                Some(dst)
            }
            ExprKind::UnboxValue(inner) => {
                let src = self.expr(inner).expect("union value");
                let dst = self.new_var(ty.expect("unboxed value"));
                self.emit(Inst::UnboxPrim { dst, src });
                Some(dst)
            }
            ExprKind::CaptureBoxOf(i) => {
                let dst = self.new_var(MTy::Ref);
                self.emit(Inst::CaptureGet {
                    dst,
                    env: Var(0),
                    index: *i,
                });
                Some(dst)
            }
            ExprKind::CaptureCellOf(i) => Some(self.cell_box(*i)),
            ExprKind::CellLet { index, value } => {
                let v = self.expr(value).expect("value");
                let is_ref = self.vars[v.0 as usize].is_ref();
                let fresh = self.new_var(MTy::Ref);
                self.emit(Inst::BoxNew { dst: fresh, is_ref });
                self.emit(Inst::BoxSet {
                    boxed: fresh,
                    value: v,
                });
                let cell = self.new_var(MTy::Ref);
                self.emit(Inst::CaptureGet {
                    dst: cell,
                    env: Var(0),
                    index: *index,
                });
                self.emit(Inst::BoxSet {
                    boxed: cell,
                    value: fresh,
                });
                None
            }
            ExprKind::NewCell(l) => {
                let cell = self.new_var(MTy::Ref);
                self.emit(Inst::BoxNew {
                    dst: cell,
                    is_ref: true,
                });
                self.emit(Inst::BoxSet {
                    boxed: cell,
                    value: self.locals[l.0 as usize],
                });
                Some(cell)
            }
            ExprKind::ObjectLit { class, fields } => {
                let refs: Vec<&hir::Expr> = fields.iter().map(|(_, e)| e).collect();
                let vs = self.operands(&refs);
                if let Some(arr) = self.tuple_class_array(class.0) {
                    // A tuple stored as an array: its elements in order.
                    let c = &self._prog.classes[class.0 as usize];
                    let mut items: Vec<(usize, Var)> = fields
                        .iter()
                        .zip(vs)
                        .map(|((field, _), v)| {
                            let name = &c.fields[*field as usize].name;
                            (name.parse().expect("tuple field"), v)
                        })
                        .collect();
                    items.sort_by_key(|(i, _)| *i);
                    let dst = self.new_var(MTy::Ref);
                    let elem = elem_kind(arr.elem().expect("array type"));
                    let shape =
                        Ty::object(c.fields.iter().map(|f| (f.name.clone(), f.ty)).collect());
                    let ty = self.strings.array_type_of(shape);
                    self.emit(Inst::ArrayNew {
                        dst,
                        elem,
                        items: items.into_iter().map(|(_, v)| v).collect(),
                        ty,
                    });
                    return Some(dst);
                }
                let dst = self.new_var(MTy::Ref);
                self.emit(Inst::NewObject {
                    dst,
                    class: class.0,
                });
                for ((field, _), v) in fields.iter().zip(vs) {
                    let (offset, elem) = self.classes[class.0 as usize].fields[*field as usize];
                    self.emit(Inst::FieldSet {
                        object: dst,
                        offset,
                        value: v,
                        elem,
                        class: class.0,
                    });
                }
                Some(dst)
            }
            _ => unreachable!("not an object, closure or cell expression"),
        }
    }

    fn str_len(&mut self, s: &hir::Expr) -> Var {
        let string = self.expr(s).expect("string value");
        self.deref_named(string, NullOp::Read, "length");
        let dst = self.new_var(MTy::I32);
        self.emit(Inst::StrLen { dst, string });
        dst
    }

    /// Evaluates the sub-expressions of a place (array, then index).
    fn place_ref(&mut self, place: &Place, ty: Ty) -> PlaceRef {
        let m = mty(ty).expect("place value");
        match place {
            Place::Local(l) if self.boxed[l.0 as usize] => PlaceRef::Boxed {
                boxed: self.locals[l.0 as usize],
                ty: m,
            },
            Place::Local(l) => PlaceRef::Local(self.locals[l.0 as usize]),
            Place::Capture(i) => {
                let dst = self.new_var(m);
                self.emit(Inst::CaptureGet {
                    dst,
                    env: Var(0),
                    index: *i,
                });
                PlaceRef::Local(dst)
            }
            Place::CaptureSlot(i) => PlaceRef::CaptureSlot { index: *i, ty: m },
            Place::CaptureBox(i) => {
                let boxed = self.new_var(MTy::Ref);
                self.emit(Inst::CaptureGet {
                    dst: boxed,
                    env: Var(0),
                    index: *i,
                });
                PlaceRef::Boxed { boxed, ty: m }
            }
            Place::CaptureCell(i) => PlaceRef::Boxed {
                boxed: self.cell_box(*i),
                ty: m,
            },
            Place::Global(g) => PlaceRef::Global(g.0, m),
            Place::Elem { array, index } => {
                let vs = self.operands(&[array, index]);
                let index = self.index(vs[1]);
                let check = self.store_check(array.ty);
                PlaceRef::Elem {
                    array: vs[0],
                    index,
                    key: NullKey::Index(vs[1]),
                    elem: elem_kind(ty),
                    ty: m,
                    check,
                    site: self.strings.array_type_of(array.ty),
                }
            }
            Place::Field {
                object,
                class,
                field,
            } => {
                let object = self.expr(object).expect("object value");
                let name = self._prog.classes[class.0 as usize].fields[*field as usize]
                    .name
                    .clone();
                let key = NullKey::Name(self.strings.intern(&name));
                let (offset, elem) = self.classes[class.0 as usize].fields[*field as usize];
                PlaceRef::Field {
                    object,
                    field: (class.0, *field),
                    key,
                    offset,
                    elem,
                    ty: m,
                }
            }
            Place::IfaceField {
                object,
                iface,
                member,
            } => {
                let object = self.expr(object).expect("object value");
                let it = &self._prog.ifaces[iface.0 as usize];
                if let Some(arr) = it.ty.tuple_array() {
                    // An element of a tuple stored as an array.
                    let i: i32 = it.fields[*member as usize]
                        .name
                        .parse()
                        .expect("tuple field");
                    let index = self.konst(Const::I32(i), MTy::I32);
                    let key = NullKey::Name(
                        self.strings
                            .intern(&it.fields[*member as usize].name.clone()),
                    );
                    let check = needs_store_check(self._prog, ty)
                        .then(|| self.strings.array_type_of(it.ty));
                    return PlaceRef::Elem {
                        array: object,
                        index,
                        key,
                        elem: elem_kind(arr.elem().expect("array type")),
                        ty: m,
                        check,
                        site: self.strings.array_type_of(it.ty),
                    };
                }
                let name = self._prog.ifaces[iface.0 as usize].fields[*member as usize]
                    .name
                    .clone();
                let key = NullKey::Name(self.strings.intern(&name));
                PlaceRef::IfaceField {
                    object,
                    key,
                    iface: iface.0,
                    member: *member,
                    ty: m,
                }
            }
        }
    }

    /// An `i32` index from an `i32` or `number` variable.
    fn index(&mut self, v: Var) -> Var {
        if self.vars[v.0 as usize] == MTy::F64 {
            let dst = self.new_var(MTy::I32);
            self.emit(Inst::ToIndex { dst, src: v });
            dst
        } else {
            v
        }
    }

    fn load(&mut self, p: &PlaceRef) -> Var {
        if let Some((src, key)) = p.deref() {
            self.emit(Inst::CheckNonNull {
                src,
                op: NullOp::Read,
                key,
            });
        }
        match *p {
            PlaceRef::Local(v) => v,
            PlaceRef::Global(g, ty) => {
                let dst = self.new_var(ty);
                self.emit(Inst::GlobalGet { dst, global: g });
                dst
            }
            PlaceRef::Elem {
                array,
                index,
                elem,
                ty,
                ..
            } => {
                let dst = self.new_var(ty);
                self.emit(Inst::ArrayGet {
                    dst,
                    array,
                    index,
                    elem,
                    checked: true,
                });
                dst
            }
            PlaceRef::Field {
                object,
                field: (class, _),
                offset,
                elem,
                ty,
                ..
            } => {
                let dst = self.new_var(ty);
                self.emit(Inst::FieldGet {
                    dst,
                    object,
                    offset,
                    elem,
                    class,
                });
                dst
            }
            PlaceRef::Boxed { boxed, ty } => {
                let dst = self.new_var(ty);
                self.emit(Inst::BoxGet { dst, boxed });
                dst
            }
            PlaceRef::CaptureSlot { index, ty } => {
                let dst = self.new_var(ty);
                self.emit(Inst::CaptureGet {
                    dst,
                    env: Var(0),
                    index,
                });
                dst
            }
            PlaceRef::IfaceField {
                object,
                iface,
                member,
                ty,
                ..
            } => {
                let dst = self.new_var(ty);
                let open = self._prog.ifaces[iface as usize].open;
                self.emit(Inst::IfaceGet {
                    dst,
                    object,
                    iface,
                    member,
                    open,
                });
                dst
            }
        }
    }

    /// A host function bound to a dedicated instruction (`InstPrim`).
    fn inst_prim(&mut self, op: hir::InstPrim, args: &[hir::Expr]) -> Var {
        let refs: Vec<&hir::Expr> = args.iter().collect();
        match op {
            hir::InstPrim::StrCodeUnit => {
                let vs = self.operands(&refs);
                let dst = self.new_var(MTy::F64);
                self.emit(Inst::StrCodeUnit {
                    dst,
                    string: vs[0],
                    index: vs[1],
                });
                dst
            }
            // Reflection on `unknown` values: the runtime's type-directed
            // lookups.
            hir::InstPrim::ReflectGet => {
                let vs = self.operands(&refs);
                let dst = self.new_var(MTy::Ref);
                self.emit(Inst::DynIndex {
                    dst,
                    object: vs[0],
                    index: vs[1],
                });
                dst
            }
            hir::InstPrim::ReflectLength => {
                let object = self.expr(&args[0]).expect("reflected value");
                let name = self.strings.intern("length");
                let dst = self.new_var(MTy::Ref);
                let ic = self.strings.n_ics;
                self.strings.n_ics += 1;
                self.emit(Inst::DynGet {
                    dst,
                    object,
                    name,
                    ic,
                });
                dst
            }
            // (A constant property name; of an array, an index may be written
            // as a string.)
            hir::InstPrim::ReflectProp
                if const_str(&args[1])
                    .is_some_and(|k| !k.starts_with(|c: char| c.is_ascii_digit())) =>
            {
                let object = self.expr(&args[0]).expect("read value");
                let name = const_str(&args[1]).expect("a constant name");
                let name = self.strings.intern(name);
                let dst = self.new_var(MTy::Ref);
                let ic = self.strings.n_ics;
                self.strings.n_ics += 1;
                self.emit(Inst::DynGet {
                    dst,
                    object,
                    name,
                    ic,
                });
                dst
            }
            hir::InstPrim::ReflectApply
            | hir::InstPrim::ReflectCall
            | hir::InstPrim::ReflectProp
            | hir::InstPrim::ReflectSet => {
                let vs = self.operands(&refs);
                // `ReflectCall(o, name, args...)` calls method `name` of `o`;
                // `ReflectProp(o, key)` may call a getter, `ReflectSet(o,
                // key, value)` a setter.
                let name = match op {
                    hir::InstPrim::ReflectCall => Some(self.strings.intern(crate::DYN_METHOD_NAME)),
                    hir::InstPrim::ReflectProp => Some(self.strings.intern(crate::DYN_GET_NAME)),
                    hir::InstPrim::ReflectSet => Some(self.strings.intern(crate::DYN_SET_NAME)),
                    _ => None,
                };
                let dst = self.new_var(MTy::Ref);
                self.emit(Inst::DynCall {
                    dst,
                    callee: vs[0],
                    name,
                    args: vs[1..].to_vec(),
                });
                dst
            }
        }
    }

    /// Assigns `v` to the local variable `dst`. A `never` local (narrowed to
    /// an impossible type, assigned only in dead code) holds an `i32`
    /// placeholder whatever the value's machine type.
    fn copy_to_local(&mut self, dst: Var, v: Var) {
        if self.vars[dst.0 as usize] == MTy::I32 && self.vars[v.0 as usize] != MTy::I32 {
            self.emit(Inst::Const {
                dst,
                value: Const::I32(0),
            });
        } else {
            self.emit(Inst::Copy { dst, src: v });
        }
    }

    fn store(&mut self, p: &PlaceRef, v: Var) {
        if let Some((src, key)) = p.deref() {
            self.emit(Inst::CheckNonNull {
                src,
                op: NullOp::Write,
                key,
            });
        }
        match *p {
            PlaceRef::Local(dst) => self.copy_to_local(dst, v),
            PlaceRef::Global(global, _) => self.emit(Inst::GlobalSet { global, src: v }),
            PlaceRef::Elem {
                array,
                index,
                elem,
                check,
                site,
                ..
            } => {
                if let Some(ty) = check {
                    self.emit(Inst::ArrayStoreCheck {
                        array,
                        index,
                        value: v,
                        ty,
                    });
                }
                self.emit(Inst::ArraySet {
                    array,
                    index,
                    value: v,
                    elem,
                    checked: true,
                    ty: site,
                })
            }
            PlaceRef::Field {
                object,
                field,
                offset,
                elem,
                ..
            } => {
                if !(self.ctor && self.locals.first() == Some(&object)) {
                    self.strings.assigned.insert(field);
                }
                self.emit(Inst::FieldSet {
                    object,
                    offset,
                    value: v,
                    elem,
                    class: field.0,
                })
            }
            PlaceRef::Boxed { boxed, .. } => self.emit(Inst::BoxSet { boxed, value: v }),
            PlaceRef::CaptureSlot { index, .. } => self.emit(Inst::CaptureSet {
                env: Var(0),
                index,
                value: v,
            }),
            PlaceRef::IfaceField {
                object,
                iface,
                member,
                ..
            } => self.emit(Inst::IfaceSet {
                object,
                iface,
                member,
                value: v,
                open: self._prog.ifaces[iface as usize].open,
            }),
        }
    }

    fn binary(&mut self, op: hir::BinOp, ty: Ty, lhs: Var, rhs: Var) -> Var {
        let op = match op {
            hir::BinOp::Add => BinOp::Add,
            hir::BinOp::Sub => BinOp::Sub,
            hir::BinOp::Mul => BinOp::Mul,
            hir::BinOp::Div => BinOp::Div,
            hir::BinOp::Rem => BinOp::Rem,
            hir::BinOp::Pow => BinOp::Pow,
            hir::BinOp::Shl => BinOp::Shl,
            hir::BinOp::Shr => BinOp::Shr,
            hir::BinOp::UShr => BinOp::UShr,
            hir::BinOp::BitAnd => BinOp::And,
            hir::BinOp::BitOr => BinOp::Or,
            hir::BinOp::BitXor => BinOp::Xor,
        };
        let bitwise = matches!(
            op,
            BinOp::Shl | BinOp::Shr | BinOp::UShr | BinOp::And | BinOp::Or | BinOp::Xor
        );
        let ty = ty.repr();
        if ty == Ty::F64 && bitwise {
            // JavaScript semantics: operate on the 32-bit integer values.
            let a = self.conv(ConvOp::F64ToI32, MTy::I32, lhs);
            let b = self.conv(ConvOp::F64ToI32, MTy::I32, rhs);
            let r = self.new_var(MTy::I32);
            self.emit(Inst::Binary {
                dst: r,
                op,
                ty: MTy::I32,
                lhs: a,
                rhs: b,
            });
            let back = if op == BinOp::UShr {
                ConvOp::U32ToF64
            } else {
                ConvOp::I32ToF64
            };
            return self.conv(back, MTy::F64, r);
        }
        let m = mty(ty).expect("numeric");
        let dst = self.new_var(m);
        self.emit(Inst::Binary {
            dst,
            op,
            ty: m,
            lhs,
            rhs,
        });
        if ty == Ty::U8 {
            return self.conv(ConvOp::WrapU8, MTy::I32, dst);
        }
        dst
    }

    fn unary(&mut self, op: hir::UnOp, ty: Ty, v: Var) -> Var {
        let ty = ty.repr();
        if ty == Ty::F64 && op == hir::UnOp::BitNot {
            let i = self.conv(ConvOp::F64ToI32, MTy::I32, v);
            let r = self.new_var(MTy::I32);
            self.emit(Inst::Unary {
                dst: r,
                op: UnOp::BitNot,
                ty: MTy::I32,
                src: i,
            });
            return self.conv(ConvOp::I32ToF64, MTy::F64, r);
        }
        let m = mty(ty).expect("value");
        let dst = self.new_var(m);
        self.emit(Inst::Unary {
            dst,
            op: match op {
                hir::UnOp::Neg => UnOp::Neg,
                hir::UnOp::Not => UnOp::Not,
                hir::UnOp::BitNot => UnOp::BitNot,
            },
            ty: m,
            src: v,
        });
        if ty == Ty::U8 {
            return self.conv(ConvOp::WrapU8, MTy::I32, dst);
        }
        dst
    }

    fn conv(&mut self, op: ConvOp, ty: MTy, src: Var) -> Var {
        let dst = self.new_var(ty);
        self.emit(Inst::Convert { dst, op, src });
        dst
    }

    /// Converts between HIR types (see `hir::ExprKind::Convert`).
    fn convert(&mut self, from: Ty, to: Ty, v: Var) -> Var {
        use ConvOp::*;
        let steps: &[(ConvOp, MTy)] = match (from.repr(), to.repr()) {
            (a, b) if a == b => return v,
            // A string or an array as an interface value: the same
            // reference.
            (a, b) if (a == Ty::Str || a.elem().is_some()) && b.is_structural() => return v,
            (Ty::U8, Ty::I32) => return v,
            (Ty::U8 | Ty::I32, Ty::I64) => &[(I32ToI64, MTy::I64)],
            (Ty::U8 | Ty::I32, Ty::F64) => &[(I32ToF64, MTy::F64)],
            (Ty::U8 | Ty::I32, Ty::F32) => &[(I32ToF32, MTy::F32)],
            (Ty::I32, Ty::U8) => &[(WrapU8, MTy::I32)],
            (Ty::I64, Ty::I32) => &[(I64ToI32, MTy::I32)],
            (Ty::I64, Ty::U8) => &[(I64ToI32, MTy::I32), (WrapU8, MTy::I32)],
            (Ty::I64, Ty::F64) => &[(I64ToF64, MTy::F64)],
            (Ty::I64, Ty::F32) => &[(I64ToF32, MTy::F32)],
            (Ty::F64, Ty::I32) => &[(F64ToI32, MTy::I32)],
            (Ty::F64, Ty::U8) => &[(F64ToI32, MTy::I32), (WrapU8, MTy::I32)],
            (Ty::F64, Ty::I64) => &[(F64ToI64, MTy::I64)],
            (Ty::F64, Ty::F32) => &[(F64ToF32, MTy::F32)],
            (Ty::F32, Ty::F64) => &[(F32ToF64, MTy::F64)],
            (Ty::F32, Ty::I32) => &[(F32ToI32, MTy::I32)],
            (Ty::F32, Ty::U8) => &[(F32ToI32, MTy::I32), (WrapU8, MTy::I32)],
            (Ty::F32, Ty::I64) => &[(F32ToI64, MTy::I64)],
            (Ty::Bool, Ty::F64) => &[(BoolToI32, MTy::I32), (I32ToF64, MTy::F64)],
            (Ty::Str, Ty::F64) => &[(StrToF64, MTy::F64)],
            (Ty::U8 | Ty::I32, Ty::Bool) => &[(I32ToBool, MTy::Bool)],
            (Ty::I64, Ty::Bool) => &[(I64ToBool, MTy::Bool)],
            (Ty::F32, Ty::Bool) => &[(F32ToBool, MTy::Bool)],
            (Ty::F64, Ty::Bool) => &[(F64ToBool, MTy::Bool)],
            (Ty::Str, Ty::Bool) => &[(StrToBool, MTy::Bool)],
            (u, Ty::Bool) if u.is_union() || u.is_dynamic() => &[(UnionToBool, MTy::Bool)],
            (u, Ty::Str) if u.is_union() || u.is_nullish() || u.is_dynamic() => {
                &[(UnionToStr, MTy::Str)]
            }
            (r, Ty::Bool) if r.is_reference() => &[(RefToBool, MTy::Bool)],
            (Ty::Bool, Ty::Str) => &[(BoolToStr, MTy::Str)],
            (Ty::U8 | Ty::I32, Ty::Str) => &[(I32ToStr, MTy::Str)],
            (Ty::I64, Ty::Str) => &[(I64ToStr, MTy::Str)],
            (Ty::F32, Ty::Str) => &[(F32ToStr, MTy::Str)],
            (Ty::F64, Ty::Str) => &[(F64ToStr, MTy::Str)],
            (a, b) => panic!("no conversion from {a} to {b}"),
        };
        let mut v = v;
        for &(op, ty) in steps {
            v = self.conv(op, ty, v);
        }
        v
    }
}

/// A string operand of a concatenation: a number or boolean converted to a
/// string is passed unconverted ([`Inst::Concat`] formats it).
fn concat_operand(e: &hir::Expr) -> &hir::Expr {
    match &e.kind {
        ExprKind::Convert(inner) if inner.ty.is_numeric() || inner.ty.repr() == Ty::Bool => inner,
        _ => e,
    }
}

/// Whether evaluating `e` may assign an (unboxed) local variable, so that an
/// earlier operand reading one must be copied first (see `operands`).
/// Conservative: calls, assignments and the like count.
fn may_assign_local(e: &hir::Expr) -> bool {
    match &e.kind {
        ExprKind::Const(_)
        | ExprKind::Load(
            Place::Local(_)
            | Place::Global(_)
            | Place::Capture(_)
            | Place::CaptureSlot(_)
            | Place::CaptureBox(_)
            | Place::CaptureCell(_),
        )
        | ExprKind::BoxOf(_)
        | ExprKind::CaptureBoxOf(_)
        | ExprKind::CaptureCellOf(_)
        | ExprKind::NewCell(_) => false,
        ExprKind::CellLet { .. } => true,
        ExprKind::Closure { captures, .. } => captures.iter().any(may_assign_local),
        ExprKind::CheckedCast(_) => true,
        ExprKind::DictNew(_)
        | ExprKind::DictGet { .. }
        | ExprKind::DictSet { .. }
        | ExprKind::DictDelete { .. }
        | ExprKind::DictHas { .. }
        | ExprKind::DictKeys(_) => true,
        ExprKind::BoxValue(e)
        | ExprKind::UnboxValue(e)
        | ExprKind::TypeOf(e)
        | ExprKind::TypeTest { expr: e, .. } => may_assign_local(e),
        ExprKind::ValueEq { lhs, rhs, .. } => may_assign_local(lhs) || may_assign_local(rhs),
        ExprKind::Deref { expr, .. } => may_assign_local(expr),
        ExprKind::NonNull(_) | ExprKind::Seq { .. } => true,
        ExprKind::CallClosure { .. } => true,
        ExprKind::Load(Place::Elem { array, index }) => {
            may_assign_local(array) || may_assign_local(index)
        }
        ExprKind::Load(Place::Field { object, .. } | Place::IfaceField { object, .. }) => {
            may_assign_local(object)
        }
        ExprKind::CallIface { .. } => true,
        ExprKind::ObjectLit { fields, .. } => fields.iter().any(|(_, e)| may_assign_local(e)),
        ExprKind::New { .. } | ExprKind::CallVirtual { .. } => true,
        ExprKind::InstanceOf { expr, .. } => may_assign_local(expr),
        ExprKind::Assign { .. }
        | ExprKind::CompoundAssign { .. }
        | ExprKind::Update { .. }
        | ExprKind::Call { .. }
        | ExprKind::CallHost { .. }
        | ExprKind::ArrayPush { .. }
        | ExprKind::ArrayPop(_) => true,
        ExprKind::ArrayLit(items) => items.iter().any(may_assign_local),
        ExprKind::ArrayLen(a) => may_assign_local(a),
        ExprKind::StrCodePointStr { string, index } | ExprKind::StrCharLen { string, index } => {
            may_assign_local(string) || may_assign_local(index)
        }
        ExprKind::Binary { lhs, rhs, .. }
        | ExprKind::Compare { lhs, rhs, .. }
        | ExprKind::Logical { lhs, rhs, .. } => may_assign_local(lhs) || may_assign_local(rhs),
        ExprKind::Math { op, args } => {
            *op == hir::MathOp::Random || args.iter().any(may_assign_local)
        }
        ExprKind::Intrinsic { .. } | ExprKind::InstPrim { .. } => true,
        ExprKind::Unary { expr, .. } | ExprKind::Convert(expr) | ExprKind::StrLen(expr) => {
            may_assign_local(expr)
        }
        ExprKind::StrIndex { string, index } => may_assign_local(string) || may_assign_local(index),
        ExprKind::Await { .. } | ExprKind::Yield { .. } => {
            unreachable!("`await` / `yield` are rewritten by the checker")
        }
        ExprKind::Concat(parts) => parts.iter().any(may_assign_local),
        ExprKind::Cond { cond, then, else_ } => {
            may_assign_local(cond) || may_assign_local(then) || may_assign_local(else_)
        }
    }
}

/// The string a constant expression (converted to a union or not) is.
fn const_str(e: &hir::Expr) -> Option<&str> {
    match &e.kind {
        hir::ExprKind::Const(hir::Const::Str(s)) => Some(s),
        hir::ExprKind::Seq { stmts, value } if stmts.is_empty() => const_str(value),
        _ => None,
    }
}
