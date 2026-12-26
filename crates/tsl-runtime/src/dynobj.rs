//! Dynamic objects (design doc 3.9): objects created from literals in an
//! `any` context, whose properties can be added and deleted.
//!
//! ```text
//! dynamic object                 slots: an array of references
//! +0 header (aux = shape id)     (the property values, as `any`)
//! +8 slots array
//! ```
//!
//! A shape (hidden class) maps property names to slot indices. Objects that
//! got the same properties in the same order share a shape: adding a
//! property follows a transition. Deleting one moves the object to the
//! shape of its remaining properties.
//!
//! An accessor property `x` has slots `#get:x` and `#set:x` holding its
//! getter and setter, so that inline caches of `x`, which only ever see
//! data slots, miss it. `#hidden:x` marks property `x` as not enumerable.
//!
//! Every other object (class instances, object literals, arrays,
//! functions) can get properties beyond its layout: they are kept in a
//! dynamic object of its own, its *dynamic area* (design doc 11.17; see
//! [`Heap::ext_area`]).

use std::collections::HashMap;

use crate::{array::PRIM_REF, ElemLayout, Heap, Raw};

/// Size of a dynamic object.
pub(crate) const DYN_SIZE: usize = 16;

/// Slot name prefix of the getter of an accessor property.
pub const GETTER_KEY: &str = "#get:";
/// Slot name prefix of the setter of an accessor property.
pub const SETTER_KEY: &str = "#set:";
/// Slot name prefix marking a property as not enumerable.
pub const HIDDEN_KEY: &str = "#hidden:";

/// A property of a dynamic object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DynProp {
    /// A data property: its slot.
    Data(u32),
    /// An accessor property: the slots of its getter and setter.
    Accessor { get: Option<u32>, set: Option<u32> },
}

/// The names of the slots of shapes that extend one another.
#[derive(Debug, Clone, Default)]
struct Names {
    keys: Vec<String>,
    index: HashMap<String, u32>,
}

#[derive(Debug, Default)]
struct Shape {
    /// Its names: the first `len` of these ([`Shapes::names`]).
    names: u32,
    len: u32,
    /// The shape it adds a property to.
    parent: u32,
    /// Whether its slots are all data properties that are enumerable.
    plain: bool,
    /// Shape after adding a property.
    next: HashMap<String, u32>,
}

/// The shapes of a heap's dynamic objects; shape 0 has no properties.
#[derive(Debug)]
pub struct Shapes {
    list: Vec<Shape>,
    /// A shape that is the first to extend another shares its names, so an
    /// object of `n` properties made one by one costs `n`, not `n` squared.
    names: Vec<Names>,
}

impl Default for Shapes {
    fn default() -> Self {
        Self {
            list: vec![Shape {
                plain: true,
                ..Shape::default()
            }],
            names: vec![Names::default()],
        }
    }
}

impl Shapes {
    /// The shape after adding `key` to `from`.
    pub fn add(&mut self, from: u32, key: &str) -> u32 {
        let shape = &self.list[from as usize];
        if let Some(&s) = shape.next.get(key) {
            return s;
        }
        let len = shape.len;
        let plain = shape.plain
            && ![GETTER_KEY, SETTER_KEY, HIDDEN_KEY]
                .iter()
                .any(|p| key.starts_with(p));
        let mut names = shape.names;
        let own = &self.names[names as usize];
        if own.keys.len() > len as usize {
            // Another shape extended it.
            let keys = own.keys[..len as usize].to_vec();
            let index = keys
                .iter()
                .enumerate()
                .map(|(i, k)| (k.clone(), i as u32))
                .collect();
            names = self.names.len() as u32;
            self.names.push(Names { keys, index });
        }
        let own = &mut self.names[names as usize];
        own.keys.push(key.to_string());
        own.index.insert(key.to_string(), len);
        let id = self.list.len() as u32;
        self.list.push(Shape {
            names,
            len: len + 1,
            parent: from,
            plain,
            next: HashMap::new(),
        });
        self.list[from as usize].next.insert(key.to_string(), id);
        id
    }

    /// The slot of `key` in `shape`.
    pub fn slot(&self, shape: u32, key: &str) -> Option<u32> {
        let shape = &self.list[shape as usize];
        let slot = *self.names[shape.names as usize].index.get(key)?;
        (slot < shape.len).then_some(slot)
    }

    /// The property names of `shape`, in slot order.
    pub fn keys(&self, shape: u32) -> &[String] {
        let shape = &self.list[shape as usize];
        &self.names[shape.names as usize].keys[..shape.len as usize]
    }

