//! Byte memory primitives (`native:bytes`): typed loads and stores at a
//! byte offset of a `u8[]`, little or big endian. They back `ArrayBuffer`,
//! the typed arrays and `DataView` of the prelude. The JIT inlines them.

use crate::{
    gc::HEADER_SIZE,
    hir::Intrinsic,
    runtime::{array::array_len, Heap, Raw, RuntimeError},
};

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
        crate::runtime::num::f64_to_string(index)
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

/// The intrinsics on ranges of bytes.
///
/// # Safety
///
/// `a` must be the arguments of `op`, its arrays live `u8[]`s of `heap`.
#[inline(never)]
pub unsafe fn range_op(heap: &mut Heap, op: Intrinsic, a: &[Raw]) -> Result<Raw, RuntimeError> {
    let int = |i: usize| a[i] as u32 as i32;
    // SAFETY: guaranteed by the caller.
    unsafe {
        match op {
            Intrinsic::BytesCopy => copy(a[0], a[2], [int(1), int(3), int(4)])?,
            Intrinsic::BytesRepeat => repeat(a[0], [int(1), int(2), int(3)])?,
            _ => heap.bytes_grow(a[0], int(1))?,
        }
    }
    Ok(0)
}

/// Copies `count` bytes of the `u8[]` `source` from `from` on to `to` in
/// `bytes` (`BytesCopy`); the ranges may overlap.
///
/// # Safety
///
/// `bytes` and `source` must be live `u8[]`s, or one of them both.
pub unsafe fn copy(bytes: Raw, source: Raw, at: [i32; 3]) -> Result<(), RuntimeError> {
    let [to, from, count] = at.map(i64::from);
    // SAFETY: guaranteed by the caller.
    let (len, source_len) = unsafe { (array_len(bytes), array_len(source)) };
    let fits = |at: i64, len: u32| at >= 0 && count >= 0 && at + count <= i64::from(len);
    if !fits(to, len) || !fits(from, source_len) {
        return Err(RuntimeError::range("offset is out of bounds"));
    }
    if count > 0 {
        // SAFETY: in bounds (a non-empty array has a buffer).
        unsafe {
            std::ptr::copy(byte_ptr(source, from), byte_ptr(bytes, to), count as usize);
        }
    }
    Ok(())
}

/// Fills the bytes `from..end` of the `u8[]` `bytes` with the first `size` of
/// them, over and over (`BytesRepeat`).
///
/// # Safety
///
/// `bytes` must be a live `u8[]`.
pub unsafe fn repeat(bytes: Raw, at: [i32; 3]) -> Result<(), RuntimeError> {
    let [from, end, size] = at.map(i64::from);
    // SAFETY: guaranteed by the caller.
    let len = i64::from(unsafe { array_len(bytes) });
    if from < 0 || size <= 0 || from + size > end || end > len {
        return Err(RuntimeError::range("offset is out of bounds"));
    }
    let (size, count) = (size as usize, (end - from) as usize);
    // SAFETY: in bounds (the array is not empty, so it has a buffer), and no
    // range overlaps the one before it that it is copied from.
    unsafe {
        let first = byte_ptr(bytes, from);
        if size == 1 {
            std::ptr::write_bytes(first, *first, count);
            return Ok(());
        }
        let mut done = size;
        while done < count {
            let n = done.min(count - done);
            std::ptr::copy_nonoverlapping(first, first.add(done), n);
            done += n;
        }
    }
    Ok(())
}

/// The address of byte `i`.
///
/// # Safety
///
/// `array` must be a live `u8[]` with a buffer, and `i` at most its length.
unsafe fn byte_ptr(array: Raw, i: i64) -> *mut u8 {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let buffer = *(array as *const Raw).add(1) as *mut u8;
        buffer.add(HEADER_SIZE + i as usize)
    }
}

/// The half-precision number of these bits.
fn half(bits: u16) -> f64 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let fraction = f64::from(bits & 1023);
    sign * match (bits >> 10) & 31 {
        0 => fraction * 2f64.powi(-24),
        31 if fraction == 0.0 => f64::INFINITY,
        31 => f64::NAN,
        e => (1.0 + fraction / 1024.0) * 2f64.powi(i32::from(e) - 15),
    }
}

/// The elements of a typed array of kind `kind`: `len` elements at byte
/// `offset` of the `u8[]` `bytes`, as numbers (64-bit integers converted).
///
/// # Safety
///
/// `bytes` must be a live `u8[]` holding the elements.
pub unsafe fn typed_array_values(
    kind: crate::hir::TypedArrayKind,
    bytes: Raw,
    offset: u32,
    len: u32,
) -> Vec<f64> {
    use crate::hir::TypedArrayKind as K;
    let size = kind.size();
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
        out.push(match kind {
            K::Int8 => b[0] as i8 as f64,
            K::Uint8 | K::Uint8Clamped => b[0] as f64,
            K::Int16 => i16::from_le_bytes([b[0], b[1]]) as f64,
            K::Uint16 => u16::from_le_bytes([b[0], b[1]]) as f64,
            K::Int32 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64,
            K::Uint32 => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64,
            K::Float16 => half(u16::from_le_bytes([b[0], b[1]])),
            K::Float32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64,
            K::BigInt64 => i64::from_le_bytes(w) as f64,
            K::BigUint64 => u64::from_le_bytes(w) as f64,
            K::Float64 => f64::from_le_bytes(w),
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
