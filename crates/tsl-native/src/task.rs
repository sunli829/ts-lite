//! Futures of async host functions, polled by the VM.

use std::{
    cell::Cell,
    ffi::c_void,
    future::Future,
    mem::ManuallyDrop,
    pin::Pin,
    task::{Context, Poll, RawWaker, RawWakerVTable, Waker},
};

use tsl_abi::{
    TslAsyncTask, TslCx, TslError, TslHostApi, TslRaw, TslWaker, TSL_OK, TSL_POLL_PENDING,
    TSL_POLL_READY,
};

use super::{
    desc::{panic_message, write_error},
    values::{HostCx, HostError, HostResult},
    PollGuard,
};

/// `RawWakerVTable` for a borrowed `*const TslWaker` (stack-allocated by the VM
/// for the duration of `poll`).
static BORROWED_WAKER_VTABLE: RawWakerVTable = RawWakerVTable::new(
    waker_clone,
    // (Woken, it is still the VM's.)
    waker_wake_by_ref,
    waker_wake_by_ref,
    |_| {},
);

/// `RawWakerVTable` for an owned `Box<TslWaker>` created by cloning a VM waker.
static OWNED_WAKER_VTABLE: RawWakerVTable = RawWakerVTable::new(
    waker_clone,
    waker_wake_owned,
    waker_wake_by_ref,
    waker_drop_owned,
);

unsafe fn waker_clone(ptr: *const ()) -> RawWaker {
    // SAFETY: `ptr` is a valid `*const TslWaker`.
    unsafe {
        let w = &*(ptr as *const TslWaker);
        let cloned = (w.clone_fn)(w.data);
        RawWaker::new(
            Box::into_raw(Box::new(cloned)) as *const (),
            &OWNED_WAKER_VTABLE,
        )
    }
}

unsafe fn waker_wake_owned(ptr: *const ()) {
    // SAFETY: `ptr` was allocated with `Box::into_raw(Box::new(TslWaker))`.
    unsafe {
        let w = Box::from_raw(ptr as *mut TslWaker);
        (w.wake_fn)(w.data);
    }
}

unsafe fn waker_wake_by_ref(ptr: *const ()) {
    // SAFETY: `ptr` is a valid `*const TslWaker`.
    unsafe {
        let w = &*(ptr as *const TslWaker);
        (w.wake_by_ref_fn)(w.data);
    }
}

unsafe fn waker_drop_owned(ptr: *const ()) {
    // SAFETY: `ptr` was allocated with `Box::into_raw(Box::new(TslWaker))`.
    unsafe {
        let w = Box::from_raw(ptr as *mut TslWaker);
        (w.drop_fn)(w.data);
    }
}

struct NativeTask<Fut, R> {
    fut: Option<Pin<Box<Fut>>>,
    out: Option<Result<R, String>>,
    poll_guard: Option<PollGuard>,
}

/// `fut` as a task the VM polls and drops.
pub(super) fn async_task<Fut, R>(fut: Fut, poll_guard: Option<PollGuard>) -> TslAsyncTask
where
    Fut: Future<Output = R> + 'static,
    R: HostResult + 'static,
{
    let task = Box::new(NativeTask::<Fut, R> {
        fut: Some(Box::pin(fut)),
        out: None,
        poll_guard,
    });
    TslAsyncTask {
        state: Box::into_raw(task) as *mut c_void,
        poll: poll_task::<Fut, R>,
        finish: finish_task::<Fut, R>,
        drop_fn: drop_task::<Fut, R>,
    }
}

unsafe extern "C" fn poll_task<Fut, R>(state: *mut c_void, tsl_waker: *const TslWaker) -> i32
where
    Fut: Future<Output = R> + 'static,
    R: HostResult + 'static,
{
    // SAFETY: `state` is a live `NativeTask<Fut, R>` and `tsl_waker` is valid
    // for the duration of this call.
    unsafe {
        let task = &mut *(state as *mut NativeTask<Fut, R>);
        if task.out.is_some() {
            return TSL_POLL_READY;
        }
        let raw = RawWaker::new(tsl_waker as *const (), &BORROWED_WAKER_VTABLE);
        let waker = ManuallyDrop::new(Waker::from_raw(raw));
        let mut cx = Context::from_waker(&waker);
        let guard = task.poll_guard;
        let fut = task.fut.as_mut().expect("polled after completion");
        let ready = Cell::new(false);
        let mut out_slot: Option<Result<R, String>> = None;
        let mut do_poll = || {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                fut.as_mut().poll(&mut cx)
            }));
            match res {
                Ok(Poll::Pending) => {}
                Ok(Poll::Ready(val)) => {
                    out_slot = Some(Ok(val));
                    ready.set(true);
                }
                Err(panic) => {
                    out_slot = Some(Err(panic_message(panic)));
                    ready.set(true);
                }
            }
        };
        if let Some(g) = guard {
            g(&mut do_poll);
        } else {
            do_poll();
        }
        if ready.get() {
            task.fut = None;
            task.out = out_slot;
            TSL_POLL_READY
        } else {
            TSL_POLL_PENDING
        }
    }
}

unsafe extern "C" fn finish_task<Fut, R>(
    state: *mut c_void,
    api: *const TslHostApi,
    cx: *mut TslCx,
    ret: *mut TslRaw,
    error: *mut TslError,
) -> i32
where
    Fut: Future<Output = R> + 'static,
    R: HostResult + 'static,
{
    // SAFETY: `state` is consumed once by `finish_task`;
    // `api`/`cx`/`ret`/`error` are valid pointers from the VM.
    unsafe {
        let task = Box::from_raw(state as *mut NativeTask<Fut, R>);
        let mut host_cx = HostCx {
            api: &*api,
            cx,
            poll_guard: task.poll_guard,
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match task.out {
            Some(Ok(val)) => val.into_result(&mut host_cx),
            Some(Err(msg)) => Err(HostError::msg(msg)),
            None => Err(HostError::msg("async native task finished without output")),
        }));
        match result {
            Ok(Ok(v)) => {
                *ret = v;
                TSL_OK
            }
            Ok(Err(e)) => {
                write_error(error, e);
                tsl_abi::TSL_ERROR
            }
            Err(panic) => {
                write_error(error, HostError::msg(panic_message(panic)));
                tsl_abi::TSL_ERROR
            }
        }
    }
}

unsafe extern "C" fn drop_task<Fut, R>(state: *mut c_void) {
    if !state.is_null() {
        // SAFETY: allocated with `Box::into_raw` in `start_async`.
        unsafe { drop(Box::from_raw(state as *mut NativeTask<Fut, R>)) };
    }
}
