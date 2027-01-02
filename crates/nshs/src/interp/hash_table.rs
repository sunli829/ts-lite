//! What the interpreter does for a `Map` in one step instead of in the loops
//! of the prelude: looking a key up, and filling the table.
//!
//! A table (`slots`) has a power of two of places, each with the index of an
//! entry, -1 (empty) or -2 (its entry was deleted). The place of a key is
//! that of its hash or the next free one. Maps of a few entries have none.
//!
//! (None of these are inlined: the function that calls them runs for every
//! function of the runtime the bytecode calls, and would save more registers.)

use crate::{
    interp::{dynamic::to_f64, value::value_eq},
    runtime::{
        array_get_unchecked, array_len, array_set_u32_unchecked, hash_num, layout_of,
        missing_value, prim_missing, str_eq, Heap, Raw, RuntimeError, ValueKind, NULL, PRIM_BOOL,
        PRIM_F64, PRIM_REF, UNDEFINED,
    },
};

const EMPTY: i32 = -1;

/// The entry whose key is the number `key`, or `-1 - slot` for the place in
/// `slots` a new one goes to (-1 without slots).
///
/// # Safety
///
/// `table` must be live arrays of `heap`: `slots`, an `i32[]`, the keys, and
/// a `boolean[]` as long as them.
#[inline(never)]
pub(super) unsafe fn find_num(heap: &Heap, table: [Raw; 3], key: f64) -> i32 {
    let hash = hash_num(key);
    let same = |x: f64| x == key || x.is_nan() && key.is_nan();
    // SAFETY: guaranteed by the caller.
    unsafe {
        match layout_of(table[1]).prim {
            PRIM_F64 => find(table, hash, |x| {
                same(f64::from_bits(x)) && prim_missing(PRIM_F64, x).is_none()
            }),
            PRIM_REF => find(table, hash, |x| number_in(heap, x).is_some_and(same)),
            _ => find(table, hash, |_| false),
        }
    }
}

/// As [`find_num`], for any `key`.
///
/// # Safety
///
/// As there; `key` must be a live value.
#[inline(never)]
pub(super) unsafe fn find_value(heap: &mut Heap, table: [Raw; 3], key: Raw) -> i32 {
    // SAFETY: guaranteed by the caller.
    unsafe {
        if let Some(key) = number_in(heap, key) {
            return find_num(heap, table, key);
        }
        let hash = hash_value(heap, key);
        let (heap, kind) = (&*heap, heap.kind_of(key));
        match (layout_of(table[1]).prim, kind) {
            (PRIM_REF, ValueKind::Str) => find(table, hash, |x| {
                x == key || heap.kind_of(x) == ValueKind::Str && str_eq(x, key)
            }),
            (PRIM_REF, _) => find(table, hash, |x| value_eq(heap, x, key)),
            // (Booleans, or numbers, of which some are missing.)
            (prim, ValueKind::Undefined | ValueKind::Null) => {
                let missing = missing_value(prim, key == NULL);
                find(table, hash, |x| Some(x) == missing)
            }
            (PRIM_BOOL, ValueKind::Prim(PRIM_BOOL)) => {
                let key = boxed(key) & 1;
                find(table, hash, |x| x == key)
            }
            _ => find(table, hash, |_| false),
        }
    }
}

/// As [`find_num`], for the object `key` of a `WeakMap`, whose entries are
/// ephemerons.
///
/// # Safety
///
/// As there; `key` must be a live value.
#[inline(never)]
pub(super) unsafe fn find_weak(heap: &mut Heap, table: [Raw; 3], key: Raw) -> i32 {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let hash = hash_value(heap, key);
        // (Two values of one function without variables are the same.)
        let function =
            matches!(heap.kind_of(key), ValueKind::Object(ty) if heap.is_closure_type(ty));
        let heap = &*heap;
        // (None where an entry was deleted.)
        find(table, hash, |x| {
            x != UNDEFINED && {
                let other = Heap::ephemeron_key(x);
                other == key || function && value_eq(heap, other, key)
            }
        })
    }
}

