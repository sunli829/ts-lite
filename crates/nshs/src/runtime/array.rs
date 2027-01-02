//! Arrays (design doc 3.8).
//!
//! An array is a 24-byte object pointing to a separate element buffer, so
//! that growing the array does not move the array object itself:
//!
//! ```text
//! array object                      buffer object
//! +0  header (aux = length)         +0  header (aux = capacity)
//! +8  buffer pointer (0 if empty)   +8  elements, stored inline by type
//! +16 capacity: u32                     (1, 4 or 8 bytes each)
//! +20 element size: u8
//! +21 elements are references: u8
//! +24 extra: a reference or 0
//! ```
//!
//! The extra reference holds what a special array has besides its
//! elements: the `index` / `input` / `groups` of a regular expression
//! match (`RegExpMatchArray`, C6b).
//!
//! Buffers of reference elements are traced slot by slot (`aux` slots);
//! unused slots are always zero.

use crate::{
    gc::{ObjHeader, HEADER_SIZE},
    runtime::{ErrorKind, Heap, Raw, RuntimeError},
};

pub(crate) const ARRAY_SIZE: usize = 32;

/// Element layout of an array type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElemLayout {
    /// 1, 4 or 8 bytes.
    pub size: u8,
    /// Elements are heap references.
    pub is_ref: bool,
    /// The kind of primitive elements (f64, f32, i32, i64, u8, boolean as
    /// 0..=5), or [`PRIM_REF`] for references; used by `any` code.
    pub prim: u8,
}

/// [`ElemLayout::prim`] of arrays of references.
pub const PRIM_REF: u8 = 0xff;

impl ElemLayout {
    /// Elements that are references: objects, strings, values in boxes.
    pub const REFS: ElemLayout = ElemLayout {
        size: 8,
        is_ref: true,
        prim: PRIM_REF,
    };
}

/// The element layout of an array.
///
/// # Safety
///
/// `arr` must be a live array of a [`Heap`].
pub unsafe fn layout_of(arr: Raw) -> ElemLayout {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let a = &*obj(arr);
        ElemLayout {
            size: a.elem_size,
            is_ref: a.is_ref != 0,
            prim: a.prim,
        }
    }
}

/// The element kind tag of an array ([`ElemLayout::prim`]).
///
/// # Safety
///
/// `arr` must be a live array of a [`Heap`].
pub unsafe fn array_prim(arr: Raw) -> u8 {
    // SAFETY: guaranteed by the caller.
    unsafe { (*obj(arr)).prim }
}

#[repr(C)]
struct ArrayObj {
    header: ObjHeader,
    buffer: u64,
    cap: u32,
    elem_size: u8,
    is_ref: u8,
    prim: u8,
    extra: u64,
}

const _: () = assert!(std::mem::offset_of!(ArrayObj, extra) == 24);

/// Where compiled code finds the parts of an array.
pub mod array_layout {
    /// See [`super::ElemLayout::prim`].
    pub const PRIM: i32 = std::mem::offset_of!(super::ArrayObj, prim) as i32;
}

fn obj(arr: Raw) -> *mut ArrayObj {
    arr as *mut ArrayObj
}

/// The GC type id of arrays without a type of their own (made by the
/// runtime or the host; see [`crate::runtime::Heap::register_array_types`]).
pub const ARRAY_TY: u32 = 1;

/// Gives array `arr` type id `tid` (one of
/// [`crate::runtime::Heap::register_array_types`]) unless it has one. Nothing
/// for `undefined` / `null` (a missing array, e.g. a dictionary entry).
///
/// # Safety
///
/// `arr` must be a live array, `undefined` or `null`.
pub unsafe fn set_array_type(arr: Raw, tid: u32) {
    if crate::runtime::is_nullish(arr) {
        return;
    }
    // SAFETY: guaranteed by the caller; all array type ids are traced
    // alike.
    unsafe {
        let a = &mut *obj(arr);
        if a.header.type_id == ARRAY_TY {
            a.header.type_id = tid;
        }
    }
}

/// Makes `tid` the type id of `arr`, whatever it had.
///
/// # Safety
///
/// `arr` must be a live array, `tid` a type id of arrays.
pub(super) unsafe fn retype_array(arr: Raw, tid: u32) {
    // SAFETY: guaranteed by the caller; all array type ids are traced alike.
    unsafe { (*obj(arr)).header.type_id = tid };
}

/// Takes the capacity of an empty array, so that code that stores in place
/// while there is room asks the runtime first.
///
/// # Safety
///
/// `arr` must be a live, empty array.
pub(super) unsafe fn lock_array(arr: Raw) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let a = &mut *obj(arr);
        (a.buffer, a.cap) = (0, 0);
    }
}

/// The greatest length of an array (JavaScript allows `2^32 - 1`): with
/// it, the sum of two lengths or indices is an `i32` (bounds-check
/// elimination relies on this).
pub const MAX_ARRAY_LENGTH: u32 = 1 << 30;

/// Writes past the end of an array fill the gap with `undefined` up to
/// this index (16M elements); further is a `RangeError`.
pub const MAX_SPARSE_INDEX: u32 = 1 << 24;

/// The error for a length beyond [`MAX_ARRAY_LENGTH`].
fn invalid_length() -> RuntimeError {
    RuntimeError::new(ErrorKind::RangeError, "Invalid array length")
}

/// Length of an array.
///
/// # Safety
///
/// `arr` must be a live array of a [`Heap`].
pub unsafe fn array_len(arr: Raw) -> u32 {
    // SAFETY: guaranteed by the caller.
    unsafe { (*obj(arr)).header.aux }
}

