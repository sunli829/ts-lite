//! Runtime support shared by the execution engines: strings, number
//! formatting and conversions, runtime errors.
//!
//! In this first version strings live in a VM-owned arena ([`Heap`]) and
//! are freed when the VM is dropped; the garbage-collected heap (design doc
//! section 4) replaces it in a later stage.

pub mod num;

use std::fmt;

/// A raw 64-bit register value. Its meaning depends on the static type.
pub type Raw = u64;

/// Kinds of runtime errors, named after the TypeScript errors they become.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    RangeError,
    TypeError,
    /// An error returned by a Rust host function.
    HostError,
    /// The VM reached a state the compiler guarantees impossible.
    InternalError,
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ErrorKind::RangeError => "RangeError",
            ErrorKind::TypeError => "TypeError",
            ErrorKind::HostError => "HostError",
            ErrorKind::InternalError => "InternalError",
        })
    }
}

/// An uncaught error while running TypeScript code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeError {
    pub kind: ErrorKind,
    pub message: String,
    /// Function names, innermost first.
    pub stack: Vec<String>,
}

impl RuntimeError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            stack: Vec::new(),
        }
    }

    pub fn range(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::RangeError, message)
    }

    pub fn host(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::HostError, message)
    }
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind, self.message)?;
        for frame in &self.stack {
            write!(f, "\n    at {frame}")?;
        }
        Ok(())
    }
}

impl std::error::Error for RuntimeError {}

/// A string object.
#[derive(Debug)]
pub struct RtStr {
    pub text: Box<str>,
}

/// Owns the runtime's heap objects.
#[derive(Debug, Default)]
pub struct Heap {
    // Boxed so that a string keeps its address when the vector grows.
    #[allow(clippy::vec_box)]
    strings: Vec<Box<RtStr>>,
}

impl Heap {
    pub fn new() -> Self {
        Self::default()
    }

    /// Allocates a string and returns its raw reference.
    pub fn alloc_str(&mut self, text: impl Into<Box<str>>) -> Raw {
        let obj = Box::new(RtStr { text: text.into() });
        let raw = &*obj as *const RtStr as Raw;
        self.strings.push(obj);
        raw
    }

    /// Number of live string objects (for tests).
    pub fn string_count(&self) -> usize {
        self.strings.len()
    }
}

/// Reads a string reference.
///
/// # Safety
///
/// `raw` must come from [`Heap::alloc_str`] of a heap that is still alive,
/// and the returned reference must not outlive that heap.
pub unsafe fn str_ref<'a>(raw: Raw) -> &'a str {
    // SAFETY: guaranteed by the caller.
    unsafe { &(*(raw as *const RtStr)).text }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_round_trip() {
        let mut heap = Heap::new();
        let a = heap.alloc_str("héllo");
        let b = heap.alloc_str(String::from("x"));
        // SAFETY: both come from `heap`, which is alive.
        unsafe {
            assert_eq!(str_ref(a), "héllo");
            assert_eq!(str_ref(b), "x");
        }
        assert_eq!(heap.string_count(), 2);
    }
}
