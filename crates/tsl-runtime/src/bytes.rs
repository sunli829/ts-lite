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

/// Runs a `Bytes*` intrinsic (see [`Intrinsic`]).
///
/// # Safety
///
/// `a[0]` must be a live `u8[]`; the other arguments as the function takes.
pub(crate) unsafe fn bytes_op(op: Intrinsic, a: &[Raw]) -> Result<Raw, RuntimeError> {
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
