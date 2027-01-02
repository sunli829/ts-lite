use super::*;

fn test_heap() -> (Heap, TypeId, TypeId) {
    let mut heap = Heap::new(Config {
        gc_percent: 100,
        min_heap: 0,
        start_heap: 0,
        burst_heap: 0,
        incremental: true,
        memory_limit: 0,
        verify: false,
    });
    let leaf = heap.register_type(Trace::Leaf);
    // An object with one pointer field after the header.
    let node = heap.register_type(Trace::Fields(vec![8].into_boxed_slice()));
    (heap, leaf, node)
}

fn raw(p: NonNull<ObjHeader>) -> u64 {
    p.as_ptr() as u64
}

fn set_field(obj: NonNull<ObjHeader>, offset: usize, v: u64) {
    // SAFETY: tests only write inside objects they allocated.
    unsafe { (obj.as_ptr().cast::<u8>().add(offset) as *mut u64).write(v) }
}

#[test]
fn unreachable_objects_are_freed_and_slots_reused() {
    let (mut heap, leaf, _) = test_heap();
    let keep = heap.alloc(leaf, 24, 7);
    for _ in 0..1000 {
        heap.alloc(leaf, 24, 0);
    }
    assert_eq!(heap.stats().bytes_in_use, 1001 * 24);
    heap.collect(|m| unsafe { m.mark(raw(keep)) });
    assert_eq!(heap.stats().bytes_in_use, 24);
    // SAFETY: `keep` survived the collection.
    assert_eq!(unsafe { keep.as_ptr().read() }.aux, 7);
    let arena_bytes = heap.stats().arena_bytes;
    for _ in 0..1000 {
        heap.alloc(leaf, 24, 0);
    }
    assert_eq!(
        heap.stats().arena_bytes,
        arena_bytes,
        "freed slots are reused"
    );
}

#[test]
fn pointers_inside_objects_are_traced() {
    let (mut heap, leaf, node) = test_heap();
    let a = heap.alloc(node, 16, 0);
    let b = heap.alloc(node, 16, 0);
    let s = heap.alloc(leaf, 40, 0);
    set_field(a, 8, raw(b));
    set_field(b, 8, raw(s));
    let garbage = heap.alloc(node, 16, 0);
    set_field(garbage, 8, raw(a));
    heap.collect(|m| unsafe { m.mark(raw(a)) });
    assert_eq!(heap.stats().bytes_in_use, 16 + 16 + 48);
}

#[test]
fn the_first_collection_waits_for_a_program_that_starts() {
    let mut heap = Heap::new(Config {
        min_heap: 1 << 20,
        start_heap: 3 << 20,
        burst_heap: 0,
        ..Config::default()
    });
    let leaf = heap.register_type(Trace::Leaf);
    let fill = |heap: &mut Heap| {
        while !heap.should_collect() {
            heap.alloc(leaf, 1024, 0);
        }
        let size = heap.stats().bytes_in_use;
        heap.collect(|_| {});
        size >> 20
    };
    assert_eq!(fill(&mut heap), 3);
    assert_eq!(fill(&mut heap), 1);
}

#[test]
fn an_idle_program_collects_before_it_has_to() {
    let mut heap = Heap::new(Config {
        gc_percent: 100,
        min_heap: 1 << 20,
        start_heap: 0,
        burst_heap: 0,
        incremental: true,
        memory_limit: 0,
        verify: false,
    });
    let node = heap.register_type(Trace::Fields(vec![8].into_boxed_slice()));
    let keep = heap.alloc(node, 16, 0);
    let roots = |m: &mut Marker<'_>| unsafe { m.mark(raw(keep)) };
    // Nothing worth doing, until the next collection is near.
    assert!(!heap.idle_step(roots));
    while heap.stats().bytes_in_use < 900 << 10 {
        let next = heap.alloc(node, 16, 0);
        set_field(next, 8, 0);
    }
    assert!(!heap.should_collect());
    let mut steps = 0;
    while heap.idle_step(roots) {
        steps += 1;
        assert!(steps < 100, "it comes to an end");
    }
    assert!(steps > 0);
    assert!(!heap.is_marking());
    assert_eq!(heap.stats().bytes_in_use, 16);
    // What it let go of, although there is a lot of room.
    let other = heap.alloc(node, 16, 0);
    set_field(other, 8, 0);
    assert!(!heap.idle_step(roots));
    heap.collect_soon();
    while heap.idle_step(roots) {}
    assert_eq!(heap.stats().bytes_in_use, 16);
}

