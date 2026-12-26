//! Host-side asynchrony (M6.2, design doc 5.6) and timers (C6a).
//!
//! An async host function returns a Rust [`Future`]; TypeScript sees it
//! returning a `Promise`. The call starts the future and returns a pending
//! promise; the VM keeps the future with the (pinned) callbacks that
//! settle the promise. [`Vm::poll_pending`] polls the futures, settles the
//! promises of the finished ones and runs the microtasks they queue; it is
//! itself a poll function, so an executor drives the VM
//! ([`Vm::run_until_idle`] is the corresponding future, [`Vm::block_on_idle`]
//! runs it on a `tokio` runtime of its own).
//!
//! Timers (`setTimeout` / `setInterval`, built on the host functions
//! `__timerStart` / `__timerCancel`) are host futures sleeping with
//! `tokio::time`, so they need a `tokio` runtime with time enabled.

use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};

use tsl_interp::SharedPins;
use tsl_runtime::{Heap, Raw, RuntimeError};

use crate::{host::HostResult, Error, HostCx, HostFn, Result, TsValue, Type, Vm};

/// Converts a finished host future's result into a raw value.
pub(crate) type Finish = Box<dyn FnOnce(&mut Heap) -> std::result::Result<Raw, RuntimeError>>;

/// A started host future and the callbacks settling its promise.
struct PendingHost {
    future: Pin<Box<dyn Future<Output = Finish>>>,
    pins: SharedPins,
    /// Pin slots of the fulfill and reject callbacks (a timer has no
    /// reject callback).
    fulfill: u32,
    reject: Option<u32>,
    timer: Option<Timer>,
}

/// What orders and cancels a timer.
#[derive(Clone, Copy)]
struct Timer {
    id: f64,
    deadline: tokio::time::Instant,
    seq: u64,
}

/// The host futures of a VM (kept in its host data).
#[derive(Default)]
pub(crate) struct AsyncQueue {
    pending: Vec<PendingHost>,
    /// Timers started so far (orders timers with the same deadline).
    timers: u64,
    /// Timers cancelled while finished timers run (they are skipped).
    cancelled: Vec<f64>,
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
pub(crate) fn start<R: HostResult + 'static>(
    cx: &mut HostCx<'_>,
    future: impl Future<Output = R> + 'static,
    fulfill: Raw,
    reject: Raw,
) -> std::result::Result<Raw, RuntimeError> {
    let future = Box::pin(async move {
        let out = future.await;
        Box::new(move |heap: &mut Heap| out.into_result(heap)) as Finish
    });
    start_boxed(cx, future, fulfill, reject)
}

/// Starts a type-erased host future whose output produces a [`Finish`] closure.
pub(crate) fn start_boxed(
    cx: &mut HostCx<'_>,
    future: Pin<Box<dyn Future<Output = Finish>>>,
    fulfill: Raw,
    reject: Raw,
) -> std::result::Result<Raw, RuntimeError> {
    let pins = cx.pins();
    let (f, r) = {
        let mut p = pins.lock().expect("pins");
        (p.pin(fulfill), p.pin(reject))
    };
    let Some(queue) = cx.data::<AsyncQueue>() else {
        return Err(RuntimeError::host("async host functions are not set up"));
    };
    queue.pending.push(PendingHost {
        future,
        pins,
        fulfill: f,
        reject: Some(r),
        timer: None,
    });
    Ok(0)
}

/// `__timerStart(ms, id, f)`: calls `f(undefined)` after `ms`
/// milliseconds.
pub(crate) fn timer_start(
    cx: &mut HostCx<'_>,
    args: &[Raw],
) -> std::result::Result<Raw, RuntimeError> {
    let ms = f64::from_bits(args[0]).max(0.0);
    let id = f64::from_bits(args[1]);
    let pins = cx.pins();
    let f = pins.lock().expect("pins").pin(args[2]);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs_f64(ms / 1000.0);
    let future = Box::pin(async move {
        tokio::time::sleep_until(deadline).await;
        Box::new(|_: &mut Heap| Ok(0 as Raw)) as Finish
    });
    let Some(queue) = cx.data::<AsyncQueue>() else {
        return Err(RuntimeError::host("timers are not set up"));
    };
    queue.timers += 1;
    let seq = queue.timers;
    queue.pending.push(PendingHost {
        future,
        pins,
        fulfill: f,
        reject: None,
        timer: Some(Timer { id, deadline, seq }),
    });
    Ok(0)
}