/// Address of element `i` (no bounds check).
///
/// # Safety
///
/// `arr` must be a live array and `i < capacity`.
unsafe fn slot(arr: Raw, i: u32) -> *mut u8 {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let a = &*obj(arr);
        (a.buffer as *mut u8).add(HEADER_SIZE + i as usize * a.elem_size as usize)
    }
}

/// Reads element `i`, without bounds checking.
///
/// # Safety
///
/// `arr` must be a live array of a [`Heap`] and `i < array_len(arr)`.
#[inline(always)]
pub unsafe fn array_get_unchecked(arr: Raw, i: u32) -> Raw {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let a = &*obj(arr);
        read_elem(slot(arr, i), a)
    }
}

/// Reads a 1-byte primitive element (`u8` / `boolean`) without bounds checks.
///
/// # Safety
///
/// `arr` must be a live 1-byte primitive array and `i < array_len(arr)`.
#[inline(always)]
pub unsafe fn array_get_u8_unchecked(arr: Raw, i: u32) -> Raw {
    unsafe {
        let buf = (*obj(arr)).buffer as *const u8;
        *buf.add(HEADER_SIZE + i as usize) as Raw
    }
}

/// Reads a 4-byte primitive element (`i32` / `f32`) without bounds checks.
///
/// # Safety
///
/// `arr` must be a live 4-byte primitive array and `i < array_len(arr)`.
#[inline(always)]
pub unsafe fn array_get_u32_unchecked(arr: Raw, i: u32) -> Raw {
    unsafe {
        let buf = (*obj(arr)).buffer as *const u8;
        *(buf.add(HEADER_SIZE + (i as usize) * 4) as *const u32) as Raw
    }
}

/// Reads an 8-byte primitive element (`f64` / `i64`) without bounds checks.
///
/// # Safety
///
/// `arr` must be a live 8-byte primitive array and `i < array_len(arr)`.
#[inline(always)]
pub unsafe fn array_get_u64_unchecked(arr: Raw, i: u32) -> Raw {
    unsafe {
        let buf = (*obj(arr)).buffer as *const u8;
        *(buf.add(HEADER_SIZE + (i as usize) * 8) as *const u64)
    }
}

/// Writes a 1-byte primitive element (`u8` / `boolean`) without bounds checks
/// or write barrier.
///
/// # Safety
///
/// `arr` must be a live 1-byte primitive array and `i < array_len(arr)`.
#[inline(always)]
pub unsafe fn array_set_u8_unchecked(arr: Raw, i: u32, v: Raw) {
    unsafe {
        let buf = (*obj(arr)).buffer as *mut u8;
        *buf.add(HEADER_SIZE + i as usize) = v as u8;
    }
}

/// Writes a 4-byte primitive element (`i32` / `f32`) without bounds checks or
/// write barrier.
///
/// # Safety
///
/// `arr` must be a live 4-byte primitive array and `i < array_len(arr)`.
#[inline(always)]
pub unsafe fn array_set_u32_unchecked(arr: Raw, i: u32, v: Raw) {
    unsafe {
        let buf = (*obj(arr)).buffer as *mut u8;
        *(buf.add(HEADER_SIZE + (i as usize) * 4) as *mut u32) = v as u32;
    }
}

/// Writes an 8-byte primitive element (`f64` / `i64`) without bounds checks or
/// write barrier.
///
/// # Safety
///
/// `arr` must be a live 8-byte primitive array and `i < array_len(arr)`.
#[inline(always)]
pub unsafe fn array_set_u64_unchecked(arr: Raw, i: u32, v: Raw) {
    unsafe {
        let buf = (*obj(arr)).buffer as *mut u8;
        *(buf.add(HEADER_SIZE + (i as usize) * 8) as *mut u64) = v;
    }
}

/// Reads element `i`, or `None` when out of bounds.
///
/// # Safety
///
/// `arr` must be a live array of a [`Heap`].
pub unsafe fn array_get(arr: Raw, i: i64) -> Option<Raw> {
    // SAFETY: guaranteed by the caller; the index is checked.
    unsafe {
        if i < 0 || i >= array_len(arr) as i64 {
            return None;
        }
        let a = &*obj(arr);
        Some(read_elem(slot(arr, i as u32), a))
    }
}

/// Writes element `i < capacity`, without bounds checking.
///
/// # Safety
///
/// `arr` must be a live array and `i < capacity`.
#[inline(always)]
pub(crate) unsafe fn array_set_unchecked(arr: Raw, i: u32, v: Raw) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        write(slot(arr, i), (*obj(arr)).elem_size, v);
    }
}

/// Writes element `i < length`. Returns false when out of bounds.
///
/// # Safety
///
/// `arr` must be a live array of a [`Heap`].
pub unsafe fn array_set(arr: Raw, i: i64, v: Raw) -> bool {
    // SAFETY: guaranteed by the caller; the index is checked.
    unsafe {
        if i < 0 || i >= array_len(arr) as i64 {
            return false;
        }
        write(slot(arr, i as u32), (*obj(arr)).elem_size, v);
        true
    }
}

/// Sets element `i` (< length) of an array of references, with the write
/// barrier.
///
/// # Safety
///
/// `arr` must be a live array of references of `heap` with more than `i`
/// elements, and `v` a valid reference value.
pub(crate) unsafe fn array_set_barriered(heap: &mut Heap, arr: Raw, i: u32, v: Raw) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        debug_assert!(i < array_len(arr));
        let buf = (*obj(arr)).buffer;
        heap.write_barrier(buf, v);
        write(slot(arr, i), (*obj(arr)).elem_size, v);
    }
}

