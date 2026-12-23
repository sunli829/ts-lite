//! Dictionaries (`Record<string, T>`, design doc 1.2.2): hash tables with
//! string keys whose values keep the representation of `T` (not boxed).
//!
//! ```text
//! dictionary object (aux = number of live entries)
//! +8  keys:    array of strings, in insertion order (0 for deleted)
//! +16 values:  array of T, parallel to keys
//! +24 index:   array of i32 slots (open addressing, linear probing):
//!              an entry number, EMPTY or DELETED
//! ```
//!
//! Like Python's `dict`: iteration follows insertion order.

use crate::{
    array_get, array_len, array_set, string::flat_units, ElemLayout, Heap, Raw, Units, PRIM_REF,
};

pub(crate) const DICT_SIZE: usize = 32;

const EMPTY: u32 = u32::MAX;
const DELETED: u32 = u32::MAX - 1;

const KEYS: ElemLayout = ElemLayout {
    size: crate::REF_SIZE,
    is_ref: true,
    prim: PRIM_REF,
};
const INDEX: ElemLayout = ElemLayout {
    size: 4,
    is_ref: false,
    prim: 2,
};

/// The units of a stored key (keys are stored flat).
///
/// # Safety
///
/// `k` must be a live key of a dictionary.
unsafe fn key_units<'a>(k: Raw) -> Units<'a> {
    // SAFETY: guaranteed by the caller.
    unsafe { flat_units(k).expect("dictionary keys are flat") }
}

/// # Safety
///
/// `d` must be a live dictionary.
unsafe fn parts(d: Raw) -> (Raw, Raw, Raw) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let p = d as *const u64;
        (*p.add(1), *p.add(2), *p.add(3))
    }
}

/// # Safety
///
/// `d` must be a live dictionary.
unsafe fn set_parts(d: Raw, keys: Raw, values: Raw, index: Raw) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let p = d as *mut u64;
        *p.add(1) = keys;
        *p.add(2) = values;
        *p.add(3) = index;
    }
}

/// The index slot holding `key` (`Ok`), or the slot where it would be
/// inserted (`Err`).
///
/// # Safety
///
/// `d` must be a live dictionary.
unsafe fn find(d: Raw, key: Units<'_>) -> Result<(u32, u32), u32> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let (keys, _, index) = parts(d);
        let cap = array_len(index) as u64;
        let mut i = key.hash() % cap;
        let mut insert = None;
        loop {
            let e = array_get(index, i as i64).expect("in bounds") as u32;
            match e {
                EMPTY => return Err(insert.unwrap_or(i as u32)),
                DELETED => {
                    insert.get_or_insert(i as u32);
                }
                e => {
                    let k = array_get(keys, e as i64).expect("in bounds");
                    if k != 0 && key_units(k).eq_units(&key) {
                        return Ok((i as u32, e));
                    }
                }
            }
            i = (i + 1) % cap;
        }
    }
}

impl Heap {
    /// An empty dictionary whose values have `layout`.
    pub fn alloc_dict(&mut self, layout: ElemLayout) -> Raw {
        let keys = self.alloc_array(KEYS, 0);
        let values = self.alloc_array(layout, 0);
        let index = self.new_index(8);
        let d = self.gc.alloc(self.dict_ty, DICT_SIZE, 0).as_ptr() as Raw;
        // SAFETY: a new dictionary.
        unsafe { set_parts(d, keys, values, index) };
        d
    }

    fn new_index(&mut self, cap: u32) -> Raw {
        let index = self.alloc_array(INDEX, cap);
        for i in 0..cap {
            // SAFETY: `i` is in bounds.
            unsafe { array_set(index, i as i64, EMPTY as Raw) };
        }
        index
    }

    /// Whether `raw` is a dictionary.
    ///
    /// # Safety
    ///
    /// `raw` must be a live object of this heap.
    pub unsafe fn is_dict(&self, raw: Raw) -> bool {
        // SAFETY: guaranteed by the caller.
        unsafe { crate::type_id_of(raw) == self.dict_ty.0 }
    }