/// Adds the `items` from `from` on that are not among the keys yet, as long
/// as there is room in `slots`; gives the first one left.
///
/// # Safety
///
/// As there; `items` must be a live array stored as the keys are.
#[inline(never)]
pub(super) unsafe fn add_all(
    heap: &mut Heap,
    table: [Raw; 3],
    items: Raw,
    from: i32,
) -> Result<i32, RuntimeError> {
    let [slots, keys, live] = table;
    // SAFETY: guaranteed by the caller.
    unsafe {
        let prim = layout_of(keys).prim;
        for i in from as u32..array_len(items) {
            let count = array_len(keys);
            if (count + 1) * 2 > array_len(slots) || layout_of(items).prim != prim {
                return Ok(i as i32);
            }
            let mut item = array_get_unchecked(items, i);
            let at = match prim {
                PRIM_F64 if prim_missing(prim, item).is_none() => {
                    let number = f64::from_bits(item);
                    // (A key is 0 for -0.)
                    item = (number + 0.0).to_bits();
                    find_num(heap, table, number)
                }
                PRIM_REF if number_in(heap, item) != Some(0.0) => find_value(heap, table, item),
                _ => return Ok(i as i32),
            };
            if at < 0 {
                array_set_u32_unchecked(slots, (-1 - at) as u32, count.into());
                heap.array_push(keys, item)?;
                heap.array_push(live, 1)?;
            }
        }
        Ok(array_len(items) as i32)
    }
}

/// What a box holds.
unsafe fn boxed(value: Raw) -> Raw {
    // SAFETY: guaranteed by the caller.
    unsafe { *((value as *const u8).add(8) as *const Raw) }
}

/// The number in the box `value`.
unsafe fn number_in(heap: &Heap, value: Raw) -> Option<f64> {
    // SAFETY: guaranteed by the caller: a live value.
    match unsafe { heap.kind_of(value) } {
        ValueKind::Prim(PRIM_BOOL) => None,
        // SAFETY: it is a box.
        ValueKind::Prim(prim) => Some(to_f64(prim, unsafe { boxed(value) })),
        _ => None,
    }
}

/// The hash the prelude's `__hash` gives for the key `value`.
unsafe fn hash_value(heap: &mut Heap, value: Raw) -> Raw {
    // SAFETY: guaranteed by the caller: a live value.
    unsafe {
        match heap.kind_of(value) {
            ValueKind::Prim(PRIM_BOOL) => hash_num((boxed(value) & 1) as f64),
            _ => heap.hash_value(value),
        }
    }
}

/// Makes `slots`, a new `i32[]`, the table of `keys`, none of them deleted,
/// with `places` places.
///
/// # Safety
///
/// Both must be live arrays of `heap`, `places` a power of two greater than
/// the number of keys.
#[inline(never)]
pub(super) unsafe fn fill(heap: &mut Heap, slots: Raw, keys: Raw, places: u32) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let prim = layout_of(keys).prim;
        let hash_of = |heap: &mut Heap, key: Raw| match (prim, prim_missing(prim, key)) {
            (PRIM_REF, _) => hash_value(heap, key),
            (_, Some(missing)) => hash_value(heap, missing),
            (_, None) => hash_num(to_f64(prim, key)),
        };
        let table = heap.array_fill_i32(slots, places, EMPTY);
        let mask = places - 1;
        for i in 0..array_len(keys) {
            let mut at = hash_of(heap, array_get_unchecked(keys, i)) as u32 & mask;
            while *table.add(at as usize) != EMPTY {
                at = (at + 1) & mask;
            }
            *table.add(at as usize) = i as i32;
        }
    }
}

/// The index of the entry of hash `hash` whose key is the `same`, or the
/// place for it (see [`find_num`]).
#[inline(always)]
unsafe fn find([slots, keys, live]: [Raw; 3], hash: Raw, same: impl Fn(Raw) -> bool) -> i32 {
    // SAFETY: guaranteed by the callers; the entries in the table are those
    // of the keys.
    unsafe {
        let places = array_len(slots);
        if places == 0 {
            let found = (0..array_len(keys))
                .find(|&i| same(array_get_unchecked(keys, i)) && array_get_unchecked(live, i) != 0);
            return found.map_or(-1, |i| i as i32);
        }
        let mask = places - 1;
        let mut at = hash as u32 & mask;
        let mut free = None;
        loop {
            let entry = array_get_unchecked(slots, at) as u32 as i32;
            if entry == EMPTY {
                return -1 - free.unwrap_or(at) as i32;
            }
            if entry < 0 {
                free = free.or(Some(at));
            } else if same(array_get_unchecked(keys, entry as u32)) {
                return entry;
            }
            at = (at + 1) & mask;
        }
    }
}
