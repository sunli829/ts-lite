//! The interface between the interpreter and natively compiled (JIT) code.

/// Shared state passed to native code as its first argument.
#[repr(C)]
#[derive(Debug)]
pub struct VmCtx {
    /// A pending error ([`pending`] codes) set by native code; the caller
    /// returns immediately when it is not zero.
    pub pending: u32,
    pub _pad: u32,
    /// The module's global variables (raw values).
    pub globals: *mut u64,
    /// Native code reports a stack overflow when the stack pointer goes
    /// below this address.
    pub stack_limit: usize,
    /// While an error unwinds, each native frame appends its function
    /// index here (innermost first), up to `trace_cap` entries.
    pub trace: *mut u32,
    pub trace_len: u32,
    pub trace_cap: u32,
}

impl Default for VmCtx {
    fn default() -> Self {
        Self {
            pending: 0,
            _pad: 0,
            globals: std::ptr::null_mut(),
            stack_limit: 0,
            trace: std::ptr::null_mut(),
            trace_len: 0,
            trace_cap: 0,
        }
    }
}

/// Byte offsets of [`VmCtx`] fields, used by generated code.
pub mod ctx_offset {
    pub const PENDING: i32 = 0;
    pub const GLOBALS: i32 = 8;
    pub const STACK_LIMIT: i32 = 16;
    pub const TRACE: i32 = 24;
    pub const TRACE_LEN: i32 = 32;
    pub const TRACE_CAP: i32 = 36;

    use std::mem::offset_of;

    use super::VmCtx;
    const _: () = {
        assert!(offset_of!(VmCtx, pending) == PENDING as usize);
        assert!(offset_of!(VmCtx, globals) == GLOBALS as usize);
        assert!(offset_of!(VmCtx, stack_limit) == STACK_LIMIT as usize);
        assert!(offset_of!(VmCtx, trace) == TRACE as usize);
        assert!(offset_of!(VmCtx, trace_len) == TRACE_LEN as usize);
        assert!(offset_of!(VmCtx, trace_cap) == TRACE_CAP as usize);
    };
}

/// Error codes in [`VmCtx::pending`].
pub mod pending {
    pub const NONE: u32 = 0;
    pub const DIV_ZERO: u32 = 1;
    pub const REM_ZERO: u32 = 2;
    pub const STACK_OVERFLOW: u32 = 3;
    pub const UNREACHABLE: u32 = 4;
}

/// Entry point of a natively compiled function: takes the context and
/// the raw arguments, returns the raw result (0 for `void`).
pub type NativeFn = unsafe extern "C" fn(*mut VmCtx, *const u64) -> u64;

/// Natively compiled functions of a program.
pub struct NativeCode {
    /// Entry point per function index, `None` for interpreted functions.
    pub entries: Vec<Option<NativeFn>>,
    /// Keeps the executable memory alive.
    pub owner: Box<dyn std::any::Any>,
}

impl NativeCode {
    /// Number of natively compiled functions.
    pub fn compiled(&self) -> usize {
        self.entries.iter().filter(|e| e.is_some()).count()
    }
}

impl std::fmt::Debug for NativeCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "NativeCode({} functions)", self.compiled())
    }
}

/// The runtime error for a pending code.
pub fn pending_error(code: u32) -> crate::RuntimeError {
    use crate::{ErrorKind, RuntimeError};
    match code {
        pending::DIV_ZERO => RuntimeError::range("integer division by zero"),
        pending::REM_ZERO => RuntimeError::range("integer remainder by zero"),
        pending::STACK_OVERFLOW => RuntimeError::range("maximum call stack size exceeded"),
        _ => RuntimeError::new(ErrorKind::InternalError, "reached unreachable code"),
    }
}
