//! Host-side asynchrony (M6.2, design doc 5.6).
//!
//! An async host function returns a Rust [`Future`]; TypeScript sees it
//! returning a `Promise`. The call starts the future and returns a pending
//! promise; the VM keeps the future with the (pinned) callbacks that
//! settle the promise. [`Vm::poll_pending`] polls the futures, settles the
//! promises of the finished ones and runs the microtasks they queue; it is
//! itself a poll function, so any executor can drive the VM
//! ([`Vm::run_until_idle`] is the corresponding future, [`Vm::block_on_idle`]
//! a minimal blocking loop).

use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
};

use tsl_interp::SharedPins;
use tsl_runtime::{Heap, Raw, RuntimeError};

use crate::{host::HostResult, HostCx, HostFn, Result, TsValue, Type, Vm};

/// Converts a finished host future's result into a raw value.
type Finish = Box<dyn FnOnce(&mut Heap) -> std::result::Result<Raw, RuntimeError>>;

/// A started host future and the callbacks settling its promise.
struct PendingHost {
    future: Pin<Box<dyn Future<Output = Finish>>>,
    pins: SharedPins,
    /// Pin slots of the fulfill and reject callbacks.
    fulfill: u32,
    reject: u32,
}

/// The host futures of a VM (kept in its host data).
#[derive(Default)]
pub(crate) struct AsyncQueue {
    pending: Vec<PendingHost>,
}

/// Rust closures returning futures, usable as async host functions. `M`
/// distinguishes the signatures; it is inferred.
pub trait IntoAsyncHostFn<M> {
    fn params(&self) -> Vec<Type>;
    /// The type of the promised value.
    fn ret(&self) -> Type;
    fn into_host_fn(self) -> HostFn;
}

/// Starts `future` for the promise settled by the callbacks `fulfill` and
/// `reject` (the last two arguments of the call).
fn start<R: HostResult + 'static>(
    cx: &mut HostCx<'_>,
    future: impl Future<Output = R> + 'static,
    fulfill: Raw,
    reject: Raw,
) -> std::result::Result<Raw, RuntimeError> {
    let pins = cx.pins();
    let (f, r) = {
        let mut p = pins.lock().expect("pins");
        (p.pin(fulfill), p.pin(reject))
    };
    let future = Box::pin(async move {
        let out = future.await;
        Box::new(move |heap: &mut Heap| out.into_result(heap)) as Finish
    });
    let Some(queue) = cx.data::<AsyncQueue>() else {
        return Err(RuntimeError::host("async host functions are not set up"));
    };
    queue.pending.push(PendingHost {
        future,
        pins,
        fulfill: f,
        reject: r,
    });
    Ok(0)
}

macro_rules! into_async_fn {
    ($($a:ident),*) => {
        impl<F, Fut, R, $($a,)*> IntoAsyncHostFn<fn($($a,)*) -> R> for F
        where
            F: Fn($($a),*) -> Fut + 'static,
            Fut: Future<Output = R> + 'static,
            R: HostResult + 'static,
            $($a: TsValue,)*
        {
            fn params(&self) -> Vec<Type> {
                vec![$($a::ts_type()),*]
            }

            fn ret(&self) -> Type {
                R::ts_type()
            }

            #[allow(non_snake_case, unused_mut, unused_variables, unused_assignments)]
            fn into_host_fn(self) -> HostFn {
                Box::new(move |cx: &mut HostCx<'_>, args: &[Raw]| {
                    let mut i = 0;
                    $(let $a = $a::from_raw(args[i]); i += 1;)*
                    let future = (self)($($a),*);
                    start(cx, future, args[i], args[i + 1])
                })
            }
        }
    };
}

into_async_fn!();
into_async_fn!(A);
into_async_fn!(A, B);
into_async_fn!(A, B, C);
into_async_fn!(A, B, C, D);
into_async_fn!(A, B, C, D, E);
into_async_fn!(A, B, C, D, E, G);

/// Wakes the thread blocked in [`Vm::block_on_idle`].
struct ThreadWaker(std::thread::Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

impl Vm {
    /// Polls the started host futures: settles the promises of those that
    /// finished and runs the microtasks, repeatedly. Ready when no host
    /// future is left; pending (with `cx`'s waker registered by the
    /// futures) otherwise.
    pub fn poll_pending(&mut self, cx: &mut Context<'_>) -> Poll<Result<()>> {
        loop {
            self.run_microtasks()?;
            let machine = self.machine_mut()?;
            let Some(queue) = machine
                .data_mut()
                .get_mut(&std::any::TypeId::of::<AsyncQueue>())
                .and_then(|b| b.downcast_mut::<AsyncQueue>())
            else {
                return Poll::Ready(Ok(()));
            };
            let mut pending = std::mem::take(&mut queue.pending);
            if pending.is_empty() {
                return Poll::Ready(Ok(()));
            }
            let mut finished = Vec::new();
            pending.retain_mut(|p| match p.future.as_mut().poll(cx) {
                Poll::Ready(out) => {
                    finished.push((out, p.pins.clone(), p.fulfill, p.reject));
                    false
                }
                Poll::Pending => true,
            });
            // Futures started while settling go after the remaining ones.
            if let Some(queue) = machine
                .data_mut()
                .get_mut(&std::any::TypeId::of::<AsyncQueue>())
                .and_then(|b| b.downcast_mut::<AsyncQueue>())
            {
                pending.append(&mut queue.pending);
                queue.pending = pending;
            }
            if finished.is_empty() {
                return Poll::Pending;
            }
            for (out, pins, fulfill, reject) in finished {
                let (f, r) = {
                    let p = pins.lock().expect("pins");
                    (p.get(fulfill), p.get(reject))
                };
                let result = out(machine.heap());
                let call = match result {
                    Ok(v) => machine.call_closure(f, &[v]),
                    Err(e) => {
                        let message = e.message.to_raw(machine.heap());
                        machine.call_closure(r, &[message])
                    }
                };
                {
                    let mut p = pins.lock().expect("pins");
                    p.unpin(fulfill);
                    p.unpin(reject);
                }
                call?;
            }
        }
    }

    /// Runs host futures and microtasks until no host future is left (a
    /// future for any executor, e.g. `tokio`).
    pub fn run_until_idle(&mut self) -> impl Future<Output = Result<()>> + '_ {
        std::future::poll_fn(move |cx| self.poll_pending(cx))
    }

    /// Like [`Vm::run_until_idle`], blocking the current thread (for hosts
    /// without an async runtime).
    pub fn block_on_idle(&mut self) -> Result<()> {
        let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
        let mut cx = Context::from_waker(&waker);
        loop {
            match self.poll_pending(&mut cx) {
                Poll::Ready(r) => return r,
                Poll::Pending => std::thread::park(),
            }
        }
    }
}