    /// The shape of the first `len` properties of `shape`.
    fn first(&self, mut shape: u32, len: u32) -> u32 {
        while self.list[shape as usize].len > len {
            shape = self.list[shape as usize].parent;
        }
        shape
    }

    /// Property `key` of objects of `shape`.
    pub fn prop(&self, shape: u32, key: &str) -> Option<DynProp> {
        if let Some(slot) = self.slot(shape, key) {
            return Some(DynProp::Data(slot));
        }
        if self.list[shape as usize].plain {
            return None;
        }
        let get = self.slot(shape, &format!("{GETTER_KEY}{key}"));
        let set = self.slot(shape, &format!("{SETTER_KEY}{key}"));
        (get.is_some() || set.is_some()).then_some(DynProp::Accessor { get, set })
    }

    /// The properties of objects of `shape` in the order they were added
    /// (with `hidden`, also those that are not enumerable).
    pub fn props(&self, shape: u32, hidden: bool) -> Vec<(String, DynProp)> {
        let mut out = Vec::new();
        self.each_prop(shape, hidden, &mut |name, p| {
            out.push((name.to_string(), p))
        });
        out
    }

    /// Calls `f` with each of [`Shapes::props`].
    pub fn each_prop(&self, shape: u32, hidden: bool, f: &mut dyn FnMut(&str, DynProp)) {
        let keys = self.keys(shape);
        if self.list[shape as usize].plain {
            for (slot, name) in keys.iter().enumerate() {
                f(name, DynProp::Data(slot as u32));
            }
            return;
        }
        for (slot, k) in keys.iter().enumerate() {
            if k.starts_with(HIDDEN_KEY) {
                continue;
            }
            let name = k
                .strip_prefix(GETTER_KEY)
                .or_else(|| k.strip_prefix(SETTER_KEY))
                .unwrap_or(k);
            if !hidden && self.slot(shape, &format!("{HIDDEN_KEY}{name}")).is_some() {
                continue;
            }
            match self.prop(shape, name) {
                // (An accessor is where its first function is.)
                Some(DynProp::Accessor { get, set })
                    if get.into_iter().chain(set).min() != Some(slot as u32) => {}
                Some(p) => f(name, p),
                None => {}
            }
        }
    }
}

impl Heap {
    /// A dynamic object with `keys` and their `values` (`any` values).
    pub fn alloc_dyn(&mut self, keys: &[&str], values: &[Raw]) -> Raw {
        let shape = keys.iter().fold(0, |s, k| self.shapes.add(s, k));
        let layout = ElemLayout {
            size: crate::REF_SIZE,
            is_ref: true,
            prim: PRIM_REF,
        };
        let slots = self.alloc_array(layout, values.len() as u32);
        for (i, v) in values.iter().enumerate() {
            // SAFETY: `slots` was just allocated with this many elements.
            unsafe { crate::array_set(slots, i as i64, *v) };
        }
        let obj = self.gc.alloc(self.dyn_ty, DYN_SIZE, shape).as_ptr() as Raw;
        // SAFETY: the object has room for the slots reference.
        unsafe { *((obj as *mut u8).add(8) as *mut u64) = slots };
        obj
    }

    /// Whether `raw` is a dynamic object.
    ///
    /// # Safety
    ///
    /// `raw` must be a live object of this heap.
    pub unsafe fn is_dyn(&self, raw: Raw) -> bool {
        // SAFETY: guaranteed by the caller.
        unsafe { crate::type_id_of(raw) == self.dyn_ty.0 }
    }

    /// The shapes of dynamic objects.
    pub fn shapes(&mut self) -> &mut Shapes {
        &mut self.shapes
    }
}

/// The shape of a dynamic object.
///
/// # Safety
///
/// `obj` must be a live dynamic object.
pub unsafe fn dyn_shape(obj: Raw) -> u32 {
    // SAFETY: guaranteed by the caller.
    unsafe { crate::aux_of(obj) }
}

/// The slots array of a dynamic object.
///
/// # Safety
///
/// `obj` must be a live dynamic object.
pub unsafe fn dyn_slots(obj: Raw) -> Raw {
    // SAFETY: guaranteed by the caller.
    unsafe { *((obj as *const u8).add(8) as *const u64) }
}

