//! Places read and written.

use super::{
    layout::{elem_kind, mty, needs_store_check, prim_kind},
    FnBuilder,
};
use crate::{
    hir,
    hir::{Place, Ty},
    mir::*,
};

/// A place whose sub-expressions have been evaluated.
pub(super) enum PlaceRef {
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
        /// Whether the array may be stored in another way (see
        /// [`FnBuilder::view`]).
        view: bool,
        /// The primitive type the element is of, where the array holds
        /// values of any kind (a tuple stored as one).
        boxed: Option<PrimKind>,
        /// Whether the array may be shorter, the element then `undefined`
        /// (see [`Ty::optional_tuple`]).
        optional: bool,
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

/// Instructions for [`FnBuilder::view`].
pub(super) trait Insts {
    fn each(self, emit: impl FnMut(Inst));
}

impl Insts for Inst {
    fn each(self, mut emit: impl FnMut(Inst)) {
        emit(self);
    }
}

/// One after a check, if there is one.
impl<I: IntoIterator<Item = Inst>> Insts for (Option<I>, Inst) {
    fn each(self, emit: impl FnMut(Inst)) {
        self.0.into_iter().flatten().chain([self.1]).for_each(emit);
    }
}

impl<'a> FnBuilder<'a> {
    /// Evaluates the sub-expressions of a place (array, then index).
    pub(super) fn place_ref(&mut self, place: &Place, ty: Ty) -> PlaceRef {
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
                    site: self.tables.array_type_of(array.ty),
                    view: self.is_view(array.ty),
                    boxed: None,
                    optional: false,
                }
            }
            Place::Field {
                object,
                class,
                field,
            } => {
                let object = self.expr(object).expect("object value");
                let name = self.prog.classes[class.0 as usize].fields[*field as usize]
                    .name
                    .clone();
                let key = NullKey::Name(self.tables.intern(&name));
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
                let it = &self.prog.ifaces[iface.0 as usize];
                if let Some(arr) = it.ty.tuple_array() {
                    // An element of a tuple stored as an array.
                    let i: i32 = it.fields[*member as usize]
                        .name
                        .parse()
                        .expect("tuple field");
                    let index = self.konst(Const::I32(i), MTy::I32);
                    let key = NullKey::Name(
                        self.tables
                            .intern(&it.fields[*member as usize].name.clone()),
                    );
                    let check = needs_store_check(ty).then(|| self.tables.array_type_of(it.ty));
                    let elem = arr.elem().expect("array type");
                    let boxed = elem.is_reference() && !ty.is_reference();
                    let array_tuple = matches!(
                        it.ty.kind(),
                        hir::TyKind::Object(_, kind) if kind.is_array_tuple()
                    );
                    let required = it.ty.tuple_required().unwrap_or_default();
                    return PlaceRef::Elem {
                        array: object,
                        index,
                        key,
                        boxed: boxed.then(|| prim_kind(ty)),
                        elem: elem_kind(elem),
                        ty: m,
                        check,
                        site: self.tables.array_type_of(it.ty),
                        // (`[number, number]` as `[number, unknown]`.)
                        view: array_tuple && self.is_view(arr),
                        optional: i as usize >= required,
                    };
                }
                let name = self.prog.ifaces[iface.0 as usize].fields[*member as usize]
                    .name
                    .clone();
                let key = NullKey::Name(self.tables.intern(&name));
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
    pub(super) fn index(&mut self, v: Var) -> Var {
        if self.vars[v.0 as usize] == MTy::F64 {
            let dst = self.new_var(MTy::I32);
            self.emit(Inst::ToIndex { dst, src: v });
            dst
        } else {
            v
        }
    }

    /// The classes of the object literals of class type `class`, and of the
    /// types of its subclasses.
    pub(super) fn literals_of(&self, class: hir::ClassId) -> Vec<hir::ClassId> {
        let classes = &self.prog.classes;
        let of = |mut c: hir::ClassId| loop {
            match classes[c.0 as usize].parent {
                Some(p) if p == class => return true,
                Some(p) => c = p,
                None => return false,
            }
        };
        (self.tables.literal_classes.iter())
            .copied()
            .filter(|&c| of(c))
            .collect()
    }

    /// Before a write to `p`: an optional property of an object
    /// literal, which it may not have yet, is one of its own from then on.
    pub(super) fn note_written(&mut self, p: &PlaceRef) {
        let (object, field) = match *p {
            PlaceRef::Field {
                object,
                field: (class, field),
                ..
            } => {
                let literals = !self.literals_of(hir::ClassId(class)).is_empty();
                let class = &self.prog.classes[class as usize];
                let literals = literals
                    || class.kind == hir::ClassKind::ObjectLiteral && class.parent.is_some();
                if class.kind != hir::ClassKind::ObjectLiteral && !literals {
                    return;
                }
                // (The literals may lack any, see
                // `types::iface::class_literal`.)
                if literals {
                    return self.note_own(p, object, class.fields[field as usize].name.clone());
                }
                (object, &class.fields[field as usize])
            }
            PlaceRef::IfaceField {
                object,
                iface,
                member,
                ..
            } => {
                let iface = &self.prog.ifaces[iface as usize];
                (object, &iface.fields[member as usize])
            }
            _ => return,
        };
        // (The type of the write may be narrower.)
        if !field.ty.has_member(Ty::Undefined) {
            return;
        }
        self.note_own(p, object, field.name.clone());
    }

    /// Before a write to `p`, property `name` of `object`: it is one of its
    /// own from then on.
    fn note_own(&mut self, p: &PlaceRef, object: Var, name: String) {
        let name = self.tables.intern(&name);
        if let Some((src, key)) = p.deref() {
            let op = NullOp::Write;
            self.emit(Inst::CheckNonNull { src, op, key });
        }
        let name = self.konst(Const::Str(name), MTy::Str);
        self.emit(Inst::Intrinsic {
            dst: None,
            op: hir::Intrinsic::OwnWritten,
            args: vec![object, name],
        });
    }

    pub(super) fn load(&mut self, p: &PlaceRef) -> Var {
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
                view,
                boxed,
                optional,
                ..
            } => {
                let dst = self.new_var(if boxed.is_some() { MTy::Ref } else { ty });
                let join = optional.then(|| self.missing_element(dst, array, index));
                let get = Inst::ArrayGet {
                    dst,
                    array,
                    index,
                    elem,
                    checked: true,
                };
                self.view(view, array, Some(index), get, |this, fns| {
                    this.call(Some(dst), FuncId(fns.get.0), vec![array, index]);
                });
                if let Some(join) = join {
                    self.jump(join);
                    self.switch_to(join);
                }
                if boxed.is_none() {
                    return dst;
                }
                let value = self.new_var(ty);
                let src = dst;
                self.emit(Inst::UnboxPrim { dst: value, src });
                value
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
                let open = self.prog.ifaces[iface as usize].open;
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

    /// The primitive value `src` as one of any type.
    pub(super) fn box_prim(&mut self, kind: PrimKind, src: Var) -> Var {
        let dst = self.new_var(MTy::Ref);
        self.emit(Inst::BoxPrim { dst, kind, src });
        dst
    }

    /// Assigns `v` to the local variable `dst`. A `never` local holds an
    /// `any` value (`hir::ExprKind::Impossible`), `undefined` for what has
    /// none.
    pub(super) fn copy_to_local(&mut self, dst: Var, v: Var) {
        if self.vars[dst.0 as usize] == MTy::Ref && !self.vars[v.0 as usize].is_ref() {
            self.emit(Inst::Const {
                dst,
                value: Const::Undefined,
            });
        } else {
            self.emit(Inst::Copy { dst, src: v });
        }
    }

    pub(super) fn store(&mut self, p: &PlaceRef, v: Var) {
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
                view,
                boxed,
                ..
            } => {
                let v = match boxed {
                    Some(kind) => self.box_prim(kind, v),
                    None => v,
                };
                let stored = match check {
                    Some(_) => self.new_var(self.vars[v.0 as usize]),
                    None => v,
                };
                let set = Inst::ArraySet {
                    array,
                    index,
                    value: stored,
                    elem,
                    checked: true,
                    ty: site,
                };
                let check = check.map(|ty| {
                    let value = v;
                    [Inst::ArrayStoreCheck {
                        dst: stored,
                        array,
                        index,
                        value,
                        ty,
                    }]
                });
                self.view(view, array, None, (check, set), |this, fns| {
                    this.call(None, FuncId(fns.set.0), vec![array, index, v]);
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
                    self.tables.assigned.insert(field);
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
                open: self.prog.ifaces[iface as usize].open,
            }),
        }
    }

    /// How the values of dictionaries of type `dict` are stored, and the type
    /// of arrays of them.
    pub(super) fn dict_values(&mut self, dict: Ty) -> (ElemKind, u32) {
        let value = dict.dict_value().expect("a dictionary type");
        (elem_kind(value), self.tables.dict_values_type(value))
    }

    /// Whether a value is a dictionary made as one of type `dict`.
    pub(super) fn dict_of(&mut self, dict: Ty) -> TypeTest {
        let (elem, ty) = self.dict_values(dict);
        let prim = elem.prim_tag();
        TypeTest::DictOf { ty, prim }
    }

    /// Emits `inst`, which works on dictionary `dict`; for a value that does
    /// not pass `test`, a call of `by_name` with `args` instead (see
    /// [`hir::ExprKind::DictGet`]).
    pub(super) fn dictionary(
        &mut self,
        dict: Var,
        test: TypeTest,
        inst: Inst,
        by_name: Option<hir::FuncId>,
        dst: Option<Var>,
        args: Vec<Var>,
    ) {
        let Some(by_name) = by_name else {
            self.emit(inst);
            return;
        };
        let (then, else_, join) = (self.new_block(), self.new_block(), self.new_block());
        let cond = self.new_var(MTy::Bool);
        self.emit(Inst::TypeTest {
            dst: cond,
            src: dict,
            test,
        });
        self.terminate(Terminator::Branch { cond, then, else_ });
        self.switch_to(else_);
        self.call(dst, FuncId(by_name.0), args);
        self.jump(join);
        self.switch_to(then);
        self.emit(inst);
        self.jump(join);
        self.switch_to(join);
    }

    /// Makes `dst` `undefined` when `array` has no element `index`, going on
    /// at the block returned, and goes on here when it has.
    fn missing_element(&mut self, dst: Var, array: Var, index: Var) -> BlockId {
        let (there, missing, join) = (self.new_block(), self.new_block(), self.new_block());
        let len = self.new_var(MTy::I32);
        self.emit(Inst::ArrayLen { dst: len, array });
        let cond = self.new_var(MTy::Bool);
        self.emit(Inst::Compare {
            dst: cond,
            op: CmpOp::Lt,
            ty: MTy::I32,
            lhs: index,
            rhs: len,
        });
        self.terminate(Terminator::Branch {
            cond,
            then: there,
            else_: missing,
        });
        self.switch_to(missing);
        self.emit(Inst::Const {
            dst,
            value: Const::Undefined,
        });
        self.jump(join);
        self.switch_to(there);
        join
    }

    /// Whether arrays of type `array` may hold their elements in another way
    /// (see [`hir::ViewFns`]).
    pub(super) fn is_view(&self, array: Ty) -> bool {
        self.prog.views.is_some() && (array.elem()).is_some_and(Ty::holds_prims)
    }

    /// Emits `insts`, which work on `array` as its type says it is stored;
    /// with `view`, `other` instead when it is not (and `index`, if given, is
    /// one of an element of it).
    pub(super) fn view(
        &mut self,
        view: bool,
        array: Var,
        index: Option<Var>,
        insts: impl Insts,
        other: impl FnOnce(&mut Self, hir::ViewFns),
    ) {
        let Some(fns) = self.prog.views.filter(|_| view) else {
            insts.each(|i| self.emit(i));
            return;
        };
        let (as_typed, not, join) = (self.new_block(), self.new_block(), self.new_block());
        let cond = self.new_var(MTy::Bool);
        self.emit(Inst::TypeTest {
            dst: cond,
            src: array,
            test: TypeTest::RefElems,
        });
        self.terminate(Terminator::Branch {
            cond,
            then: as_typed,
            else_: not,
        });
        self.switch_to(not);
        if let Some(index) = index {
            // (What is read past the end is up to `insts`.)
            let [zero, len] = [(); 2].map(|_| self.new_var(MTy::I32));
            let [from, to] = [(); 2].map(|_| self.new_var(MTy::Bool));
            let (upper, inside) = (self.new_block(), self.new_block());
            self.emit(Inst::Const {
                dst: zero,
                value: Const::I32(0),
            });
            for (cond, op, rhs, then) in
                [(from, CmpOp::Ge, zero, upper), (to, CmpOp::Lt, len, inside)]
            {
                if rhs == len {
                    self.emit(Inst::ArrayLen { dst: len, array });
                }
                self.emit(Inst::Compare {
                    dst: cond,
                    op,
                    ty: MTy::I32,
                    lhs: index,
                    rhs,
                });
                self.terminate(Terminator::Branch {
                    cond,
                    then,
                    else_: as_typed,
                });
                self.switch_to(then);
            }
        }
        other(self, fns);
        self.jump(join);
        self.switch_to(as_typed);
        insts.each(|i| self.emit(i));
        self.jump(join);
        self.switch_to(join);
    }

    /// The array type of a site of (array or tuple) type `site` whose
    /// writes must be checked (see [`Inst::ArrayStoreCheck`]).
    pub(super) fn store_check(&mut self, site: Ty) -> Option<u32> {
        let site = site.without_ext();
        let elem = match site.kind() {
            hir::TyKind::Array(e) => e,
            _ => return None,
        };
        needs_store_check(*elem).then(|| self.tables.array_type_of(site))
    }

    /// The array type of the tuples of class `class` when they are stored
    /// as arrays (see [`Ty::tuple_array`]).
    pub(super) fn tuple_class_array(&self, class: u32) -> Option<Ty> {
        self.prog.classes[class as usize].tuple?.tuple_array()
    }
}
