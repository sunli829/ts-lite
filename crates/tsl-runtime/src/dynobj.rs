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

use std::collections::HashMap;

use crate::{array::PRIM_REF, ElemLayout, Heap, Raw};

/// Size of a dynamic object.
pub(crate) const DYN_SIZE: usize = 16;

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

    /// The shape of `from`'s properties without `key` (in the same order).
    pub fn without(&mut self, from: u32, key: &str) -> u32 {
        let keys: Vec<String> = self.list[from as usize]
            .keys
            .iter()
            .filter(|k| *k != key)
            .cloned()
            .collect();
        keys.iter().fold(0, |s, k| self.add(s, k))
    }

    /// The slot of `key` in `shape`.
    pub fn slot(&self, shape: u32, key: &str) -> Option<u32> {
        self.list[shape as usize].index.get(key).copied()
    }

    /// The property names of `shape`, in slot order.
    pub fn keys(&self, shape: u32) -> &[String] {
        &self.list[shape as usize].keys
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

/// Sets the shape and slots of a dynamic object.
///
/// # Safety
///
/// `obj` must be a live dynamic object and `slots` an array of references
/// matching `shape`.
pub unsafe fn set_dyn(obj: Raw, shape: u32, slots: Raw) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        (*(obj as *mut tsl_gc::ObjHeader)).aux = shape;
        *((obj as *mut u8).add(8) as *mut u64) = slots;
    }
}
