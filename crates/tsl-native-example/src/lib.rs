//! An example ts-lite extension: built as both an `rlib` (static linking via
//! `Vm::register_extension`) and a `cdylib` (dynamic linking via
//! `Vm::load_native`), depending only on `tsl-native`.

use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicI32, Ordering},
        Arc, Mutex,
    },
    task::{Context, Poll, Waker},
    time::Duration,
};

use tsl_native::{ts_module, Extension};

pub const EXAMPLE_TS: &str = include_str!("../ts/example.ts");

/// A minimal cross-thread future with zero external runtime dependencies,
/// exercising `TslWaker` clone + cross-thread wake across the C ABI boundary.
struct DelayedValue<T> {
    state: Arc<Mutex<(Option<T>, Option<Waker>)>>,
}

impl<T: Send + 'static> DelayedValue<T> {
    fn spawn(delay_ms: i32, compute: impl FnOnce() -> T + Send + 'static) -> Self {
        let state: Arc<Mutex<(Option<T>, Option<Waker>)>> = Arc::new(Mutex::new((None, None)));
        let state_bg = Arc::clone(&state);
        std::thread::spawn(move || {
            if delay_ms > 0 {
                std::thread::sleep(Duration::from_millis(delay_ms as u64));
            }
            let val = compute();
            let waker = {
                let mut g = state_bg.lock().unwrap();
                g.0 = Some(val);
                g.1.take()
            };
            if let Some(w) = waker {
                w.wake();
            }
        });
        Self { state }
    }
}

impl<T> Future for DelayedValue<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut g = self.state.lock().unwrap();
        if let Some(v) = g.0.take() {
            Poll::Ready(v)
        } else {
            g.1 = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

#[ts_module(name = "native:example")]
mod example {
    use tsl_native::{HostCx, HostError, TsFunc};

    use super::{AtomicI32, DelayedValue, Ordering};

    /// Upper-cases `s`.
    #[ts_fn]
    pub fn shout(s: &str) -> String {
        s.to_uppercase() + "!"
    }

    #[ts_fn]
    pub fn mean(xs: &[f64]) -> f64 {
        if xs.is_empty() {
            0.0
        } else {
            xs.iter().sum::<f64>() / xs.len() as f64
        }
    }

    /// Brightens pixels in place.
    #[ts_fn]
    pub fn brighten(pixels: &mut [u8], by: i32) {
        for p in pixels.iter_mut() {
            *p = (*p as i32 + by).clamp(0, 255) as u8;
        }
    }

    #[ts_fn]
    pub fn safe_div(a: i32, b: i32) -> Result<i32, HostError> {
        if b == 0 {
            return Err(HostError::range_error("division by zero"));
        }
        Ok(a / b)
    }

    #[ts_fn]
    pub fn first_len(words: Vec<String>) -> Option<i32> {
        words.first().map(|w| w.len() as i32)
    }

    #[ts_fn]
    pub fn sum_by(cx: &mut HostCx, xs: Vec<i32>, f: TsFunc<(i32,), i32>) -> Result<i32, HostError> {
        let mut total = 0;
        for x in xs {
            total += f.call(cx, (x,))?;
        }
        Ok(total)
    }

    #[ts_fn]
    pub fn boom() -> i32 {
        panic!("native panic")
    }

    /// Asynchronously upper-cases `s` on a background thread.
    #[ts_fn]
    pub async fn async_shout(s: String, delay_ms: i32) -> String {
        DelayedValue::spawn(delay_ms, move || s.to_uppercase() + "!").await
    }

    /// Asynchronously rejects with a `HostError`.
    #[ts_fn]
    pub async fn async_fail(msg: String) -> Result<i32, HostError> {
        DelayedValue::spawn(1, move || Err(HostError::range_error(msg))).await
    }

    /// Returns the VM's CLI/script arguments.
    #[ts_fn]
    pub fn vm_args(cx: &mut HostCx<'_>) -> Vec<String> {
        cx.vm_args()
    }

    /// Increments and returns a per-VM counter stored via
    /// `HostCx::get_or_init_data`.
    #[ts_fn]
    pub fn bump_counter(cx: &mut HostCx<'_>) -> i32 {
        // SAFETY: this key is only ever used for `AtomicI32`.
        let c = unsafe { cx.get_or_init_data("native:example::counter", |_| AtomicI32::new(0)) };
        c.fetch_add(1, Ordering::Relaxed) + 1
    }
}

pub fn extension() -> Extension {
    Extension::new("native:example")
        .host_module(example::module())
        .ts_module("ext:example", EXAMPLE_TS)
}

tsl_native::export_extension!(extension());
