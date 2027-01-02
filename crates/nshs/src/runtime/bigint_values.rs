//! `bigint` values of a program: the prelude's `__bigint` keeps those of 64
//! bits as they are (`small`), and of others the sign there and the bytes of
//! the magnitude in a `u8[]` (`big`).

use crate::runtime::{
    bigint::{Int, Op},
    bytes::byte_slice,
    is_nullish, Heap, Intrinsic, Raw, RuntimeError,
};

/// The integer in these fields.
///
/// # Safety
///
/// `big` must be nullish or a live `u8[]`.
unsafe fn integer(small: Raw, big: Raw) -> Int {
    let small = small as i64;
    if is_nullish(big) {
        return Int::from(small);
    }
    // SAFETY: guaranteed by the caller.
    Int::from_bytes(small < 0, unsafe { byte_slice(big) })
}

/// The integer in these fields in base `radix`.
///
/// # Safety
///
/// As for [`integer`].
pub(crate) unsafe fn text(small: Raw, big: Raw, radix: u32) -> String {
    // SAFETY: guaranteed by the caller.
    unsafe { integer(small, big) }.to_text(radix)
}

impl Heap {
    /// The functions of `native:bigint`. Those that make a `bigint` give its
    /// `small` and append the bytes of its `big` to their last argument, an
    /// empty array; it has none if that stays empty.
    ///
    /// # Safety
    ///
    /// The arguments must be as the prelude's declarations say.
    pub(super) unsafe fn bigint_op(
        &mut self,
        op: Intrinsic,
        a: &[Raw],
    ) -> Result<Raw, RuntimeError> {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let (value, out) = match op {
                Intrinsic::BigBinary => {
                    let (x, y) = (integer(a[1], a[2]), integer(a[3], a[4]));
                    let value = x.binary(Op::ALL[a[0] as u32 as usize], &y);
                    let too_big = |_| RuntimeError::range("Maximum BigInt size exceeded");
                    (value.map_err(too_big)?, a[5])
                }
                Intrinsic::BigCompare => {
                    let order = integer(a[0], a[1]).compare(&integer(a[2], a[3]));
                    return Ok(order as i32 as u32 as Raw);
                }
                Intrinsic::BigText => return Ok(self.alloc_str(text(a[0], a[1], a[2] as u32))),
                Intrinsic::BigNumber => return Ok(integer(a[0], a[1]).to_number().to_bits()),
                Intrinsic::BigFrom => (Int::from_number(f64::from_bits(a[0])), a[1]),
                Intrinsic::BigParse => {
                    let digits = self.units(a[0]);
                    let units = (0..digits.len()).map(|i| digits.at(i));
                    let Some(value) = Int::from_text(units, a[1] as u32) else {
                        let text = self.units(a[2]).to_string_lossy();
                        let message = format!("Cannot convert {text} to a BigInt");
                        return Err(RuntimeError::syntax(message));
                    };
                    (value, a[3])
                }
                _ => unreachable!("no function of `native:bigint`"),
            };
            if let Some(small) = value.small() {
                return Ok(small as Raw);
            }
            self.bytes_append(out, &value.bytes())?;
            Ok(if value.is_negative() { -1i64 } else { 1 } as Raw)
        }
    }

    /// Whether two `bigint`s in these fields are the same.
    ///
    /// # Safety
    ///
    /// As for [`integer`].
    pub(super) unsafe fn same_integer(a: [Raw; 2], b: [Raw; 2]) -> bool {
        // SAFETY: guaranteed by the caller.
        let bytes = |big: Raw| (!is_nullish(big)).then(|| unsafe { byte_slice(big) });
        a[0] == b[0] && bytes(a[1]) == bytes(b[1])
    }
}
