//! Places read and written.

use tsl_hir as hir;
use tsl_hir::{Place, Ty};

use super::{
    layout::{elem_kind, mty, needs_store_check},
    FnBuilder,
};
use crate::*;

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
                    let check =
                        needs_store_check(self.index, ty).then(|| self.tables.array_type_of(it.ty));
                    return PlaceRef::Elem {
                        array: object,
                        index,
                        key,
                        elem: elem_kind(arr.elem().expect("array type")),
                        ty: m,
                        check,
                        site: self.tables.array_type_of(it.ty),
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

    /// Assigns `v` to the local variable `dst`. A `never` local (narrowed to
    /// an impossible type, assigned only in dead code) holds an `i32`
    /// placeholder whatever the value's machine type.
    pub(super) fn copy_to_local(&mut self, dst: Var, v: Var) {
        if self.vars[dst.0 as usize] == MTy::I32 && self.vars[v.0 as usize] != MTy::I32 {
            self.emit(Inst::Const {
                dst,
                value: Const::I32(0),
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

    /// The array type of a site of (array or tuple) type `site` whose
    /// writes must be checked (see [`Inst::ArrayStoreCheck`]).
    pub(super) fn store_check(&mut self, site: Ty) -> Option<u32> {
        let elem = match site.kind() {
            hir::TyKind::Array(e) => e,
            _ => return None,
        };
        needs_store_check(self.index, elem).then(|| self.tables.array_type_of(site))
    }

    /// The array type of the tuples of class `class` when they are stored
    /// as arrays (see [`Ty::tuple_array`]).
    pub(super) fn tuple_class_array(&self, class: u32) -> Option<Ty> {
        let c = &self.prog.classes[class as usize];
        if c.kind != hir::ClassKind::Tuple {
            return None;
        }
        Ty::object(c.fields.iter().map(|f| (f.name.clone(), f.ty)).collect()).tuple_array()
    }
}
