//! Errors as objects of the program.

use tsl_bytecode::Program;
use tsl_runtime::{
    array_len, num, read_ref_field, str_len, str_ref, string::push_all_units, write_ref_field,
    ErrorKind, Heap, Raw, RuntimeError, StrBuilder,
};

/// Creates a TypeScript error object for a runtime error.
pub(crate) fn make_error(
    heap: &mut Heap,
    prog: &Program,
    class_types: &[tsl_runtime::GcTypeId],
    info: &tsl_bytecode::ErrorInfo,
    err: &RuntimeError,
) -> Raw {
    let class = match err.kind {
        ErrorKind::RangeError => info.range_error,
        ErrorKind::TypeError => info.type_error,
        ErrorKind::SyntaxError => info.syntax_error,
        _ => info.error,
    };
    // Subclasses of `Error` keep its fields at the same offsets.
    let size = prog.classes[class as usize].size;
    let obj = heap.alloc_object(class_types[class as usize], size);
    let name = heap.alloc_str(&err.name);
    let message = heap.alloc_str(&err.message);
    let empty = heap.alloc_str("");
    // SAFETY: the object has the `Error` fields at these offsets.
    unsafe {
        write_ref_field(obj, info.name_offset as u16, name);
        write_ref_field(obj, info.message_offset as u16, message);
        write_ref_field(obj, info.stack_offset as u16, empty);
    }
    obj
}

/// Whether the `stack` of an error object is set (it is set when the
/// object is first thrown).
pub(crate) fn has_stack(info: &tsl_bytecode::ErrorInfo, exc: Raw) -> bool {
    // SAFETY: thrown values are live error objects.
    unsafe {
        let stack = read_ref_field(exc, info.stack_offset as u16);
        stack != 0 && str_len(stack) != 0
    }
}

/// Sets `stack` of an error object to "Name: message" and the call stack,
/// unless it is already set.
pub(crate) fn fill_stack(
    heap: &mut Heap,
    info: &tsl_bytecode::ErrorInfo,
    exc: Raw,
    names: &[String],
) {
    // SAFETY: thrown values are live error objects.
    unsafe {
        let stack = read_ref_field(exc, info.stack_offset as u16);
        if stack != 0 && str_len(stack) != 0 {
            return;
        }
        let mut text = StrBuilder::new();
        push_all_units(read_ref_field(exc, info.name_offset as u16), &mut text);
        text.push_str(": ");
        push_all_units(read_ref_field(exc, info.message_offset as u16), &mut text);
        for n in names {
            text.push_str("\n    at ");
            text.push_str(n);
        }
        let s = heap.alloc_built(&text);
        heap.write_barrier(exc, s);
        write_ref_field(exc, info.stack_offset as u16, s);
    }
}

/// Converts an uncaught error object to a [`RuntimeError`].
pub(crate) fn error_of_object(info: &tsl_bytecode::ErrorInfo, exc: Raw) -> RuntimeError {
    // SAFETY: thrown values are live error objects.
    let (name, message, stack) = unsafe {
        (
            str_ref(read_ref_field(exc, info.name_offset as u16)).to_string(),
            str_ref(read_ref_field(exc, info.message_offset as u16)).to_string(),
            str_ref(read_ref_field(exc, info.stack_offset as u16)).to_string(),
        )
    };
    let kind = match name.as_str() {
        "RangeError" => ErrorKind::RangeError,
        "TypeError" => ErrorKind::TypeError,
        "HostError" => ErrorKind::HostError,
        "InternalError" => ErrorKind::InternalError,
        _ => ErrorKind::Error,
    };
    RuntimeError {
        kind,
        name,
        message,
        stack: stack
            .lines()
            .filter_map(|l| l.strip_prefix("    at "))
            .map(str::to_string)
            .collect(),
    }
}

pub(crate) fn no_itable() -> RuntimeError {
    RuntimeError::new(
        ErrorKind::InternalError,
        "object does not implement the interface",
    )
}

/// The error of an array or field instruction at `pc` whose object is
/// `undefined` / `null` `v` (a null check fused into it, see `obj!`);
/// `regs` are the frame's registers.
#[cold]
#[inline(never)]
pub(crate) fn fused_null_error(
    prog: &Program,
    func: &tsl_bytecode::Function,
    pc: u32,
    v: Raw,
    regs: &[Raw],
) -> RuntimeError {
    let i = func.null_sites.partition_point(|s| s.0 < pc);
    let (_, what, aux) = func.null_sites.get(i).copied().unwrap_or((pc, 0, 0));
    let index = if what >> 2 == tsl_runtime::null_use::KEY_NAME {
        0
    } else {
        regs[aux as usize]
    };
    null_use_error(prog, v, what, aux, index)
}

/// The error of a read or call of `undefined` / `null` value `v`
/// (`tsl_bytecode::Op::CheckNonNull`; `index` is the value of register
/// `aux` for the index keys).
#[cold]
#[inline(never)]
pub(crate) fn null_use_error(
    prog: &Program,
    v: Raw,
    what: u8,
    aux: u32,
    index: Raw,
) -> RuntimeError {
    use tsl_runtime::null_use as null_key;
    let key = match what >> 2 {
        null_key::KEY_NAME => Some(prog.strings[aux as usize].clone()),
        null_key::KEY_INDEX_I32 => Some((index as i32).to_string()),
        null_key::KEY_INDEX_F64 => Some(num::f64_to_string(f64::from_bits(index))),
        _ => None,
    };
    RuntimeError::null_use(v, what & 3, key.as_deref())
}

#[cold]
pub(crate) fn array_index_error(arr: Raw, index: i64) -> RuntimeError {
    // SAFETY: reference registers hold live arrays.
    let len = unsafe { array_len(arr) };
    RuntimeError::range(format!(
        "index {index} is out of range for an array of length {len}"
    ))
}
