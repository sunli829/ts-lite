//! Work done outside the VM's thread ([`spawn_blocking`], [`sleep_ms`]).

use std::{
    ffi::c_void,
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    task::{Context, Poll, Waker},
};

use tsl_abi::TslHostApi;

pub(super) static HOST_API_PTR: AtomicUsize = AtomicUsize::new(0);

fn host_api() -> Option<&'static TslHostApi> {
    let ptr = HOST_API_PTR.load(Ordering::Acquire) as *const TslHostApi;
    if ptr.is_null() {
        None
    } else {
        // SAFETY: stored from the VM's static `TslHostApi` table at entry time.
        Some(unsafe { &*ptr })
    }
}

/// What work the VM does elsewhere gives, and who waits for it.
struct Outcome<T>(Mutex<(Option<T>, Option<Waker>)>);

impl<T> Outcome<T> {
    fn set(&self, value: T) {
        let waker = {
            let mut state = self.0.lock().expect("host work state");
            state.0 = Some(value);
            state.1.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

/// Work that `start` hands to the VM when first polled.
struct HostWork<T, S> {
    start: Option<S>,
    outcome: Arc<Outcome<T>>,
}

impl<T, S: FnOnce(Arc<Outcome<T>>)> HostWork<T, S> {
    fn new(start: S) -> Self {
        Self {
            start: Some(start),
            outcome: Arc::new(Outcome(Mutex::new((None, None)))),
        }
    }
}

impl<T, S> Unpin for HostWork<T, S> {}

impl<T, S: FnOnce(Arc<Outcome<T>>)> Future for HostWork<T, S> {
    type Output = T;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        {
            let mut state = self.outcome.0.lock().expect("host work state");
            if let Some(value) = state.0.take() {
                return Poll::Ready(value);
            }
            state.1 = Some(cx.waker().clone());
        }
        if let Some(start) = self.start.take() {
            start(self.outcome.clone());
        }
        Poll::Pending
    }
}

/// Runs a blocking closure on the host VM's managed blocking thread pool
/// (Tokio `spawn_blocking`) and resolves as a `Future`, without requiring the
/// extension to bundle its own thread pool or Tokio runtime.
pub fn spawn_blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = T> {
    type Work<F, T> = (F, Arc<Outcome<std::thread::Result<T>>>);

    unsafe extern "C" fn run<F: FnOnce() -> T, T>(work: *mut c_void) {
        // SAFETY: allocated with `Box::into_raw` below.
        let (f, outcome) = *unsafe { Box::from_raw(work as *mut Work<F, T>) };
        outcome.set(std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)));
    }

    fn start<F, T>(f: F, outcome: Arc<Outcome<std::thread::Result<T>>>)
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        let work: Box<Work<F, T>> = Box::new((f, outcome));
        let work = Box::into_raw(work) as *mut c_void;
        if let Some(api) = host_api() {
            // SAFETY: `run::<F, T>` owns and frees `work`.
            unsafe { (api.spawn_blocking)(run::<F, T>, work) };
        } else {
            let addr = work as usize;
            // SAFETY: as above.
            std::thread::spawn(move || unsafe { run::<F, T>(addr as *mut c_void) });
        }
    }

    let mut work = HostWork::new(|outcome| start(f, outcome));
    std::future::poll_fn(move |cx| {
        let done = Pin::new(&mut work).poll(cx);
        done.map(|r| r.unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
    })
}

/// Sleeps asynchronously for `ms` milliseconds using the host VM's timer
/// (Tokio timer wheel), without requiring the extension to bundle Tokio.
pub fn sleep_ms(ms: u64) -> impl Future<Output = ()> {
    unsafe extern "C" fn on_timer(outcome: *mut c_void) {
        // SAFETY: created via `Arc::into_raw` below.
        unsafe { Arc::from_raw(outcome as *const Outcome<()>) }.set(());
    }

    HostWork::new(move |outcome| {
        let outcome = Arc::into_raw(outcome) as *mut c_void;
        if let Some(api) = host_api() {
            // SAFETY: `on_timer` takes over the reference `outcome` holds.
            unsafe { (api.sleep_ms)(ms, on_timer, outcome) };
        } else {
            let addr = outcome as usize;
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(ms));
                // SAFETY: as above.
                unsafe { on_timer(addr as *mut c_void) };
            });
        }
    })
}