#[test]
fn cycles_are_collected() {
    let (mut heap, _, node) = test_heap();
    let a = heap.alloc(node, 16, 0);
    let b = heap.alloc(node, 16, 0);
    set_field(a, 8, raw(b));
    set_field(b, 8, raw(a));
    heap.collect(|_| {});
    assert_eq!(heap.stats().bytes_in_use, 0);
}

#[test]
fn slot_arrays_are_traced() {
    let (mut heap, leaf, _) = test_heap();
    let arr_ty = heap.register_type(Trace::Slots { start: 8 });
    let arr = heap.alloc(arr_ty, 8 + 3 * 8, 3);
    let items: Vec<_> = (0..3).map(|_| heap.alloc(leaf, 16, 0)).collect();
    for (i, item) in items.iter().enumerate() {
        set_field(arr, 8 + i * 8, raw(*item));
    }
    heap.collect(|m| unsafe { m.mark(raw(arr)) });
    assert_eq!(heap.stats().bytes_in_use, 32 + 3 * 16);
}

#[test]
fn large_and_huge_objects() {
    let (mut heap, leaf, _) = test_heap();
    let large = heap.alloc(leaf, 100_000, 1);
    let huge = heap.alloc(leaf, 3 << 20, 2);
    assert!(heap.stats().arena_bytes >= 4 << 20);
    heap.collect(|m| {
        unsafe { m.mark(raw(large)) };
        unsafe { m.mark(raw(huge)) };
    });
    // SAFETY: both survived.
    unsafe {
        assert_eq!(large.as_ptr().read().aux, 1);
        assert_eq!(huge.as_ptr().read().aux, 2);
    }
    heap.collect(|_| {});
    assert_eq!(heap.stats().bytes_in_use, 0);
    // One empty arena is kept; the huge arena is returned.
    assert_eq!(heap.stats().arenas, 1);
    assert_eq!(heap.stats().arena_bytes, ARENA_SIZE);
}

#[test]
fn threshold_follows_gc_percent() {
    let mut heap = Heap::new(Config {
        gc_percent: 100,
        min_heap: 1024,
        start_heap: 0,
        burst_heap: 0,
        incremental: true,
        memory_limit: 0,
        verify: false,
    });
    let leaf = heap.register_type(Trace::Leaf);
    let keep: Vec<_> = (0..100).map(|_| heap.alloc(leaf, 64, 0)).collect();
    assert!(heap.should_collect());
    heap.collect(|m| {
        for k in &keep {
            unsafe { m.mark(raw(*k)) };
        }
    });
    assert!(!heap.should_collect());
    for _ in 0..99 {
        heap.alloc(leaf, 64, 0);
    }
    assert!(!heap.should_collect());
    heap.alloc(leaf, 64, 0);
    assert!(heap.should_collect(), "heap doubled");
}

#[test]
fn many_collections_keep_reachable_data_intact() {
    let (mut heap, leaf, node) = test_heap();
    let mut root = 0u64;
    for round in 0..50u32 {
        for i in 0..500u32 {
            let n = heap.alloc(node, 16, round * 1000 + i);
            set_field(n, 8, root);
            if i % 7 == 0 {
                root = raw(n);
            }
            heap.alloc(leaf, 16 + (i as usize % 200), 0);
        }
        heap.collect(|m| unsafe { m.mark(root) });
    }
    // Walk the chain: every node kept is intact.
    let mut count = 0;
    let mut p = root;
    while p != 0 {
        // SAFETY: the chain is reachable from `root`.
        p = unsafe { ((p as *const u8).add(8) as *const u64).read() };
        count += 1;
    }
    assert_eq!(count, 50 * 72);
}

