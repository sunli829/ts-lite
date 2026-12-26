//! How long the compiler's parts took, printed to stderr when the
//! environment variable `TSL_TIMINGS` is set (a diagnostic tool: off, a
//! part costs one check of a flag).

use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

/// Whether `TSL_TIMINGS` asks for timings.
pub fn enabled() -> bool {
    thread_local!(static ON: bool = std::env::var_os("TSL_TIMINGS").is_some());
    ON.with(|on| *on)
}

thread_local! {
    /// Time spent in named parts, and how many times each ran.
    static PARTS: RefCell<Vec<(&'static str, Duration, u64)>> = const { RefCell::new(Vec::new()) };
}

/// Runs `f`, adding the time it took to part `name`.
pub fn part<R>(name: &'static str, f: impl FnOnce() -> R) -> R {
    if !enabled() {
        return f();
    }
    let started = Instant::now();
    let r = f();
    add(name, started.elapsed());
    r
}

/// Adds `took` to the time of part `name`.
pub fn add(name: &'static str, took: Duration) {
    if !enabled() {
        return;
    }
    PARTS.with(|p| {
        let mut p = p.borrow_mut();
        match p.iter_mut().find(|e| e.0 == name) {
            Some(e) => {
                e.1 += took;
                e.2 += 1;
            }
            None => p.push((name, took, 1)),
        }
    });
}

/// Prints the times of the parts so far (indented by `indent`), and
/// forgets them.
pub fn report(indent: &str) {
    if !enabled() {
        return;
    }
    PARTS.with(|p| {
        for (name, took, n) in p.borrow_mut().drain(..) {
            eprintln!(
                "timing {indent}{name}: {:.1} ms ({n} times)",
                took.as_secs_f64() * 1000.0
            );
        }
    });
}