/// Removes and returns the last element, or `None` when empty.
///
/// # Safety
///
/// `arr` must be a live array of a [`Heap`].
pub unsafe fn array_pop(arr: Raw) -> Option<Raw> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let len = array_len(arr);
        if len == 0 {
            return None;
        }
        let a = &mut *obj(arr);
        let p = slot(arr, len - 1);
        let v = read_elem(p, a);
        // Unused slots stay zero so the collector never sees stale
        // references.
        write(p, a.elem_size, 0);
        a.header.aux = len - 1;
        Some(v)
    }
}

/// Shortens the array to `len` elements (`len` at most its length).
///
/// # Safety
///
/// `arr` must be a live array of a [`Heap`] and `len <= array_len(arr)`.
pub unsafe fn array_truncate(arr: Raw, len: u32) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let old = array_len(arr);
        let elem_size = (*obj(arr)).elem_size;
        for i in len..old {
            // Unused slots stay zero (see `array_pop`).
            write(slot(arr, i), elem_size, 0);
        }
        (*obj(arr)).header.aux = len;
    }
}

/// Lets go of element `i`, which is not read again before it is written
/// (as the slots past the length; nothing for `i` past it).
///
/// # Safety
///
/// `arr` must be a live array of a [`Heap`].
pub unsafe fn array_vacate(arr: Raw, i: u32) {
    // SAFETY: guaranteed by the caller, `i` checked.
    unsafe {
        if i < array_len(arr) {
            write(slot(arr, i), (*obj(arr)).elem_size, 0);
        }
    }
}

/// Moves the `count` elements from `from` on to `to` on (which may
/// overlap); false (nothing is done) when they are not all in the array.
///
/// # Safety
///
/// `arr` must be a live array of a [`Heap`].
pub unsafe fn array_move(arr: Raw, to: u32, from: u32, count: u32) -> bool {
    // SAFETY: guaranteed by the caller; the ranges are checked. (No write
    // barrier: the array has held the elements all along.)
    unsafe {
        let len = u64::from(array_len(arr));
        let end = u64::from(to.max(from)) + u64::from(count);
        if end > len {
            return false;
        }
        if count > 0 {
            let bytes = count as usize * (*obj(arr)).elem_size as usize;
            std::ptr::copy(slot(arr, from), slot(arr, to), bytes);
        }
        true
    }
}

/// Reads one element at `p`.
///
/// # Safety
///
/// `p` must point to an element of the array described by `a`.
#[inline(always)]
unsafe fn read_elem(p: *const u8, a: &ArrayObj) -> Raw {
    // SAFETY: guaranteed by the caller.
    unsafe { read(p, a.elem_size) }
}

/// # Safety
///
/// `p` must point to an element of `size` bytes.
unsafe fn read(p: *const u8, size: u8) -> Raw {
    // SAFETY: guaranteed by the caller; buffers are 8-byte aligned and
    // elements are naturally aligned.
    unsafe {
        match size {
            1 => *p as Raw,
            4 => *(p as *const u32) as Raw,
            _ => *(p as *const u64),
        }
    }
}

/// # Safety
///
/// `p` must point to an element of `size` bytes.
unsafe fn write(p: *mut u8, size: u8, v: Raw) {
    // SAFETY: as for `read`.
    unsafe {
        match size {
            1 => *p = v as u8,
            4 => *(p as *mut u32) = v as u32,
            _ => *(p as *mut u64) = v,
        }
    }
}

/// The index `from` names in an array of `len` elements: truncated, from the
/// end if negative, within `0..=len`, 0 for NaN.
fn index_from(from: f64, len: u32) -> u32 {
    let from = from as i64;
    let from = if from < 0 {
        from.saturating_add(i64::from(len)).max(0)
    } else {
        from
    };
    from.min(i64::from(len)) as u32
}

impl Heap {
    /// Allocates an array of `len` zero elements.
    pub fn alloc_array(&mut self, layout: ElemLayout, len: u32) -> Raw {
        let layout = if layout.is_ref {
            ElemLayout {
                size: crate::runtime::REF_SIZE,
                ..layout
            }
        } else {
            layout
        };
        let arr = self.gc.alloc(self.array_ty, ARRAY_SIZE, 0).as_ptr() as Raw;
        // SAFETY: freshly allocated array object.
        unsafe {
            let a = &mut *obj(arr);
            a.elem_size = layout.size;
            a.is_ref = layout.is_ref as u8;
            a.prim = layout.prim;
        }
        if len > 0 {
            let buffer = self.alloc_buffer(layout, len);
            // SAFETY: as above.
            unsafe {
                let a = &mut *obj(arr);
                a.buffer = buffer;
                a.cap = len;
                a.header.aux = len;
            }
        }
        arr
    }

