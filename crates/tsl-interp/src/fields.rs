//! Fields of objects, by offset and through itables.

use tsl_bytecode::Program;
use tsl_runtime::{read_ref_field, type_id_of, write_ref_field, Heap, Raw};

/// The itable of the object's class (or built-in type: strings and arrays)
/// for interface `iface`.
#[inline]
pub(crate) fn itable<'p>(
    prog: &'p Program,
    heap: &Heap,
    obj: Raw,
    first_class: u32,
    iface: u16,
) -> Option<&'p tsl_bytecode::ITable> {
    // SAFETY: interface registers hold live objects.
    let tid = unsafe { type_id_of(obj) };
    let n_classes = prog.classes.len() as u32;
    let array_type = heap.array_type_index(tid);
    let row = match tid.checked_sub(first_class) {
        Some(class) if class < n_classes => class,
        _ if array_type.is_some() => n_classes + tsl_mir::BUILTIN_ROWS + array_type.unwrap_or(0),
        Some(_) => return None,
        None if tsl_runtime::string::is_str_type(tid) => n_classes + tsl_mir::STR_ROW,
        // SAFETY: as above.
        None if tid == tsl_runtime::ARRAY_TY => {
            n_classes + tsl_mir::array_row(unsafe { tsl_runtime::array_prim(obj) })
        }
        None => return None,
    };
    let lookup = |row: u32| prog.itable_index.get(row, iface as u32);
    // An array without a row of its own type (used as another array type
    // the checker did not see, e.g. through `any`): the row of its element
    // representation, if all such arrays implement the interface alike.
    let i = lookup(row).or_else(|| {
        array_type?;
        // SAFETY: as above.
        lookup(n_classes + tsl_mir::array_row(unsafe { tsl_runtime::array_prim(obj) }))
    })?;
    prog.itables.get(i as usize)
}

/// Reads member `member` of interface `iface` from `obj` (the interpreter's
/// and native code's interface field read); `None` when the object's class
/// has no itable for it (see `native::dynamic::iface_get_dyn`).
///
/// # Safety
///
/// `obj` must be a live object of `heap`.
#[inline]
pub(crate) unsafe fn iface_read(
    prog: &Program,
    heap: &Heap,
    first_class: u32,
    obj: Raw,
    iface: u16,
    member: u16,
) -> Option<Raw> {
    // (No itable: an object an `as` gave the type, read by name.)
    let t = itable(prog, heap, obj, first_class, iface)?;
    let (off, size, is_ref) = t.fields[member as usize];
    if size == 0 {
        return None;
    }
    // SAFETY: the itable gives a field of the object's class.
    let v = unsafe {
        if is_ref {
            read_ref_field(obj, off)
        } else {
            match size {
                1 => field::<u8>(obj, off) as Raw,
                4 => field::<u32>(obj, off) as Raw,
                _ => field::<u64>(obj, off),
            }
        }
    };
    Some(v)
}

/// Writes `v` to member `member` of interface `iface` of `obj`; `false`
/// when the object's class has no itable for it (see
/// `native::dynamic::iface_set_dyn`).
///
/// # Safety
///
/// `obj` must be a live object of `heap`, and `v` a value of the member's
/// type.
#[inline]
pub(crate) unsafe fn iface_write(
    prog: &Program,
    heap: &mut Heap,
    first_class: u32,
    obj: Raw,
    iface: u16,
    member: u16,
    v: Raw,
) -> bool {
    let Some(t) = itable(prog, heap, obj, first_class, iface) else {
        return false;
    };
    let (off, size, is_ref) = t.fields[member as usize];
    if size == 0 {
        return false;
    }
    // SAFETY: as above.
    unsafe {
        if is_ref {
            heap.write_barrier(obj, v);
            write_ref_field(obj, off, v);
        } else {
            match size {
                1 => set_field::<u8>(obj, off, v as u8),
                4 => set_field::<u32>(obj, off, v as u32),
                _ => set_field::<u64>(obj, off, v),
            }
        }
    }
    true
}

/// # Safety
///
/// `obj` must be a live object with a `T` at byte offset `off`.
#[inline]
pub(crate) unsafe fn field<T: Copy>(obj: Raw, off: u16) -> T {
    // SAFETY: guaranteed by the caller; fields are naturally aligned.
    unsafe { *((obj as *const u8).add(off as usize) as *const T) }
}

/// # Safety
///
/// As for [`field`].
#[inline]
pub(crate) unsafe fn set_field<T: Copy>(obj: Raw, off: u16, v: T) {
    // SAFETY: guaranteed by the caller.
    unsafe { *((obj as *mut u8).add(off as usize) as *mut T) = v }
}
