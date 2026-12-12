//! Size classes for small objects.

/// Slot sizes in bytes. Above 128 bytes, successive classes differ by at
/// most 25%, which bounds internal fragmentation.
pub const CLASS_SIZES: [u32; 33] = [
    16, 24, 32, 48, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 640, 768, 896,
    1024, 1280, 1536, 1792, 2048, 2560, 3072, 3584, 4096, 5120, 6144, 7168, 8192,
];

/// Objects larger than this get a span of their own.
pub const MAX_SMALL: usize = 8192;

/// The smallest class whose slots fit `size` bytes, or `None` for large
/// objects.
#[inline]
pub fn class_of(size: usize) -> Option<usize> {
    if size > MAX_SMALL {
        return None;
    }
    if size <= 16 {
        return Some(0);
    }
    if size <= 24 {
        return Some(1);
    }
    if size <= 128 {
        return Some(size.div_ceil(16));
    }
    CLASS_SIZES.iter().position(|&c| c as usize >= size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_fit_their_sizes() {
        for size in 1..=MAX_SMALL {
            let c = class_of(size).unwrap();
            assert!(CLASS_SIZES[c] as usize >= size);
            if c > 0 {
                assert!((CLASS_SIZES[c - 1] as usize) < size, "size {size}");
            }
        }
        assert_eq!(class_of(MAX_SMALL + 1), None);
    }
}
