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

#[derive(Debug, Default)]
struct Shape {
    keys: Vec<String>,
    index: HashMap<String, u32>,
    /// Shape after adding a property.
    next: HashMap<String, u32>,
}

/// The shapes of a heap's dynamic objects; shape 0 has no properties.
#[derive(Debug)]
pub struct Shapes {
    list: Vec<Shape>,
}

impl Default for Shapes {
    fn default() -> Self {
        Self {
            list: vec![Shape::default()],
        }
    }
}

impl Shapes {
    /// The shape after adding `key` to `from`.
    pub fn add(&mut self, from: u32, key: &str) -> u32 {
        if let Some(&s) = self.list[from as usize].next.get(key) {
            return s;
        }
        let mut keys = self.list[from as usize].keys.clone();
        keys.push(key.to_string());
        let index = keys
            .iter()
            .enumerate()
            .map(|(i, k)| (k.clone(), i as u32))
            .collect();
        let id = self.list.len() as u32;
        self.list.push(Shape {
            keys,
            index,
            next: HashMap::new(),
        });
        self.list[from as usize].next.insert(key.to_string(), id);
        id
    }

    /// The slot of `key` in `shape`.
    pub fn slot(&self, shape: u32, key: &str) -> Option<u32> {
        self.list[shape as usize].index.get(key).copied()
    }

    /// The property names of `shape`, in slot order.
    pub fn keys(&self, shape: u32) -> &[String] {
        &self.list[shape as usize].keys
    }

    /// Property `key` of objects of `shape`.
    pub fn prop(&self, shape: u32, key: &str) -> Option<DynProp> {
        if let Some(slot) = self.slot(shape, key) {
            return Some(DynProp::Data(slot));
        }
        let get = self.slot(shape, &format!("{GETTER_KEY}{key}"));
        let set = self.slot(shape, &format!("{SETTER_KEY}{key}"));
        (get.is_some() || set.is_some()).then_some(DynProp::Accessor { get, set })
    }

    /// The properties of objects of `shape` in the order they were added
    /// (with `hidden`, also those that are not enumerable).
    pub fn props(&self, shape: u32, hidden: bool) -> Vec<(String, DynProp)> {
        let mut out: Vec<(String, DynProp)> = Vec::new();
        for k in self.keys(shape) {
            if k.starts_with(HIDDEN_KEY) {
                continue;
            }
            let name = k
                .strip_prefix(GETTER_KEY)
                .or_else(|| k.strip_prefix(SETTER_KEY))
                .unwrap_or(k);
            if out.iter().any(|(n, _)| n == name) {
                continue;
            }
            if !hidden && self.slot(shape, &format!("{HIDDEN_KEY}{name}")).is_some() {
                continue;
            }
            if let Some(p) = self.prop(shape, name) {
                out.push((name.to_string(), p));
            }
        }
        out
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
            let gone = [
                key.to_string(),
                format!("{GETTER_KEY}{key}"),
                format!("{SETTER_KEY}{key}"),
                format!("{HIDDEN_KEY}{key}"),
            ];
            let keys = self.shapes.keys(shape).to_vec();
            if !keys.iter().any(|k| gone.contains(k)) {
                return false;
            }
            let slots = dyn_slots(obj);
            let mut next = 0;
            let mut kept = 0u32;
            for (i, k) in keys.iter().enumerate() {
                if gone.contains(k) {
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
