//! Work on every function of a program, on several threads when there are
//! many: most passes change one function at a time, and a large program has
//! tens of thousands of them. The results do not depend on the threads:
//! they are given in the order of the functions.

use std::{cell::Cell, sync::Mutex};

/// Functions a thread takes at a time (their sizes differ a lot).
const CHUNK: usize = 128;
/// Programs with fewer functions are worked on by the calling thread alone.
const MIN_FUNCS: usize = 1024;
/// More threads gain little: memory is what they wait for.
const MAX_THREADS: usize = 8;

thread_local! {
    static ALONE: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f`, whose passes then work on the calling thread alone (a test
/// that threads do not change what is compiled).
pub fn alone<R>(f: impl FnOnce() -> R) -> R {
    let before = ALONE.replace(true);
    let r = f();
    ALONE.set(before);
    r
}

/// What `work` returns for each of `items`, given with its index.
pub fn map<T: Sync, R: Send>(items: &[T], work: impl Fn(usize, &T) -> R + Sync) -> Vec<R> {
    let chunks: Vec<&[T]> = items.chunks(CHUNK).collect();
    run(items.len(), chunks, |at, chunk| {
        let each = chunk.iter().enumerate();
        each.map(|(i, x)| work(at * CHUNK + i, x)).collect()
    })
}

/// What `work` returns for each of `items`, each a lot of work.
pub fn map_large<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let len = if items.len() > 1 { MIN_FUNCS } else { 0 };
    run(len, items.iter().collect(), |_, x| vec![work(x)])
}

/// What `work` returns for each of `items`, which it may change, given with
/// its index.
pub fn map_mut<T: Send, R: Send>(
    items: &mut [T],
    work: impl Fn(usize, &mut T) -> R + Sync,
) -> Vec<R> {
    let len = items.len();
    let chunks: Vec<&mut [T]> = items.chunks_mut(CHUNK).collect();
    run(len, chunks, |at, chunk| {
        let each = chunk.iter_mut().enumerate();
        each.map(|(i, x)| work(at * CHUNK + i, x)).collect()
    })
}

/// Whether `work` returned `true` for any of `items`, all of which it was
/// given to change.
pub fn any_mut<T: Send>(items: &mut [T], work: impl Fn(&mut T) -> bool + Sync) -> bool {
    map_mut(items, |_, x| work(x)).contains(&true)
}

/// The results of `work` for each of `chunks` (of `len` items in all) in
/// order.
fn run<C: Send, R: Send>(
    len: usize,
    chunks: Vec<C>,
    work: impl Fn(usize, C) -> Vec<R> + Sync,
) -> Vec<R> {
    let threads = if len < MIN_FUNCS || ALONE.get() || cfg!(target_family = "wasm") {
        1
    } else {
        std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(MAX_THREADS)
    };
    if threads == 1 {
        let each = chunks.into_iter().enumerate();
        return each.flat_map(|(at, chunk)| work(at, chunk)).collect();
    }
    let queue = Mutex::new(chunks.into_iter().enumerate());
    let take = || queue.lock().expect("the queue of a pass").next();
    let worker = || {
        let mut done = Vec::new();
        while let Some((at, chunk)) = take() {
            done.push((at, work(at, chunk)));
        }
        done
    };
    let mut parts: Vec<(usize, Vec<R>)> = std::thread::scope(|scope| {
        let others: Vec<_> = (1..threads).map(|_| scope.spawn(worker)).collect();
        let mut parts = worker();
        for t in others {
            match t.join() {
                Ok(done) => parts.extend(done),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        parts
    });
    parts.sort_unstable_by_key(|p| p.0);
    parts.into_iter().flat_map(|p| p.1).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn results_are_in_order() {
        let mut items: Vec<usize> = (0..10_000).collect();
        let doubled = super::map(&items, |i, x| {
            assert_eq!(i, *x);
            x * 2
        });
        assert!(doubled.iter().enumerate().all(|(i, x)| *x == i * 2));
        let indices = super::map_mut(&mut items, |i, x| {
            *x += 1;
            i
        });
        assert!(indices.iter().enumerate().all(|(i, x)| i == *x));
        assert!(items.iter().enumerate().all(|(i, x)| *x == i + 1));
        assert!(super::any_mut(&mut items, |x| *x == 10_000));
        assert!(!super::any_mut(&mut items, |x| *x == 0));
    }
}
