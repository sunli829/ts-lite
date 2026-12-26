//! Host functions and what they are given.

use native::Env;
use tsl_mir::ElemKind;
use tsl_runtime::{aux_of, native::VmCtx, str_ref, Heap, Raw, RuntimeError};

use super::{errors::error_of_object, native};
use crate::{enter::Unwind, read::ValueRef};

/// Values of any type the host makes available to its functions, one per
/// type ([`HostCx::data`]).
pub type HostData = std::collections::HashMap<std::any::TypeId, Box<dyn std::any::Any>>;

/// Objects pinned by the host (`Root` handles): GC roots until unpinned.
#[derive(Debug, Default)]
pub struct Pins {
    pub(super) slots: Vec<Raw>,
    free: Vec<u32>,
}

impl Pins {
    /// Pins `raw` (a reference); returns its slot.
    pub fn pin(&mut self, raw: Raw) -> u32 {
        match self.free.pop() {
            Some(i) => {
                self.slots[i as usize] = raw;
                i
            }
            None => {
                self.slots.push(raw);
                self.slots.len() as u32 - 1
            }
        }
    }

    pub fn get(&self, slot: u32) -> Raw {
        self.slots[slot as usize]
    }

    pub(crate) fn slots(&self) -> &[Raw] {
        &self.slots
    }

    pub fn unpin(&mut self, slot: u32) {
        self.slots[slot as usize] = 0;
        self.free.push(slot);
    }
}

/// The pins of a VM, shared with the `Root` handles.
pub type SharedPins = std::sync::Arc<std::sync::Mutex<Pins>>;

/// What host functions can access while they run.
pub struct HostCx<'a> {
    /// The running VM's context; its `env` is set during the call.
    ctx: *mut VmCtx,
    /// Text of string arguments converted by [`HostCx::str_for_call`].
    texts: Vec<Box<str>>,
    _env: std::marker::PhantomData<&'a mut ()>,
}

/// A function provided by the Rust host. Arguments and the result are raw
/// values whose meaning follows the declared signature.
/// Host functions may run again while they run (when TypeScript code they
/// call calls them), so they are `Fn`; keep state in host data or cells.
pub type HostFn = Box<dyn Fn(&mut HostCx<'_>, &[Raw]) -> Result<Raw, RuntimeError>>;

/// Calls a host function; a panic becomes a host error.
pub(crate) fn call_host_fn(
    f: &HostFn,
    cx: &mut HostCx<'_>,
    args: &[Raw],
    name: &str,
) -> Result<Raw, RuntimeError> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(cx, args))) {
        Ok(r) => r,
        Err(panic) => {
            let message = panic
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".to_string());
            Err(RuntimeError::host(format!(
                "host function `{name}` panicked: {message}"
            )))
        }
    }
}

const _: () = assert!(tsl_mir::UNDEFINED_F64_BITS == tsl_runtime::UNDEFINED_F64);

impl HostCx<'_> {
    pub(crate) fn new(ctx: *mut VmCtx) -> Self {
        Self {
            ctx,
            texts: Vec::new(),
            _env: std::marker::PhantomData,
        }
    }

    fn env(&mut self) -> &mut Env<'_> {
        // SAFETY: `ctx.env` points to the environment of this call.
        unsafe { native::env(self.ctx) }
    }

    /// The host's value of type `T` (set with `Vm::set_data`).
    pub fn data<T: 'static>(&mut self) -> Option<&mut T> {
        self.env()
            .data
            .get_mut(&std::any::TypeId::of::<T>())
            .and_then(|b| b.downcast_mut())
    }

    /// The VM's heap, for converting values.
    pub fn heap(&mut self) -> &mut Heap {
        self.env().heap
    }

    /// Reads `raw`, an argument of a parameter of type `any` (or of
    /// another reference type), in place.
    pub fn value(&mut self, raw: Raw) -> ValueRef<'_> {
        let env = self.env();
        // SAFETY: arguments are live during the call, and the borrow keeps
        // the heap from changing.
        unsafe {
            ValueRef::new(
                env.heap,
                &env.vm.prog,
                env.vm.first_class,
                ElemKind::Ref,
                raw,
            )
        }
    }

    /// The VM's pins, for keeping objects alive after the call.
    pub fn pins(&mut self) -> SharedPins {
        self.env().vm.pins.clone()
    }

    /// Calls a TypeScript function value (`closure`) with raw arguments
    /// from inside a host function. An error thrown by the function is
    /// returned.
    pub fn call(&mut self, closure: Raw, args: &[Raw]) -> Result<Raw, RuntimeError> {
        let mut all = Vec::with_capacity(args.len() + 1);
        all.push(closure);
        all.extend_from_slice(args);
        // SAFETY: `closure` is a live closure object; the context belongs
        // to the running VM.
        unsafe {
            let callee = aux_of(closure);
            let r = native::calls::call_func(self.ctx, callee, &all);
            let c = &mut *self.ctx;
            c.trace_len = 0;
            let e = native::env(self.ctx);
            match e.take_pending(c) {
                None => Ok(r),
                Some(Unwind::Error(err)) => Err(err),
                Some(Unwind::Thrown(exc)) => {
                    let info = e.vm.prog.errors.as_ref().expect("error classes");
                    Err(error_of_object(info, exc))
                }
            }
        }
    }

    /// Reads a `string` argument (unpaired surrogates become U+FFFD).
    pub fn str(&self, raw: Raw) -> std::borrow::Cow<'_, str> {
        // SAFETY: string registers always hold references created by this
        // VM's heap, which outlives `self`.
        unsafe { str_ref(raw) }
    }

    /// Reads a `string` argument as text that stays valid until the host
    /// function returns (for the native module interface, which borrows
    /// text): converted text is kept by the call.
    pub fn str_for_call(&mut self, raw: Raw) -> *const str {
        // SAFETY: as for `str`.
        match unsafe { str_ref(raw) } {
            std::borrow::Cow::Borrowed(s) => s,
            std::borrow::Cow::Owned(s) => {
                let text = s.into_boxed_str();
                // The text of a box does not move when the box does.
                let p: *const str = &*text;
                self.texts.push(text);
                p
            }
        }
    }

    /// Creates a `string` to return to TypeScript.
    pub fn alloc_str(&mut self, text: impl AsRef<str>) -> Raw {
        self.heap().alloc_str(text)
    }
}
