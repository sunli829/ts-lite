//! An example native module: built as a `cdylib` that depends only on
//! `tsl-native`, and loaded by a VM with `Vm::load_native`.

use tsl_native::ts_module;

#[ts_module(name = "native:example", crate = "tsl_native")]
mod example {
    use tsl_native::{HostCx, HostError, TsFunc};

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
}

tsl_native::export!(example::module());
