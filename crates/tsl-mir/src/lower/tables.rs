//! The program's tables: strings, casts, array types.

use std::rc::Rc;

use tsl_diagnostics::map::{HashMap, HashSet};
use tsl_hir as hir;
use tsl_hir::Ty;

use super::{
    casts::{cast_slot, Casts},
    layout::{elem_kind, ClassIndex},
};
use crate::*;

/// What the functions of a program add to its tables.
pub(super) struct Tables {
    /// Functions of closures whose type has a rest parameter.
    pub(super) rest_funcs: Vec<u32>,
    /// Functions of closures, and the closures' types ([`Self::fn_types`]).
    pub(super) closure_types: Vec<(u32, u32)>,
    /// The index of each function type of a closure or a type test.
    fn_types: HashMap<Ty, u32>,
    /// See [`Program::strings`].
    pub(super) strings: Vec<String>,
    string_index: HashMap<String, u32>,
    /// Targets of checked casts (shared by all functions too).
    pub(super) casts: Casts,
    /// Inline cache sites allocated so far.
    pub(super) n_ics: u32,
    /// See [`ClassLayout::assigned`], by class and field.
    pub(super) assigned: HashSet<(u32, u32)>,
    /// Property names of dynamic object literals.
    pub(super) key_lists: Vec<Vec<StrId>>,
    /// See [`Program::array_types`], by element type (or tuple type, for
    /// tuples stored as arrays whose elements have different types).
    pub(super) array_types: Vec<crate::ArrayType>,
    array_index: HashMap<Ty, u32>,
    tuple_index: HashMap<Ty, u32>,
    /// By array type: its element type, or its tuple type.
    array_tys: Vec<Ty>,
}

impl Tables {
    pub(crate) fn new(classes: Rc<ClassIndex>) -> Self {
        Self {
            rest_funcs: Vec::new(),
            closure_types: Vec::new(),
            fn_types: HashMap::default(),
            strings: Vec::new(),
            string_index: HashMap::default(),
            casts: Casts::new(classes),
            n_ics: 0,
            assigned: HashSet::default(),
            key_lists: Vec::new(),
            array_types: Vec::new(),
            array_index: HashMap::default(),
            tuple_index: HashMap::default(),
            array_tys: Vec::new(),
        }
    }

    /// The index of function type `t` (see [`TypeTest::FnType`]).
    pub(crate) fn fn_type(&mut self, t: Ty) -> u32 {
        let next = self.fn_types.len() as u32;
        *self.fn_types.entry(t).or_insert(next)
    }

    /// The index of array type `arr` in [`Program::array_types`] (a
    /// `readonly` array has the type of the array it views).
    pub(crate) fn array_type(&mut self, arr: Ty) -> u32 {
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
    pub(crate) fn array_type_of(&mut self, t: Ty) -> u32 {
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
    pub(crate) fn array_checks(&mut self, prog: &hir::Program) {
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

    pub(crate) fn intern(&mut self, s: &str) -> StrId {
        if let Some(&i) = self.string_index.get(s) {
            return StrId(i);
        }
        let i = self.strings.len() as u32;
        self.strings.push(s.to_string());
        self.string_index.insert(s.to_string(), i);
        StrId(i)
    }
}