/// `__timerCancel(id)`: cancels the timers started with `id`.
pub(crate) fn timer_cancel(
    cx: &mut HostCx<'_>,
    args: &[Raw],
) -> std::result::Result<Raw, RuntimeError> {
    let id = f64::from_bits(args[0]);
    let Some(queue) = cx.data::<AsyncQueue>() else {
        return Ok(0);
    };
    queue.cancelled.push(id);
    queue.pending.retain(|p| {
        let cancel = p.timer.is_some_and(|t| t.id == id);
        if cancel {
            p.pins.lock().expect("pins").unpin(p.fulfill);
        }
        !cancel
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

/// A finished host future: its result and the callbacks to call.
struct Finished {
    out: Finish,
    pins: SharedPins,
    fulfill: u32,
    reject: Option<u32>,
    timer: Option<Timer>,
}

impl Vm {
    /// Polls the started host futures: settles the promises of those that
    /// finished (and calls the callbacks of the timers that are due), each
    /// followed by the microtasks it queues, repeatedly. Ready when no host
    /// future and no timer is left; pending (with `cx`'s waker registered
    /// by the futures) otherwise.
    ///
    /// Timers sleep with `tokio::time`: poll inside a `tokio` runtime with
    /// time enabled.
    pub fn poll_pending(&mut self, cx: &mut Context<'_>) -> Poll<Result<()>> {
        loop {
            self.run_microtasks()?;
            let finished = self.poll_host(cx)?;
            match finished {
                Some(f) if f.is_empty() => return Poll::Pending,
                Some(f) => self.settle(f)?,
                None => return Poll::Ready(Ok(())),
            }
        }
    }

    /// Polls the started host futures; returns the finished ones (in the
    /// order to settle them), or `None` when no host future is left.
    fn poll_host(&mut self, cx: &mut Context<'_>) -> Result<Option<Vec<Finished>>> {
        let machine = self.machine_mut()?;
        let Some(queue) = machine
            .data_mut()
            .get_mut(&std::any::TypeId::of::<AsyncQueue>())
            .and_then(|b| b.downcast_mut::<AsyncQueue>())
        else {
            return Ok(None);
        };
        if queue.pending.is_empty() {
            return Ok(None);
        }
        let mut finished = Vec::new();
        queue
            .pending
            .retain_mut(|p| match p.future.as_mut().poll(cx) {
                Poll::Ready(out) => {
                    finished.push(Finished {
                        out,
                        pins: p.pins.clone(),
                        fulfill: p.fulfill,
                        reject: p.reject,
                        timer: p.timer,
                    });
                    false
                }
                Poll::Pending => true,
            });
        // Other host futures first (in the order they were started), then
        // the timers by deadline.
        finished.sort_by(|a, b| match (a.timer, b.timer) {
            (None, None) => std::cmp::Ordering::Equal,
            (None, Some(_)) => std::cmp::Ordering::Less,
            (Some(_), None) => std::cmp::Ordering::Greater,
            (Some(a), Some(b)) => (a.deadline, a.seq).cmp(&(b.deadline, b.seq)),
        });
        Ok(Some(finished))
    }

    /// Settles the promises of finished host futures and calls the due
    /// timers, each followed by its microtasks.
    fn settle(&mut self, finished: Vec<Finished>) -> Result<()> {
        let mut result = Ok(());
        for p in finished {
            let machine = self.machine_mut()?;
            let skip = result.is_err()
                || p.timer.is_some_and(|t| {
                    machine
                        .data_mut()
                        .get_mut(&std::any::TypeId::of::<AsyncQueue>())
                        .and_then(|b| b.downcast_mut::<AsyncQueue>())
                        .is_some_and(|q| q.cancelled.contains(&t.id))
                });
            let (f, r) = {
                let p2 = p.pins.lock().expect("pins");
                (p2.get(p.fulfill), p.reject.map(|r| p2.get(r)))
            };
            if !skip {
                let value = (p.out)(machine.heap());
                let call = match (value, r) {
                    (Ok(v), _) => machine.call_closure(f, &[v]),
                    (Err(e), Some(r)) => {
                        let message = e.message.to_raw(machine.heap());
                        machine.call_closure(r, &[message])
                    }
                    (Err(e), None) => Err(e),
                };
                result = call.map(|_| ()).map_err(Error::from);
            }
            {
                let mut pins = p.pins.lock().expect("pins");
                pins.unpin(p.fulfill);
                if let Some(r) = p.reject {
                    pins.unpin(r);
                }
            }
            if result.is_ok() && !skip {
                result = self.run_microtasks();
            }
        }
        if let Ok(m) = self.machine_mut() {
            if let Some(q) = m
                .data_mut()
                .get_mut(&std::any::TypeId::of::<AsyncQueue>())
                .and_then(|b| b.downcast_mut::<AsyncQueue>())
            {
                q.cancelled.clear();
            }
        }
        result
    }

    /// Runs host futures (and timers) and the microtasks they queue until
    /// none is left (a future for a `tokio` runtime with time enabled;
    /// other executors work when no timer is started).
    pub fn run_until_idle(&mut self) -> impl Future<Output = Result<()>> + '_ {
        std::future::poll_fn(move |cx| self.poll_pending(cx))
    }

    /// When the first timer is due, for an embedder running its own event
    /// loop instead of a `tokio` runtime (with [`Vm::run_timers`]); `None`
    /// without timers.
    pub fn next_timer(&mut self) -> Option<std::time::Instant> {
        let machine = self.machine_mut().ok()?;
        let queue = machine
            .data_mut()
            .get_mut(&std::any::TypeId::of::<AsyncQueue>())
            .and_then(|b| b.downcast_mut::<AsyncQueue>())?;
        queue
            .pending
            .iter()
            .filter_map(|p| p.timer.map(|t| t.deadline.into_std()))
            .min()
    }

    /// Calls the timers due at `now` (by deadline), each followed by its
    /// microtasks, without polling their futures: an embedder's event loop
    /// in place of [`Vm::poll_pending`] (a timer's future sleeps only once
    /// polled, so it needs no `tokio` runtime then). Timers they start are
    /// left for a later call.
    pub fn run_timers(&mut self, now: std::time::Instant) -> Result<()> {
        let machine = self.machine_mut()?;
        let Some(queue) = machine
            .data_mut()
            .get_mut(&std::any::TypeId::of::<AsyncQueue>())
            .and_then(|b| b.downcast_mut::<AsyncQueue>())
        else {
            return Ok(());
        };
        let now = tokio::time::Instant::from_std(now);
        let mut due = Vec::new();
        queue.pending.retain(|p| match p.timer {
            Some(t) if t.deadline <= now => {
                due.push(Finished {
                    out: Box::new(|_: &mut Heap| Ok(0 as Raw)),
                    pins: p.pins.clone(),
                    fulfill: p.fulfill,
                    reject: None,
                    timer: Some(t),
                });
                false
            }
            _ => true,
        });
        if due.is_empty() {
            return Ok(());
        }
        due.sort_by(|a, b| match (a.timer, b.timer) {
            (Some(a), Some(b)) => (a.deadline, a.seq).cmp(&(b.deadline, b.seq)),
            _ => std::cmp::Ordering::Equal,
        });
        self.settle(due)
    }

    fn has_pending_host(&mut self) -> bool {
        let Ok(machine) = self.machine_mut() else {
            return false;
        };
        machine
            .data_mut()
            .get_mut(&std::any::TypeId::of::<AsyncQueue>())
            .and_then(|b| b.downcast_mut::<AsyncQueue>())
            .is_some_and(|q| !q.pending.is_empty())
    }

    /// Like [`Vm::run_until_idle`], blocking the current thread on a
    /// `tokio` runtime of its own (inside a `tokio` runtime, await
    /// [`Vm::run_until_idle`] instead).
    pub fn block_on_idle(&mut self) -> Result<()> {
        self.run_microtasks()?;
        if !self.has_pending_host() {
            return Ok(());
        }
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(Error::State(
                "block_on_idle inside a tokio runtime: await run_until_idle instead".into(),
            ));
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| Error::State(format!("cannot start the event loop: {e}")))?;
        runtime.block_on(self.run_until_idle())
    }
}