    /// Allocates a reference array initialized directly from `elems`, avoiding
    /// redundant zero-initialization of the array object and element buffer.
    #[inline]
    /// # Safety
    ///
    /// Each element must be `null`, `undefined` or a live object of this
    /// heap.
    pub(crate) unsafe fn alloc_ref_array_from_slice(&mut self, elems: &[Raw]) -> Raw {
        let len = elems.len() as u32;
        if len == 0 {
            return self.alloc_array(
                ElemLayout {
                    size: crate::runtime::REF_SIZE,
                    is_ref: true,
                    prim: PRIM_REF,
                },
                0,
            );
        }
        // SAFETY: all fields of `ArrayObj` and all `len` buffer slots are
        // initialized immediately below before any safepoint.
        let arr =
            unsafe { self.gc.alloc_scan_uninit(self.array_ty, ARRAY_SIZE, len) }.as_ptr() as Raw;
        let buf_bytes = HEADER_SIZE + len as usize * crate::runtime::REF_SIZE as usize;
        // SAFETY: all `len` slots of the buffer are written below.
        let buffer = unsafe {
            self.gc
                .alloc_scan_uninit(self.ref_buffer_ty, buf_bytes, len)
        }
        .as_ptr() as Raw;
        // SAFETY: freshly allocated array object and ref buffer.
        unsafe {
            let a = &mut *obj(arr);
            a.buffer = buffer;
            a.cap = len;
            a.elem_size = crate::runtime::REF_SIZE;
            a.is_ref = 1;
            a.prim = PRIM_REF;
            a.extra = 0;

            let dst = (buffer as *mut u8).add(HEADER_SIZE);
            std::ptr::copy_nonoverlapping(elems.as_ptr(), dst as *mut u64, elems.len());
        }
        if self.gc.is_marking() {
            for &v in elems {
                // SAFETY: guaranteed by the caller.
                unsafe { self.gc.shade(v) };
            }
        }
        arr
    }

    fn alloc_buffer(&mut self, layout: ElemLayout, cap: u32) -> Raw {
        let ty = if layout.is_ref {
            self.ref_buffer_ty
        } else {
            self.leaf_buffer_ty
        };
        let bytes = HEADER_SIZE + cap as usize * layout.size as usize;
        self.gc.alloc(ty, bytes, cap).as_ptr() as Raw
    }

    /// Allocates a backing buffer for growth/reservation: leaves primitive
    /// (leaf) element slots uninitialized since only `0..len` are ever read,
    /// avoiding redundant zeroing and physical page faults on large arrays.
    fn alloc_buffer_grow(&mut self, layout: ElemLayout, cap: u32) -> Raw {
        let bytes = HEADER_SIZE + cap as usize * layout.size as usize;
        if layout.is_ref {
            self.gc.alloc(self.ref_buffer_ty, bytes, cap).as_ptr() as Raw
        } else {
            self.gc
                .alloc_leaf_uninit(self.leaf_buffer_ty, bytes, cap)
                .as_ptr() as Raw
        }
    }

    /// Assigns `len` to the `length` of `target` (an interface value: an
    /// array or a string). An array is shortened, or grown with `undefined`
    /// (up to [`MAX_SPARSE_INDEX`]); a length that is not a valid array
    /// length is a `RangeError`. A string's length is read-only (`TypeError`,
    /// as in strict mode).
    ///
    /// # Safety
    ///
    /// `target` must be a live array or string of this heap.
    pub unsafe fn set_length(&mut self, target: Raw, len: f64) -> Result<(), RuntimeError> {
        // SAFETY: guaranteed by the caller.
        unsafe {
            if self.kind_of(target) == crate::runtime::ValueKind::Str {
                return Err(RuntimeError::new(
                    ErrorKind::TypeError,
                    format!(
                        "Cannot assign to read only property 'length' of string '{}'",
                        crate::runtime::str_ref(target)
                    ),
                ));
            }
            if !(len >= 0.0 && len <= u32::MAX as f64 && len.fract() == 0.0) {
                return Err(invalid_length());
            }
            let len = len as u32;
            let old = array_len(target);
            if len > old {
                // (Grown: `undefined` in the new slots; see `array_set_grow`.)
                if len > MAX_SPARSE_INDEX {
                    return Err(RuntimeError::new(
                        ErrorKind::RangeError,
                        format!("Cannot grow an array of length {old} to {len}"),
                    ));
                }
                let hole = crate::runtime::missing_elem(layout_of(target).prim).unwrap_or(0);
                self.array_reserve(target, len);
                for _ in old..len {
                    self.array_push(target, hole)?;
                }
                return Ok(());
            }
            array_truncate(target, len);
            Ok(())
        }
    }

    /// Gives `arr` these elements, stored as `layout` says.
    ///
    /// # Safety
    ///
    /// `arr` must be a live array of this heap whose users take elements
    /// stored so, `elems` values of the layout (live objects or 0 for
    /// references).
    pub unsafe fn set_elements(&mut self, arr: Raw, layout: ElemLayout, elems: &[Raw]) {
        let len = elems.len() as u32;
        let from = self.alloc_array(layout, len);
        // SAFETY: a new array of the length, with a buffer of its own.
        unsafe {
            for (i, &x) in elems.iter().enumerate() {
                self.array_set_shaded(from, i as i64, x);
            }
            let (a, from) = (&mut *obj(arr), &mut *obj(from));
            a.buffer = std::mem::take(&mut from.buffer);
            a.cap = std::mem::take(&mut from.cap);
            a.header.aux = std::mem::take(&mut from.header.aux);
            (a.elem_size, a.is_ref, a.prim) = (from.elem_size, from.is_ref, from.prim);
            if a.buffer != 0 {
                self.gc.write_barrier(arr, a.buffer);
            }
        }
    }

