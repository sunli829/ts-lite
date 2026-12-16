//! Byte memory primitives (`native:bytes`): typed loads and stores at a
//! byte offset of a `u8[]`, little or big endian. They back `ArrayBuffer`,
//! the typed arrays and `DataView` of the prelude. The JIT inlines them.

use tsl_gc::HEADER_SIZE;
use tsl_hir::Intrinsic;

use crate::{array::array_len, Raw, RuntimeError};

/// The number of bytes `op` reads or writes.
pub fn width(op: Intrinsic) -> u32 {
    use Intrinsic as I;
    match op {
        I::BytesGetI8 | I::BytesGetU8 | I::BytesSet8 => 1,
        I::BytesGetI16 | I::BytesGetU16 | I::BytesSet16 => 2,
        I::BytesGetI32 | I::BytesGetU32 | I::BytesGetF32 | I::BytesSet32 | I::BytesSetF32 => 4,
        _ => 8,
    }
}

/// `index` as an element index of a typed array of `len` elements
/// (`BytesElemIndex`): a `RangeError` unless an integer in `0..len`.
pub fn elem_index(index: f64, len: i32) -> Result<i32, RuntimeError> {
    if index >= 0.0 && index < len as f64 && index.trunc() == index {
        return Ok(index as i32);
    }
    Err(RuntimeError::range(format!(
        "index {} is out of range for a typed array of length {len}",
        crate::num::f64_to_string(index)
    )))
}

/// Runs a `Bytes*` load or store (see [`Intrinsic`]).
///
/// # Safety
///
/// `a[0]` must be a live `u8[]`; the other arguments as the function takes.
#[inline]
pub unsafe fn bytes_op(op: Intrinsic, a: &[Raw]) -> Result<Raw, RuntimeError> {
    use Intrinsic as I;
    let n = width(op);
    let offset = a[1] as u32 as i32;
    // SAFETY: guaranteed by the caller.
    let len = unsafe { array_len(a[0]) };
    if offset < 0 || offset as u64 + n as u64 > len as u64 {
        return Err(RuntimeError::range(
            "Offset is outside the bounds of the DataView",
        ));
    }
    // SAFETY: in bounds (a non-empty array has a buffer).
    let p = unsafe { (*(a[0] as *const Raw).add(1) as *mut u8).add(HEADER_SIZE + offset as usize) };
    let le = |flag: Raw| flag & 1 != 0;
    // SAFETY: `p .. p + n` is inside the buffer.
    unsafe {
        let mut buf = [0u8; 8];
        let get = |buf: &mut [u8; 8], little: bool| {
            std::ptr::copy_nonoverlapping(p, buf.as_mut_ptr(), n as usize);
            if !little {
                buf[..n as usize].reverse();
            }
        };
        Ok(match op {
            I::BytesGetI8
            | I::BytesGetU8
            | I::BytesGetI16
            | I::BytesGetU16
            | I::BytesGetI32
            | I::BytesGetU32
            | I::BytesGetF32
            | I::BytesGetF64
            | I::BytesGetI64 => {
                get(&mut buf, le(a[2]));
                let b = buf;
                match op {
                    I::BytesGetI8 => b[0] as i8 as i32 as u32 as Raw,
                    I::BytesGetU8 => b[0] as Raw,
                    I::BytesGetI16 => i16::from_le_bytes([b[0], b[1]]) as i32 as u32 as Raw,
                    I::BytesGetU16 => u16::from_le_bytes([b[0], b[1]]) as Raw,
                    I::BytesGetI32 => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as Raw,
                    I::BytesGetU32 => {
                        (u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64).to_bits()
                    }
                    I::BytesGetF32 => {
                        (f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64).to_bits()
                    }
                    _ => u64::from_le_bytes(b),
                }
            }
            _ => {
                let v = a[2];
                let bytes: [u8; 8] = match op {
                    I::BytesSetF32 => {
                        let x = (f64::from_bits(v) as f32).to_bits() as u64;
                        x.to_le_bytes()
                    }
                    _ => v.to_le_bytes(),
                };
                buf.copy_from_slice(&bytes);
                if !le(a[3]) {
                    buf[..n as usize].reverse();
                }
                std::ptr::copy_nonoverlapping(buf.as_ptr(), p, n as usize);
                0
            }
        })
    }
}

/// The element size of the prelude's typed array class `name`, if it is
/// one (a subclass such as `Buffer` is given by its base's name).
pub fn typed_array_size(name: &str) -> Option<u32> {
    Some(match name {
        "Int8Array" | "Uint8Array" | "Uint8ClampedArray" => 1,
        "Int16Array" | "Uint16Array" => 2,
        "Int32Array" | "Uint32Array" | "Float32Array" => 4,
        "Float64Array" | "BigInt64Array" | "BigUint64Array" => 8,
        _ => return None,
    })
}

/// The elements of a typed array of class `name` (see
/// [`typed_array_size`]): `len` elements at byte `offset` of the `u8[]`
/// `bytes`, as numbers (64-bit integers converted).
///
/// # Safety
///
/// `bytes` must be a live `u8[]` holding the elements.
pub unsafe fn typed_array_values(name: &str, bytes: Raw, offset: u32, len: u32) -> Vec<f64> {
    let Some(size) = typed_array_size(name) else {
        return Vec::new();
    };
    // SAFETY: guaranteed by the caller.
    let all = unsafe { byte_slice(bytes) };
    let mut out = Vec::with_capacity(len as usize);
    for i in 0..len {
        let at = (offset + i * size) as usize;
        let Some(b) = all.get(at..at + size as usize) else {
            break;
        };
        let mut w = [0u8; 8];
        w[..b.len()].copy_from_slice(b);
        out.push(match name {
            "Int8Array" => b[0] as i8 as f64,
            "Uint8Array" | "Uint8ClampedArray" => b[0] as f64,
            "Int16Array" => i16::from_le_bytes([b[0], b[1]]) as f64,
            "Uint16Array" => u16::from_le_bytes([b[0], b[1]]) as f64,
            "Int32Array" => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64,
            "Uint32Array" => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64,
            "Float32Array" => f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64,
            "BigInt64Array" => i64::from_le_bytes(w) as f64,
            "BigUint64Array" => u64::from_le_bytes(w) as f64,
            _ => f64::from_le_bytes(w),
        });
    }
    out
}

/// The bytes of a `u8[]`.
///
/// # Safety
///
/// `bytes` must be a live `u8[]`, not modified while the slice is used.
pub unsafe fn byte_slice<'a>(bytes: Raw) -> &'a [u8] {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let len = array_len(bytes) as usize;
        if len == 0 {
            return &[];
        }
        let p = (*(bytes as *const Raw).add(1) as *const u8).add(HEADER_SIZE);
        std::slice::from_raw_parts(p, len)
    }
}
