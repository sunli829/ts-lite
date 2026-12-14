//! An example ts-lite extension: built as both an `rlib` (static linking via
//! `Vm::register_extension`) and a `cdylib` (dynamic linking via
//! `Vm::load_native` / `Vm::load_native_dir`), depending only on `tsl-native`.

use std::sync::atomic::{AtomicI32, Ordering};

use tsl_native::{sleep_ms, spawn_blocking, ts_module, Extension};

pub const EXAMPLE_TS: &str = include_str!("../ts/example.ts");

#[ts_module(name = "native:example")]
mod example {
    use tsl_native::{HostCx, HostError, HostRef, TsFunc};

    use super::{sleep_ms, spawn_blocking, AtomicI32, Ordering};

    static DROPPED: AtomicI32 = AtomicI32::new(0);

    pub struct Accumulator {
        total: i32,
    }

    impl Drop for Accumulator {
        fn drop(&mut self) {
            DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[ts_class(name = "Accumulator")]
    impl Accumulator {
        /// Creates an accumulator starting at `initial` (must be non-negative).
        #[ts_constructor]
        pub fn new(initial: i32) -> Result<Self, HostError> {
            if initial < 0 {
                return Err(HostError::range_error("initial must be non-negative"));
            }
            Ok(Self { total: initial })
        }

        /// Adds `by` to the accumulator and returns the new total.
        pub fn add(&mut self, by: i32) -> i32 {
            self.total += by;
            self.total
        }

        /// Returns the current total.
        pub fn value(&self) -> i32 {
            self.total
        }

        /// Adds another accumulator's total into this one.
        pub fn merge(&mut self, other: HostRef<Accumulator>) -> i32 {
            self.total += other.total;
            self.total
        }

        /// Formats the accumulator with `prefix`.
        pub fn format(&self, prefix: &str) -> String {
            format!("{prefix}={}", self.total)
        }
    }

    /// Returns how many `Accumulator` instances have been dropped in this
    /// process.
    #[ts_fn]
    pub fn dropped_accumulators() -> i32 {
        DROPPED.load(Ordering::Relaxed)
    }

    /// Doubles the value of a borrowed `Accumulator` host object.
    #[ts_fn]
    pub fn double_accumulator(mut acc: HostRef<Accumulator>) -> i32 {
        acc.total *= 2;
        acc.total
    }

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

    /// Asynchronously sleeps via the host timer and upper-cases `s` on the
    /// host VM's blocking thread pool.
    #[ts_fn]
    pub async fn async_shout(s: String, delay_ms: i32) -> String {
        if delay_ms > 0 {
            sleep_ms(delay_ms as u64).await;
        }
        spawn_blocking(move || s.to_uppercase() + "!").await
    }

    /// Asynchronously rejects with a `HostError` from the host blocking pool.
    #[ts_fn]
    pub async fn async_fail(msg: String) -> Result<i32, HostError> {
        sleep_ms(1).await;
        spawn_blocking(move || Err(HostError::range_error(msg))).await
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
        .requires("buffer")
        .public_host_module(example::module())
        .ts_module("ext:example", EXAMPLE_TS)
}

tsl_native::export_extension!(extension());