    /// Ensures `arr` has backing capacity for at least `min_cap` elements.
    ///
    /// # Safety
    ///
    /// `arr` must be a live array of this heap.
    pub unsafe fn array_reserve(&mut self, arr: Raw, min_cap: u32) {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let (len, cap, layout) = {
                let a = &*obj(arr);
                (
                    a.header.aux,
                    a.cap,
                    ElemLayout {
                        size: a.elem_size,
                        is_ref: a.is_ref != 0,
                        prim: a.prim,
                    },
                )
            };
            let min_cap = min_cap.min(MAX_ARRAY_LENGTH);
            if min_cap <= cap || cap == 0 && self.is_locked_array(arr) {
                return;
            }
            let buffer = self.alloc_buffer_grow(layout, min_cap);
            let a = &mut *obj(arr);
            if a.buffer != 0 && len > 0 {
                std::ptr::copy_nonoverlapping(
                    (a.buffer as *const u8).add(HEADER_SIZE),
                    (buffer as *mut u8).add(HEADER_SIZE),
                    len as usize * layout.size as usize,
                );
            }
            a.buffer = buffer;
            a.cap = min_cap;
            self.gc.write_barrier(arr, buffer);
        }
    }

    /// Appends the elements `from..end` of `other`; false (nothing is done)
    /// when it has no such elements or they are stored in another way.
    ///
    /// # Safety
    ///
    /// `arr` and `other` must be live arrays of this heap, the elements of
    /// `other` such as `arr` may hold.
    pub unsafe fn array_append(
        &mut self,
        arr: Raw,
        other: Raw,
        from: u32,
        end: u32,
    ) -> Result<bool, RuntimeError> {
        // SAFETY: guaranteed by the caller; the range is checked, and the
        // slots written are within the capacity.
        unsafe {
            let layout = layout_of(arr);
            if layout != layout_of(other) || end > array_len(other) {
                return Ok(false);
            }
            let count = end.saturating_sub(from);
            if count == 0 {
                return Ok(true);
            }
            if (*obj(arr)).cap == 0 {
                self.check_array_grows(arr)?;
            }
            let len = array_len(arr);
            let total = len + count;
            if total > MAX_ARRAY_LENGTH {
                return Err(invalid_length());
            }
            let cap = (*obj(arr)).cap;
            if total > cap {
                // (Exactly for a new array: a copy is seldom added to.)
                let grown = if len == 0 { 0 } else { cap.saturating_mul(2) };
                self.array_reserve(arr, grown.clamp(total, MAX_ARRAY_LENGTH));
            }
            let at = slot(arr, len);
            let bytes = count as usize * layout.size as usize;
            std::ptr::copy_nonoverlapping(slot(other, from), at, bytes);
            (*obj(arr)).header.aux = total;
            if layout.is_ref {
                let added = std::slice::from_raw_parts(at as *const u64, count as usize);
                self.gc.write_barrier_all((*obj(arr)).buffer, added);
            }
            Ok(true)
        }
    }

    /// Appends the elements of `other` to an `any[]` (`ArrayAppendAny`);
    /// false (nothing is done) unless it is an array of references, which are
    /// the same as `any` values.
    ///
    /// # Safety
    ///
    /// `arr` must be a live `any[]` of this heap, `other` any live value.
    pub unsafe fn array_append_any(&mut self, arr: Raw, other: Raw) -> Result<bool, RuntimeError> {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let is_array = self.kind_of(other) == crate::runtime::ValueKind::Array;
            if !is_array || layout_of(other) != ElemLayout::REFS {
                return Ok(false);
            }
            self.array_append(arr, other, 0, array_len(other))
        }
    }

    /// Whether `arr` has elements and all of them are strings.
    ///
    /// # Safety
    ///
    /// `arr` must be a live array of this heap.
    pub unsafe fn array_is_text(&self, arr: Raw) -> bool {
        // SAFETY: guaranteed by the caller; the elements are within the
        // length.
        unsafe {
            let len = array_len(arr) as usize;
            len > 0 && layout_of(arr) == ElemLayout::REFS && {
                let elems = std::slice::from_raw_parts(slot(arr, 0) as *const Raw, len);
                (elems.iter()).all(|&x| self.kind_of(x) == crate::runtime::ValueKind::Str)
            }
        }
    }

    /// Sorts `arr`, an array of strings, by their code units
    /// (`ArraySortText`).
    ///
    /// # Safety
    ///
    /// `arr` must be a live array of this heap for which
    /// [`Heap::array_is_text`] is true and whose elements may take each
    /// other's places.
    pub unsafe fn array_sort_text(&mut self, arr: Raw) {
        // SAFETY: guaranteed by the caller; the elements are within the
        // length. (The barrier: a large array is marked in pieces, and a
        // string may have moved from a piece to come to one that is done.)
        unsafe {
            let len = array_len(arr) as usize;
            let elems = std::slice::from_raw_parts_mut(slot(arr, 0) as *mut Raw, len);
            elems.sort_by(|&a, &b| crate::runtime::str_cmp(a, b));
            self.gc.write_barrier_all((*obj(arr)).buffer, elems);
        }
    }

    /// The first index from `from` on (from the end if negative) of an
    /// element of `arr` that is `value`, or -1 (`ArrayFind`). -2 when they
    /// have to be compared one by one: for a number or a boolean there are
    /// [`Heap::array_find_number`] and [`Heap::array_find_boolean`].
    ///
    /// # Safety
    ///
    /// `arr` must be a live array of this heap, `value` any live value.
    pub unsafe fn array_find(&self, arr: Raw, value: Raw, from: f64) -> i32 {
        use crate::runtime::{missing_value, str_eq, ValueKind as Kind};
        // SAFETY: guaranteed by the caller; the elements are within the
        // length.
        unsafe {
            let len = array_len(arr);
            if len == 0 {
                return -1;
            }
            let kind = self.kind_of(value);
            let layout = layout_of(arr);
            let from = index_from(from, len);
            let len = (len - from) as usize;
            let found = if layout == ElemLayout::REFS {
                let elems = std::slice::from_raw_parts(slot(arr, from) as *const Raw, len);
                let mut elems = elems.iter();
                match kind {
                    Kind::Str => elems.position(|&x| {
                        x == value || self.kind_of(x) == Kind::Str && str_eq(x, value)
                    }),
                    Kind::Object(t) if self.is_closure_type(t) => elems.position(|&x| {
                        x == value
                            || matches!(self.kind_of(x), Kind::Object(t) if self.is_closure_type(t))
                                && self.same_function(x, value)
                    }),
                    Kind::Object(t) => elems.position(|&x| {
                        x == value || self.kind_of(x) == kind && self.same_bigint(t, x, value)
                    }),
                    Kind::Undefined | Kind::Null | Kind::Array => elems.position(|&x| x == value),
                    Kind::Prim(_) => return -2,
                }
            } else {
                // (`undefined` and `null` are values of the elements' slots.)
                let raw = match kind {
                    Kind::Undefined => missing_value(layout.prim, false),
                    Kind::Null => missing_value(layout.prim, true),
                    _ => None,
                };
                let elems = slot(arr, from);
                match (raw, layout.size) {
                    (Some(raw), 1) => {
                        let elems = std::slice::from_raw_parts(elems as *const u8, len);
                        elems.iter().position(|&x| x == raw as u8)
                    }
                    (Some(raw), 8) => {
                        let elems = std::slice::from_raw_parts(elems as *const u64, len);
                        elems.iter().position(|&x| x == raw)
                    }
                    _ => return -2,
                }
            };
            found.map_or(-1, |i| (i + from as usize) as i32)
        }
    }

    /// [`Heap::array_find`] of a number (`ArrayFindNumber`); NaN is found if
    /// `nan` is set. -2 also when one of them is of another kind of numbers.
    ///
    /// # Safety
    ///
    /// `arr` must be a live array of this heap.
    pub unsafe fn array_find_number(&self, arr: Raw, value: f64, from: f64, nan: bool) -> i32 {
        use crate::runtime::{prim_missing, ValueKind, PRIM_BOOL, PRIM_F64};
        let is_nan = |x: f64| x.is_nan() && prim_missing(PRIM_F64, x.to_bits()).is_none();
        // SAFETY: guaranteed by the caller; the elements are within the
        // length, and a box has its value at 8.
        unsafe {
            let len = array_len(arr);
            if len == 0 {
                return -1;
            }
            let nan = nan && is_nan(value);
            let layout = layout_of(arr);
            let from = index_from(from, len);
            let len = (len - from) as usize;
            let found = if layout == ElemLayout::REFS {
                let elems = std::slice::from_raw_parts(slot(arr, from) as *const Raw, len);
                let mut other = false;
                let found = elems.iter().position(|&x| match self.kind_of(x) {
                    ValueKind::Prim(PRIM_F64) => {
                        let x = *((x as *const u8).add(8) as *const f64);
                        x == value || nan && is_nan(x)
                    }
                    ValueKind::Prim(kind) => {
                        other = kind != PRIM_BOOL;
                        other
                    }
                    _ => false,
                });
                if other {
                    return -2;
                }
                found
            } else if layout.prim == PRIM_F64 {
                let elems = std::slice::from_raw_parts(slot(arr, from) as *const f64, len);
                if nan {
                    elems.iter().position(|&x| is_nan(x))
                } else {
                    elems.iter().position(|&x| x == value)
                }
            } else {
                return -2;
            };
            found.map_or(-1, |i| (i + from as usize) as i32)
        }
    }

    /// [`Heap::array_find`] of a boolean (`ArrayFindBoolean`).
    ///
    /// # Safety
    ///
    /// `arr` must be a live array of this heap.
    pub unsafe fn array_find_boolean(&self, arr: Raw, value: bool, from: f64) -> i32 {
        use crate::runtime::{ValueKind, PRIM_BOOL};
        // SAFETY: guaranteed by the caller; the elements are within the
        // length, and a box has its value at 8.
        unsafe {
            let layout = layout_of(arr);
            let from = index_from(from, array_len(arr));
            let len = (array_len(arr) - from) as usize;
            if len == 0 {
                return -1;
            }
            let found = if layout == ElemLayout::REFS {
                let elems = std::slice::from_raw_parts(slot(arr, from) as *const Raw, len);
                elems.iter().position(|&x| {
                    self.kind_of(x) == ValueKind::Prim(PRIM_BOOL)
                        && *(x as *const u8).add(8) == u8::from(value)
                })
            } else if layout.prim == PRIM_BOOL {
                let elems = std::slice::from_raw_parts(slot(arr, from) as *const u8, len);
                elems.iter().position(|&x| x == u8::from(value))
            } else {
                return -2;
            };
            found.map_or(-1, |i| (i + from as usize) as i32)
        }
    }

    /// Appends `count` zeros to a `u8[]` (`BytesGrow`).
    ///
    /// # Safety
    ///
    /// `arr` must be a live `u8[]` of this heap.
    pub unsafe fn bytes_grow(&mut self, arr: Raw, count: i32) -> Result<(), RuntimeError> {
        let Some(count) = u32::try_from(count).ok().filter(|&n| n > 0) else {
            return Ok(());
        };
        // SAFETY: guaranteed by the caller; the slots written are within the
        // capacity.
        unsafe {
            debug_assert!(layout_of(arr).size == 1 && !layout_of(arr).is_ref);
            if (*obj(arr)).cap == 0 {
                self.check_array_grows(arr)?;
            }
            let len = array_len(arr);
            let total = (len.checked_add(count)).filter(|&n| n <= MAX_ARRAY_LENGTH);
            let total = total.ok_or_else(invalid_length)?;
            self.array_reserve(arr, total);
            std::ptr::write_bytes(slot(arr, len), 0, count as usize);
            (*obj(arr)).header.aux = total;
        }
        Ok(())
    }

    /// Appends `bytes` to a `u8[]`.
    ///
    /// # Safety
    ///
    /// `arr` must be a live `u8[]` of this heap.
    pub(crate) unsafe fn bytes_append(
        &mut self,
        arr: Raw,
        bytes: &[u8],
    ) -> Result<(), RuntimeError> {
        // SAFETY: guaranteed by the caller; the bytes are there after
        // `bytes_grow`.
        unsafe {
            let len = array_len(arr);
            self.bytes_grow(arr, bytes.len() as i32)?;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), slot(arr, len), bytes.len());
        }
        Ok(())
    }

    /// Makes `arr`, an empty `i32[]`, one of `count` times `value`; gives its
    /// elements.
    ///
    /// # Safety
    ///
    /// `arr` must be a live array of this heap without elements, `count` not
    /// more than an array has.
    pub(crate) unsafe fn array_fill_i32(&mut self, arr: Raw, count: u32, value: i32) -> *mut i32 {
        // SAFETY: guaranteed by the caller; the slots written are within the
        // capacity.
        unsafe {
            debug_assert!(layout_of(arr).size == 4 && array_len(arr) == 0);
            self.array_reserve(arr, count);
            let elems = slot(arr, 0) as *mut i32;
            std::slice::from_raw_parts_mut(elems, count as usize).fill(value);
            (*obj(arr)).header.aux = count;
            elems
        }
    }

    /// The extra reference of an array (0 if none).
    ///
    /// # Safety
    ///
    /// `arr` must be a live array of this heap.
    pub unsafe fn array_extra(&self, arr: Raw) -> Raw {
        // SAFETY: guaranteed by the caller.
        unsafe { (*obj(arr)).extra }
    }

    /// Sets the extra reference of an array.
    ///
    /// # Safety
    ///
    /// `arr` must be a live array of this heap, `v` a live reference or 0.
    pub unsafe fn set_array_extra(&mut self, arr: Raw, v: Raw) {
        self.gc.write_barrier(arr, v);
        // SAFETY: guaranteed by the caller.
        unsafe { (*obj(arr)).extra = v }
    }

    /// Writes element `i < length` without bounds checking, applying the write
    /// barrier when the array holds references.
    ///
    /// # Safety
    ///
    /// `arr` must be a live array of this heap, `i < array_len(arr)`, and `v`
    /// a value of its element type.
    #[inline(always)]
    pub unsafe fn array_set_unchecked_shaded(&mut self, arr: Raw, i: u32, v: Raw) {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let (is_ref, buf, elem_size) = {
                let a = &*obj(arr);
                (a.is_ref != 0, a.buffer, a.elem_size)
            };
            if is_ref {
                self.gc.write_barrier(buf, v);
            }
            write(slot(arr, i), elem_size, v);
        }
    }

    /// `arr[i] = v` with the write barrier; `false` out of range.
    ///
    /// # Safety
    ///
    /// `arr` must be a live array of this heap and `v` a value of its
    /// element type.
    pub unsafe fn array_set_shaded(&mut self, arr: Raw, i: i64, v: Raw) -> bool {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let (is_ref, buf) = {
                let a = &*obj(arr);
                (a.is_ref != 0, a.buffer)
            };
            if is_ref && buf != 0 {
                self.gc.write_barrier(buf, v);
            }
            array_set(arr, i, v)
        }
    }

    /// `arr[i] = v` at or past the end (`i >= length`): appends, first
    /// filling the slots between with `undefined` (in the element's
    /// representation, 0 for the integer types), as holes read in
    /// JavaScript. `false` for a negative index or one at or above
    /// [`MAX_SPARSE_INDEX`] (an engine would switch to a dictionary there).
    ///
    /// # Safety
    ///
    /// `arr` must be a live array of this heap and `v` a value of its
    /// element type.
    pub unsafe fn array_set_grow(
        &mut self,
        arr: Raw,
        i: i64,
        v: Raw,
    ) -> Result<bool, RuntimeError> {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let len = array_len(arr) as i64;
            if i < len || i >= MAX_SPARSE_INDEX as i64 {
                return Ok(false);
            }
            let hole = crate::runtime::missing_elem(layout_of(arr).prim).unwrap_or(0);
            for _ in len..i {
                self.array_push(arr, hole)?;
            }
            self.array_push(arr, v)?;
            Ok(true)
        }
    }

    /// Appends `v` and returns the new length.
    ///
    /// # Safety
    ///
    /// `arr` must be a live array of this heap.
    pub unsafe fn array_push(&mut self, arr: Raw, v: Raw) -> Result<u32, RuntimeError> {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let (len, cap, layout) = {
                let a = &*obj(arr);
                (
                    a.header.aux,
                    a.cap,
                    ElemLayout {
                        size: a.elem_size,
                        is_ref: a.is_ref != 0,
                        prim: a.prim,
                    },
                )
            };
            if len == cap {
                if len >= MAX_ARRAY_LENGTH {
                    return Err(invalid_length());
                }
                if cap == 0 {
                    self.check_array_grows(arr)?;
                }
                // (Capacity never exceeds the maximum length, so code that
                // stores in place while `len < cap` stays within it.)
                // (Two at first: most arrays that start empty stay that
                // short, and those that do not soon are longer.)
                let new_cap = cap.saturating_mul(2).clamp(2, MAX_ARRAY_LENGTH);
                let buffer = self.alloc_buffer_grow(layout, new_cap);
                let a = &mut *obj(arr);
                if a.buffer != 0 {
                    std::ptr::copy_nonoverlapping(
                        (a.buffer as *const u8).add(HEADER_SIZE),
                        (buffer as *mut u8).add(HEADER_SIZE),
                        len as usize * layout.size as usize,
                    );
                }
                a.buffer = buffer;
                a.cap = new_cap;
                self.gc.write_barrier(arr, buffer);
            }
            if layout.is_ref {
                let buf = (*obj(arr)).buffer;
                self.gc.write_barrier(buf, v);
            }
            write(slot(arr, len), layout.size, v);
            (*obj(arr)).header.aux = len + 1;
            Ok(len + 1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::GcConfig;

    #[test]
    fn push_get_set_pop() {
        let mut heap = Heap::new(GcConfig::default());
        let layout = ElemLayout {
            size: 4,
            is_ref: false,
            prim: 2,
        };
        let arr = heap.alloc_array(layout, 2);
        // SAFETY: `arr` is alive for the whole test.
        unsafe {
            assert_eq!(array_len(arr), 2);
            assert_eq!(array_get(arr, 1), Some(0));
            for i in 0..100u32 {
                assert_eq!(
                    heap.array_push(arr, (i as i32 - 50) as u32 as Raw),
                    Ok(i + 3)
                );
            }
            assert!(array_set(arr, 0, 7));
            assert!(!array_set(arr, 102, 1));
            assert_eq!(array_get(arr, 0), Some(7));
            assert_eq!(array_get(arr, 2), Some((-50i32) as u32 as Raw));
            assert_eq!(array_get(arr, 102), None);
            assert_eq!(array_get(arr, -1), None);
            assert_eq!(array_pop(arr), Some(49));
            assert_eq!(array_len(arr), 101);
        }
    }

    #[test]
    fn strings_sorted_while_their_array_is_marked_stay_alive() {
        let mut heap = Heap::new(GcConfig {
            gc_percent: 100,
            min_heap: 64 << 20,
            start_heap: 0,
            burst_heap: 0,
            incremental: true,
            memory_limit: 0,
            verify: true,
        });
        // (More elements than one step marks.)
        let n = 100_000;
        let arr = heap.alloc_array(ElemLayout::REFS, 0);
        for i in (0..n).rev() {
            let s = heap.alloc_str(format!("s{i:06}"));
            // SAFETY: `arr` is alive.
            unsafe { heap.array_push(arr, s) }.unwrap();
        }
        for _ in 0..2 {
            heap.step(|m| unsafe { m.mark(arr) });
            assert!(heap.is_marking());
        }
        // The strings at the end come to the beginning, which is marked.
        // SAFETY: an array of strings.
        unsafe { heap.array_sort_text(arr) };
        while heap.is_marking() {
            heap.step(|m| unsafe { m.mark(arr) });
        }
        // (New strings take the places of those that were freed.)
        for _ in 0..n {
            heap.alloc_str("garbage");
        }
        for i in 0..n {
            // SAFETY: elements are reachable from `arr`.
            let s = unsafe { crate::runtime::str_ref(array_get(arr, i).unwrap()) };
            assert_eq!(s, format!("s{i:06}"));
        }
    }

    #[test]
    fn reference_elements_keep_objects_alive() {
        let mut heap = Heap::new(GcConfig {
            gc_percent: 100,
            min_heap: 0,
            start_heap: 0,
            burst_heap: 0,
            incremental: true,
            memory_limit: 0,
            verify: false,
        });
        let layout = ElemLayout {
            size: crate::runtime::REF_SIZE,
            is_ref: true,
            prim: PRIM_REF,
        };
        let arr = heap.alloc_array(layout, 0);
        for i in 0..1000 {
            let s = heap.alloc_str(format!("s{i}"));
            // SAFETY: `arr` is alive.
            unsafe { heap.array_push(arr, s) }.unwrap();
            heap.alloc_str("garbage");
        }
        // SAFETY: as above.
        let popped = unsafe { array_pop(arr) }.unwrap();
        heap.collect(|m| unsafe { m.mark(arr) });
        // SAFETY: elements are reachable from `arr`.
        unsafe {
            assert_eq!(
                crate::runtime::str_ref(array_get(arr, 998).unwrap()),
                "s998"
            );
            assert_eq!(crate::runtime::str_ref(array_get(arr, 0).unwrap()), "s0");
        }
        let _ = popped;
        // Exactly 999 strings (16-byte slots), the array object (32-byte
        // slot) and its buffer (1024 8-byte slots plus the header: three
        // pages) remain besides the shared strings; the garbage is gone.
        let buf_bytes = 3 * crate::gc::PAGE_SIZE;
        assert_eq!(
            heap.stats().bytes_in_use,
            999 * 16 + 32 + buf_bytes + crate::runtime::string::SHARED_BYTES
        );
    }
}