thread_local! {
    static FINALIZED: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Records the object's `aux`.
unsafe fn record(obj: NonNull<ObjHeader>) {
    // SAFETY: called on a live (unswept) object.
    let aux = unsafe { (*obj.as_ptr()).aux };
    FINALIZED.with(|f| f.borrow_mut().push(aux));
}

#[test]
fn finalizers_run_for_unreachable_objects_and_on_drop() {
    let mut heap = Heap::new(Config {
        gc_percent: 100,
        min_heap: 0,
        start_heap: 0,
        burst_heap: 0,
        incremental: true,
        memory_limit: 0,
        verify: false,
    });
    let ty = heap.register_finalized_type(Trace::Leaf, record);
    let kept = heap.alloc(ty, 24, 1);
    heap.alloc(ty, 24, 2);
    heap.alloc(ty, 5000, 3);
    heap.collect(|m| unsafe { m.mark(raw(kept)) });
    let mut done = FINALIZED.with(|f| f.borrow().clone());
    done.sort();
    assert_eq!(done, [2, 3]);
    // Collecting again does not finalize twice.
    heap.collect(|m| unsafe { m.mark(raw(kept)) });
    assert_eq!(FINALIZED.with(|f| f.borrow().len()), 2);
    drop(heap);
    assert_eq!(FINALIZED.with(|f| f.borrow().clone()).last(), Some(&1));
}

#[test]
fn large_slot_array_is_scanned_in_chunks_across_incremental_steps() {
    let mut heap = Heap::new(Config {
        gc_percent: 100,
        min_heap: 1 << 20,
        start_heap: 0,
        burst_heap: 0,
        incremental: true,
        memory_limit: 0,
        verify: false,
    });
    let leaf = heap.register_type(Trace::Leaf);
    let slots_ty = heap.register_type(Trace::Slots { start: 8 });
    // 50,000 slots exceeds one incremental step budget (`MARK_BUDGET *
    // SLOTS_PER_WORK = 32768`), forcing the array to be split across multiple
    // `step()` calls via `mark_chunks`.
    let n = 50_000usize;
    let arr = heap.alloc(slots_ty, 8 + n * 8, n as u32);
    let mut items = Vec::with_capacity(64);
    for i in 0..n {
        let val = if i % 1000 == 0 {
            let o = heap.alloc(leaf, 16, i as u32);
            items.push((i, o));
            raw(o)
        } else {
            0
        };
        unsafe {
            (arr.as_ptr().cast::<u8>().add(8 + i * 8) as *mut u64).write(val);
        }
    }
    // Start incremental marking cycle.
    heap.step(|m| unsafe { m.mark(raw(arr)) });
    assert!(heap.is_marking());
    // First marking step should pause mid-array with remaining chunks pending.
    heap.step(|m| unsafe { m.mark(raw(arr)) });
    assert!(
        heap.is_marking() && !heap.mark_chunks.is_empty(),
        "expected large slot array to yield pending mark_chunks after first step"
    );
    // Finish remaining steps cleanly.
    let mut steps = 0;
    while heap.is_marking() {
        heap.step(|m| unsafe { m.mark(raw(arr)) });
        steps += 1;
        assert!(steps < 64, "incremental cycle did not terminate");
    }
    assert!(steps >= 1);
    assert!(heap.mark_chunks.is_empty());
    // Every retained leaf must survive intact.
    for &(idx, obj) in &items {
        unsafe {
            assert_eq!(obj.as_ptr().read().aux, idx as u32);
        }
    }
}

/// Slots moved within a partly scanned array stay marked, whichever way and
/// however far they move across where the marking is.
#[test]
fn slots_moved_during_marking_keep_their_objects() {
    let n = 50_000usize;
    // (`to`, `from`, `count`; the array holds `n` slots.)
    let moves = [
        (0, 1, n - 1),
        (0, 5_000, n - 5_000),
        (100, 40_000, 10_000),
        (1, 0, n - 1),
        (30_000, 20_000, 20_000),
        (20_000, 45_000, 3),
    ];
    for (to, from, count) in moves {
        let mut heap = Heap::new(Config {
            gc_percent: 100,
            min_heap: 1 << 20,
            start_heap: 0,
            burst_heap: 0,
            incremental: true,
            memory_limit: 0,
            verify: true,
        });
        let leaf = heap.register_type(Trace::Leaf);
        let slots_ty = heap.register_type(Trace::Slots { start: 8 });
        let arr = heap.alloc(slots_ty, 8 + n * 8, n as u32);
        // SAFETY: the slots of `arr`.
        let slots = unsafe {
            let first = arr.as_ptr().cast::<u8>().add(8) as *mut u64;
            std::slice::from_raw_parts_mut(first, n)
        };
        for (i, slot) in slots.iter_mut().enumerate() {
            *slot = raw(heap.alloc(leaf, 16, i as u32));
        }
        let mut expected: Vec<u32> = (0..n as u32).collect();
        // SAFETY (here and below): `arr` is live.
        heap.step(|m| unsafe { m.mark(raw(arr)) });
        heap.step(|m| unsafe { m.mark(raw(arr)) });
        assert!(!heap.mark_chunks.is_empty(), "the array is partly scanned");
        // SAFETY: the slots are in the array and hold live objects.
        unsafe { heap.move_slots(raw(arr), to as u32, from as u32, count as u32) };
        slots.copy_within(from..from + count, to);
        expected.copy_within(from..from + count, to);
        while heap.is_marking() {
            heap.step(|m| unsafe { m.mark(raw(arr)) });
        }
        heap.finish_sweep();
        for (slot, aux) in slots.iter().zip(&expected) {
            // SAFETY: the array holds live objects.
            assert_eq!(unsafe { (*(*slot as *const ObjHeader)).aux }, *aux);
        }
    }
}

#[test]
fn pacer_scales_budget_and_scavenges_free_pages() {
    let mut heap = Heap::new(Config {
        gc_percent: 100,
        min_heap: 256 << 10,
        start_heap: 0,
        burst_heap: 0,
        incremental: true,
        memory_limit: 0,
        verify: false,
    });
    let leaf = heap.register_type(Trace::Leaf);
    // Pin one small object in the first arena, plus a large object (>= 128 KiB)
    // in the same arena, then drop the large object and collect so the retained
    // arena has >= 16 contiguous free pages that get scavenged.
    let kept = heap.alloc(leaf, 16, 7);
    let _big = heap.alloc(leaf, 128 << 10, 99);
    heap.collect(|m| unsafe { m.mark(raw(kept)) });
    // First cycle records free pages as idle without immediately scavenging
    // hot churn pages; a second cycle with those pages still free scavenges
    // them.
    heap.collect(|m| unsafe { m.mark(raw(kept)) });
    heap.step(|m| unsafe { m.mark(raw(kept)) });
    let scavenged: u32 = heap
        .arenas
        .iter()
        .map(|a| a.scavenged_pages.count_ones())
        .sum();
    assert!(
        scavenged >= MIN_SCAVENGE_PAGES as u32,
        "expected retained arena free pages to be scavenged, got {scavenged}"
    );
    // Pacer scales budget smoothly under heavy allocation pressure.
    let base = heap.pacer_budget();
    let _burst = heap.alloc(leaf, 256 << 10, 1);
    let paced = heap.pacer_budget();
    assert!(
        paced >= base,
        "expected pacer budget to increase under allocation burst ({base} -> {paced})"
    );
    while heap.is_marking() {
        heap.step(|m| unsafe { m.mark(raw(kept)) });
    }
    // Re-allocating in scavenged pages works cleanly.
    let fresh = heap.alloc(leaf, 64 << 10, 42);
    unsafe {
        assert_eq!(kept.as_ptr().read().aux, 7);
        assert_eq!(fresh.as_ptr().read().aux, 42);
    }
}

#[test]
fn span_div_magic_exact_for_all_classes() {
    for &obj_size in &CLASS_SIZES {
        let n_pages = (obj_size as usize * 8).div_ceil(PAGE_SIZE).max(1);
        let n_objs = (n_pages * PAGE_SIZE / obj_size as usize) as u32;
        let magic = span_div_magic(obj_size);
        for slot in 0..n_objs {
            let offset = slot as usize * obj_size as usize;
            let delta8 = (offset >> 3) as u64;
            let computed = ((delta8 * magic as u64) >> 24) as u32;
            assert_eq!(
                computed, slot,
                "magic mismatch for obj_size={obj_size}, slot={slot}"
            );
        }
    }
}

#[test]
fn sticky_mark_minor_gc_and_remembered_set() {
    let mut heap = Heap::new(Config {
        gc_percent: 100,
        min_heap: 4096,
        start_heap: 0,
        burst_heap: 0,
        incremental: true,
        memory_limit: 0,
        verify: false,
    });
    let leaf = heap.register_type(Trace::Leaf);
    let node = heap.register_type(Trace::Fields(vec![8].into_boxed_slice()));

    // Create an old container node and promote it via a major collection.
    let old_root = heap.alloc(node, 16, 1);
    heap.collect(|m| unsafe { m.mark(raw(old_root)) });
    assert_eq!(heap.stats().bytes_in_use, 16);

    // Allocate a young child + young garbage, attach child to old_root with
    // write_barrier.
    let young_child = heap.alloc(leaf, 32, 42);
    set_field(old_root, 8, raw(young_child));
    unsafe { heap.write_barrier(raw(old_root), raw(young_child)) };
    for _ in 0..200 {
        heap.alloc(leaf, 32, 999);
    }

    // Minor GC via `step`: old_root is already marked, so young_child is only
    // reachable through the dirty-page remembered set!
    heap.step(|m| unsafe { m.mark(raw(old_root)) });
    assert!(!heap.is_marking(), "minor GC completes in one pause");
    assert_eq!(heap.stats().bytes_in_use, 16 + 32);
    unsafe {
        assert_eq!(old_root.as_ptr().read().aux, 1);
        assert_eq!(young_child.as_ptr().read().aux, 42);
    }

    // Detach young_child and run explicit major collect -> young_child is
    // reclaimed.
    set_field(old_root, 8, 0);
    heap.collect(|m| unsafe { m.mark(raw(old_root)) });
    assert_eq!(heap.stats().bytes_in_use, 16);
}

#[test]
fn trimming_gives_back_what_no_object_uses() {
    let mut heap = Heap::new(Config::default());
    let leaf = heap.register_type(Trace::Leaf);
    let kept = heap.alloc(leaf, 16, 7);
    for i in 0..100 {
        heap.alloc(leaf, 100 << 10, i);
    }
    heap.alloc(leaf, 3 << 20, 1);
    let roots = |m: &mut Marker<'_>| unsafe { m.mark(raw(kept)) };
    heap.collect(roots);
    heap.trim();
    assert_eq!(heap.stats().arenas, 1);
    // (All but the header and the page of the object.)
    let free = heap.arenas[0].scavenged_pages.count_ones();
    assert_eq!(free as usize, PAGES_PER_ARENA - 2);
    // The memory is used again.
    for i in 0..100 {
        let obj = heap.alloc(leaf, 100 << 10, i);
        unsafe {
            obj.as_ptr().cast::<u8>().add(99 << 10).write(1);
            assert_eq!(obj.as_ptr().read().aux, i);
        }
    }
    unsafe { assert_eq!(kept.as_ptr().read().aux, 7) };
    heap.collect(roots);
    heap.trim();
    assert_eq!(heap.stats().arenas, 1);
}

#[test]
fn types_registered_together_are_traced_by_their_layouts() {
    let (mut heap, leaf, node) = test_heap();
    for _ in 0..2 {
        let first = heap
            .register_types([&[][..], &[8, 24], &[16]], &[1, 0, 2, 1])
            .0;
        assert_eq!((first, heap.n_types()), (2, 6));
        let is_leaf = |t| heap.is_leaf(TypeId(first + t));
        assert_eq!([0, 1, 2, 3].map(is_leaf), [false, true, false, false]);
        // One child per slot: those the layout names are kept.
        let kept = |heap: &mut Heap, t: u32| {
            let obj = heap.alloc(TypeId(first + t), 32, 0);
            for slot in 1..4 {
                let child = heap.alloc(leaf, 32, 0);
                set_field(obj, slot * 8, raw(child));
            }
            // SAFETY: the object is live.
            heap.collect(|m| unsafe { m.mark(raw(obj)) });
            heap.stats().bytes_in_use / 32 - 1
        };
        assert_eq!([0, 1, 2, 3].map(|t| kept(&mut heap, t)), [2, 0, 1, 2]);
        heap.collect(|_| {});
        heap.forget_types(2);
        assert_eq!(heap.n_types(), 2);
    }
    assert!(!heap.is_leaf(node));
}

/// A small first heap grows while the program fills it again at once, and is
/// small again after a pause.
#[test]
fn the_first_heap_grows_in_a_burst() {
    let config = Config {
        min_heap: 256 << 10,
        start_heap: 0,
        ..Config::default()
    };
    let mut heap = Heap::new(config);
    let leaf = heap.register_type(Trace::Leaf);
    let fill = |heap: &mut Heap| {
        while !heap.should_collect() {
            heap.alloc(leaf, 1024, 0);
        }
        let used = heap.stats().bytes_in_use;
        heap.collect(|_| {});
        used
    };
    let sizes: Vec<usize> = (0..8).map(|_| fill(&mut heap)).collect();
    assert!(sizes[0] < 512 << 10, "{sizes:?}");
    // (A slow machine may pause in between.)
    assert!(sizes.iter().any(|s| *s > 512 << 10), "{sizes:?}");
    assert!(
        sizes.iter().all(|s| *s < config.burst_heap * 2),
        "{sizes:?}"
    );
    std::thread::sleep(BURST_INTERVAL * 2);
    fill(&mut heap);
    assert!(fill(&mut heap) < 1 << 20);
}