    /// Sets `d[key] = value`.
    ///
    /// # Safety
    ///
    /// `d` must be a live dictionary, `key` a live string, and `value` a
    /// raw value of the dictionary's value type.
    pub unsafe fn dict_set(&mut self, d: Raw, key: Raw, value: Raw) {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let key = self.flatten(key);
            match find(d, key_units(key)) {
                Ok((_, e)) => {
                    let (_, values, _) = parts(d);
                    self.array_set_shaded(values, e as i64, value);
                }
                Err(slot) => {
                    let (keys, values, index) = parts(d);
                    let e = array_len(keys);
                    // (A dictionary cannot reach `MAX_ARRAY_LENGTH`
                    // entries: its index would exhaust memory first.)
                    let pushed = self
                        .array_push(keys, key)
                        .and(self.array_push(values, value));
                    debug_assert!(pushed.is_ok(), "dictionary size");
                    array_set(index, slot as i64, e as Raw);
                    let count = crate::aux_of(d) + 1;
                    (*(d as *mut tsl_gc::ObjHeader)).aux = count;
                    // Keep the index at most 2/3 full (counting deleted
                    // entries, which still occupy slots).
                    if (e as u64 + 1) * 3 > array_len(index) as u64 * 2 {
                        self.rebuild(d);
                    }
                }
            }
        }
    }

    /// Compacts the entries and rebuilds the index.
    ///
    /// # Safety
    ///
    /// `d` must be a live dictionary.
    unsafe fn rebuild(&mut self, d: Raw) {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let (keys, values, _) = parts(d);
            let live: Vec<(Raw, Raw)> = (0..array_len(keys) as i64)
                .filter_map(|i| {
                    let k = array_get(keys, i).expect("in bounds");
                    (k != 0).then(|| (k, array_get(values, i).expect("in bounds")))
                })
                .collect();
            let layout = crate::array::layout_of(values);
            let new_keys = self.alloc_array(KEYS, live.len() as u32);
            let new_values = self.alloc_array(layout, live.len() as u32);
            let cap = ((live.len() as u32 * 2).max(8)).next_power_of_two();
            let index = self.new_index(cap);
            for (e, (k, v)) in live.iter().enumerate() {
                array_set(new_keys, e as i64, *k);
                array_set(new_values, e as i64, *v);
                let mut i = key_units(*k).hash() % cap as u64;
                while array_get(index, i as i64).expect("in bounds") as u32 != EMPTY {
                    i = (i + 1) % cap as u64;
                }
                array_set(index, i as i64, e as Raw);
            }
            set_parts(d, new_keys, new_values, index);
            for part in [new_keys, new_values, index] {
                self.gc.write_barrier(d, part);
            }
        }
    }
}

/// `d[key]`, if present (a raw value of the value type).
///
/// # Safety
///
/// `d` must be a live dictionary.
pub unsafe fn dict_get(d: Raw, key: Units<'_>) -> Option<Raw> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let (_, e) = find(d, key).ok()?;
        let (_, values, _) = parts(d);
        array_get(values, e as i64)
    }
}

/// Removes `key`; returns whether it was present.
///
/// # Safety
///
/// `d` must be a live dictionary.
pub unsafe fn dict_delete(d: Raw, key: Units<'_>) -> bool {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let Ok((slot, e)) = find(d, key) else {
            return false;
        };
        let (keys, values, index) = parts(d);
        array_set(keys, e as i64, 0);
        array_set(values, e as i64, 0);
        array_set(index, slot as i64, DELETED as Raw);
        (*(d as *mut tsl_gc::ObjHeader)).aux -= 1;
        true
    }
}

/// The element tag of the dictionary's values ([`ElemLayout::prim`]).
///
/// # Safety
///
/// `d` must be a live dictionary.
pub unsafe fn dict_value_prim(d: Raw) -> u8 {
    // SAFETY: guaranteed by the caller.
    unsafe { crate::array_prim(parts(d).1) }
}

/// The keys (0 for deleted entries) and values arrays of `d`, parallel.
///
/// # Safety
///
/// `d` must be a live dictionary.
pub unsafe fn dict_entries(d: Raw) -> (Raw, Raw) {
    // SAFETY: guaranteed by the caller.
    let (keys, values, _) = unsafe { parts(d) };
    (keys, values)
}

impl Heap {
    /// The keys of `d` in insertion order, as a new `string[]`.
    ///
    /// # Safety
    ///
    /// `d` must be a live dictionary.
    pub unsafe fn dict_keys(&mut self, d: Raw) -> Raw {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let (keys, _, _) = parts(d);
            let live: Vec<Raw> = (0..array_len(keys) as i64)
                .map(|i| array_get(keys, i).expect("in bounds"))
                .filter(|k| *k != 0)
                .collect();
            let out = self.alloc_array(KEYS, live.len() as u32);
            for (i, k) in live.iter().enumerate() {
                array_set(out, i as i64, *k);
            }
            out
        }
    }
}