impl Heap {
    /// Property `key` of dynamic object `obj`, enumerable or not.
    ///
    /// # Safety
    ///
    /// `obj` must be a live dynamic object of this heap.
    pub unsafe fn dyn_prop(&self, obj: Raw, key: &str) -> Option<DynProp> {
        // SAFETY: guaranteed by the caller.
        self.shapes.prop(unsafe { dyn_shape(obj) }, key)
    }

    /// The properties of dynamic object `obj` in the order they were added
    /// (with `hidden`, also those that are not enumerable).
    ///
    /// # Safety
    ///
    /// `obj` must be a live dynamic object of this heap.
    pub unsafe fn dyn_props(&self, obj: Raw, hidden: bool) -> Vec<(String, DynProp)> {
        // SAFETY: guaranteed by the caller.
        self.shapes.props(unsafe { dyn_shape(obj) }, hidden)
    }

    /// Calls `f` with the name and value of each enumerable data property
    /// of dynamic object `obj`, in the order they were added.
    ///
    /// # Safety
    ///
    /// `obj` must be a live dynamic object of this heap.
    pub unsafe fn each_dyn_data(&self, obj: Raw, f: &mut dyn FnMut(&str, Raw)) {
        // SAFETY: guaranteed by the caller.
        let (shape, slots) = unsafe { (dyn_shape(obj), dyn_slots(obj)) };
        self.shapes.each_prop(shape, false, &mut |name, p| {
            if let DynProp::Data(slot) = p {
                // SAFETY: a slot of the object.
                let value = unsafe { crate::array_get(slots, slot as i64) };
                f(name, value.unwrap_or(0));
            }
        });
    }

    /// The value of slot `key` of dynamic object `obj` (a data property,
    /// or an accessor's `#get:` / `#set:` slot), if it has it.
    ///
    /// # Safety
    ///
    /// `obj` must be a live dynamic object of this heap.
    pub unsafe fn dyn_slot_value(&self, obj: Raw, key: &str) -> Option<Raw> {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let slot = self.shapes.slot(dyn_shape(obj), key)?;
            crate::array_get(dyn_slots(obj), slot as i64)
        }
    }

    /// Sets slot `key` of dynamic object `obj` to `value` (an `any`
    /// value), adding it when missing.
    ///
    /// # Safety
    ///
    /// `obj` must be a live dynamic object of this heap and `value` a valid
    /// reference value.
    pub unsafe fn dyn_put(
        &mut self,
        obj: Raw,
        key: &str,
        value: Raw,
    ) -> Result<(), crate::RuntimeError> {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let shape = dyn_shape(obj);
            let slots = dyn_slots(obj);
            match self.shapes.slot(shape, key) {
                Some(slot) => {
                    crate::array::array_set_barriered(self, slots, slot, value);
                }
                None => {
                    let next = self.shapes.add(shape, key);
                    self.array_push(slots, value)?;
                    (*(obj as *mut tsl_gc::ObjHeader)).aux = next;
                }
            }
            Ok(())
        }
    }

    /// Removes property `key` (data or accessor, and its enumerability)
    /// of dynamic object `obj`; whether it had it.
    ///
    /// # Safety
    ///
    /// `obj` must be a live dynamic object of this heap.
    pub unsafe fn dyn_delete(&mut self, obj: Raw, key: &str) -> bool {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let shape = dyn_shape(obj);
            let gone: Vec<u32> = if self.shapes.list[shape as usize].plain {
                self.shapes.slot(shape, key).into_iter().collect()
            } else {
                let names = [
                    key.to_string(),
                    format!("{GETTER_KEY}{key}"),
                    format!("{SETTER_KEY}{key}"),
                    format!("{HIDDEN_KEY}{key}"),
                ];
                let slots = names.iter().filter_map(|k| self.shapes.slot(shape, k));
                slots.collect()
            };
            let Some(&first) = gone.iter().min() else {
                return false;
            };
            // (The properties before it stay where they are.)
            let keys = self.shapes.keys(shape)[first as usize..].to_vec();
            let slots = dyn_slots(obj);
            let mut next = self.shapes.first(shape, first);
            let mut kept = first;
            for (i, k) in (first..).zip(&keys) {
                if gone.contains(&i) {
                    continue;
                }
                next = self.shapes.add(next, k);
                let v = crate::array_get(slots, i as i64).unwrap_or(0);
                crate::array::array_set_barriered(self, slots, kept, v);
                kept += 1;
            }
            crate::array::array_truncate(slots, kept);
            (*(obj as *mut tsl_gc::ObjHeader)).aux = next;
            true
        }
    }
}
