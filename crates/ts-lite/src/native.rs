//! Loading static and dynamically linked native extensions (`tsl-abi`,
//! design doc 6.8).

mod api;
mod register;
mod task;

pub(crate) use api::{NativeData, VmArgs};

/// The `n` elements at `ptr`; none when it is null.
///
/// # Safety
///
/// Unless it is null, `ptr` points to `n` elements that stay valid and
/// unchanged for `'a`.
unsafe fn slice<'a, T>(ptr: *const T, n: u32) -> &'a [T] {
    if ptr.is_null() {
        return &[];
    }
    unsafe { std::slice::from_raw_parts(ptr, n as usize) }
}
