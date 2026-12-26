//! Fuel and interruption.

use tsl_runtime::{native::VmCtx, Heap, RuntimeError};

/// Fuel moved into `VmCtx::fuel` at a time.
pub(crate) const FUEL_SLICE: u64 = 10_000;

/// Resource limits of a machine (design doc 6.7). When enabled, loop back
/// edges and function entries decrement `VmCtx::fuel`; when it runs out,
/// [`Limits::tick`] checks for interrupts and limits and refills it.
#[derive(Debug, Default)]
pub struct Limits {
    pub enabled: bool,
    /// Set from any thread to stop execution.
    pub interrupt: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Fuel not yet moved into `VmCtx::fuel` (`None`: unlimited).
    pub reserve: Option<u64>,
    /// Maximum bytes of live heap objects after a collection.
    pub max_heap: Option<usize>,
    pub(crate) heap_exceeded: bool,
}

impl Limits {
    /// Called when `VmCtx::fuel` ran out.
    pub(crate) fn tick(&mut self, ctx: &mut VmCtx) -> Result<(), RuntimeError> {
        use std::sync::atomic::Ordering;
        if self.interrupt.swap(false, Ordering::Relaxed) {
            ctx.fuel = 0;
            return Err(RuntimeError::interrupted("execution was interrupted"));
        }
        if std::mem::take(&mut self.heap_exceeded) {
            ctx.fuel = 0;
            return Err(RuntimeError::interrupted(format!(
                "the heap limit of {} bytes was exceeded",
                self.max_heap.unwrap_or(0)
            )));
        }
        match &mut self.reserve {
            None => ctx.fuel = FUEL_SLICE as i64,
            Some(0) => {
                ctx.fuel = 0;
                return Err(RuntimeError::interrupted("out of fuel"));
            }
            Some(r) => {
                let take = (*r).min(FUEL_SLICE);
                *r -= take;
                ctx.fuel = take as i64;
            }
        }
        Ok(())
    }

    /// After a collection: notes whether live objects exceed the limit
    /// (execution stops at the next check).
    pub(crate) fn after_gc(&mut self, heap: &Heap, ctx: &mut VmCtx) {
        // Publish the write barrier's state to generated code.
        ctx.gc_marking = heap.is_marking() as u32;
        // While marking, garbage is not freed yet.
        if !heap.is_marking()
            && self
                .max_heap
                .is_some_and(|max| heap.stats().bytes_in_use > max)
        {
            self.heap_exceeded = true;
            ctx.fuel = -1;
        }
    }
}
